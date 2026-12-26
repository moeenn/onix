use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, ffi, params};

use crate::model::{Note, Tag};

/// Stored in the SQLite header so notes databases can be told apart from others ("ONXN").
const APPLICATION_ID: i32 = 0x4F4E_584E;
const SCHEMA_VERSION: i32 = 2;
/// The `application_id` of Onix Kanban databases, which held the notes before this app did.
const KANBAN_APPLICATION_ID: i32 = 0x4F52_4758;

/// Tag names are unique regardless of case. A note's tags go with it when it is purged.
const SCHEMA: &str = "
CREATE TABLE notes (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    title      TEXT,
    detail     TEXT    NOT NULL DEFAULT '',
    updated_at TEXT    NOT NULL,
    deleted_at TEXT,
    created_at TEXT    NOT NULL
);
CREATE TABLE tags (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT    NOT NULL
);
CREATE UNIQUE INDEX tags_name_unique ON tags (name COLLATE NOCASE);
CREATE TABLE note_tags (
    note_id INTEGER NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
    tag_id  INTEGER NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    PRIMARY KEY (note_id, tag_id)
);
CREATE INDEX note_tags_tag ON note_tags (tag_id);
";

/// (name, declared type, not null, primary key)
type Column = (&'static str, &'static str, bool, bool);

const NOTE_COLUMNS: &[Column] = &[
    ("id", "INTEGER", false, true),
    ("title", "TEXT", false, false),
    ("detail", "TEXT", true, false),
    ("updated_at", "TEXT", true, false),
    ("deleted_at", "TEXT", false, false),
    ("created_at", "TEXT", true, false),
];

const TAG_COLUMNS: &[Column] = &[
    ("id", "INTEGER", false, true),
    ("name", "TEXT", true, false),
];

const NOTE_TAG_COLUMNS: &[Column] = &[
    ("note_id", "INTEGER", true, true),
    ("tag_id", "INTEGER", true, true),
];

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    /// The file exists but is not a usable notes database.
    Invalid(String),
    NoteNotFound(i64),
    TagNotFound(i64),
    /// Another tag already has this name.
    DuplicateTagName(String),
    /// The notes of the Onix Kanban database couldn't be moved here.
    Kanban(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Sqlite(e) => write!(f, "database error: {e}"),
            Error::Invalid(reason) => write!(f, "not a valid notes database: {reason}"),
            Error::NoteNotFound(id) => write!(f, "note #{id} no longer exists"),
            Error::TagNotFound(id) => write!(f, "tag #{id} no longer exists"),
            Error::DuplicateTagName(name) => write!(f, "a tag named “{name}” already exists"),
            Error::Kanban(reason) => write!(f, "could not move notes from Onix Kanban: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Sqlite(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// `$XDG_CONFIG_HOME/onix/notes.db`, normally `~/.config/onix/notes.db`.
pub fn default_path() -> PathBuf {
    gtk::glib::user_config_dir().join("onix").join("notes.db")
}

/// `$XDG_CONFIG_HOME/onix/kanban.db`, the Onix Kanban database, where notes were kept before
/// they moved to this app. Versions of Onix Kanban that haven't run since it was renamed left
/// it at `data.db`.
pub fn kanban_path() -> PathBuf {
    let dir = gtk::glib::user_config_dir().join("onix");
    let path = dir.join("kanban.db");
    if path.exists() {
        path
    } else {
        dir.join("data.db")
    }
}

const NOTE_SELECT: &str = "SELECT id, title, detail, updated_at FROM notes";

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens the database at `path`, creating it (and its directory) when the file does not
    /// exist or is empty. Existing files are validated before use.
    pub fn open(path: &Path) -> Result<Self> {
        let store = match std::fs::metadata(path) {
            Ok(meta) if !meta.is_file() => {
                return Err(Error::Invalid("path is not a regular file".into()));
            }
            Ok(meta) if meta.len() > 0 => {
                let conn = Connection::open_with_flags(
                    path,
                    OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )?;
                validate(&conn)?;
                let store = Self { conn };
                store.check_readable()?;
                store
            }
            Ok(_) => Self::create(path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                Self::create(path)?
            }
            Err(e) => return Err(e.into()),
        };
        store.conn.pragma_update(None, "foreign_keys", true)?;
        Ok(store)
    }

    /// Like `open`, but a database without notes or tags (or one that doesn't exist yet) first
    /// takes the notes and tags of the Onix Kanban database at `kanban`, if there is one, and
    /// they are removed from it. Both happen in one transaction, so a failed move leaves both
    /// files as they were, and is tried again on the next open.
    pub fn open_moving_from(path: &Path, kanban: &Path) -> Result<Self> {
        let exists = match std::fs::metadata(path) {
            Ok(meta) => !meta.is_file() || meta.len() > 0,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        if !kanban.is_file() {
            return Self::open(path);
        }
        let store = if exists {
            let store = Self::open(path)?;
            if !store.is_empty()? {
                return Ok(store);
            }
            store
        } else {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            Self {
                conn: Connection::open(path)?,
            }
        };
        let kanban = kanban
            .to_str()
            .ok_or_else(|| Error::Kanban("its path is not valid UTF-8".into()))?;

        // Onix Kanban may be open meanwhile, and writing to its database.
        store.conn.busy_timeout(std::time::Duration::from_secs(5))?;
        store
            .conn
            .execute("ATTACH DATABASE ?1 AS kanban", [kanban])
            .map_err(|e| Error::Kanban(format!("could not open its database ({e})")))?;
        let moved = store.move_from_kanban(!exists);
        store.conn.execute("DETACH DATABASE kanban", [])?;
        moved?;
        store.conn.pragma_update(None, "foreign_keys", true)?;
        Ok(store)
    }

    /// Whether there are no notes or tags, even deleted ones.
    fn is_empty(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM notes) AND NOT EXISTS (SELECT 1 FROM tags)",
            [],
            |r| r.get(0),
        )?)
    }

    /// Moves the notes and tags of the attached `kanban` database into this one, first
    /// creating its schema if `create`.
    fn move_from_kanban(&self, create: bool) -> Result<()> {
        let application_id: i32 = self
            .conn
            .pragma_query_value(Some("kanban"), "application_id", |r| r.get(0))
            .map_err(|e| Error::Kanban(format!("its file is not a SQLite database ({e})")))?;
        if application_id != KANBAN_APPLICATION_ID {
            return Err(Error::Kanban(
                "its database was not created by Onix Kanban".into(),
            ));
        }
        let has_table = |name: &str| -> Result<bool> {
            Ok(self.conn.query_row(
                "SELECT COUNT(*) > 0 FROM kanban.sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |r| r.get(0),
            )?)
        };

        let tx = self.conn.unchecked_transaction()?;
        if create {
            tx.execute_batch(&format!(
                "{SCHEMA}
                 PRAGMA main.application_id = {APPLICATION_ID};
                 PRAGMA main.user_version = {SCHEMA_VERSION};"
            ))?;
        }
        // Databases from before notes, or after they were dropped, have nothing to move.
        if has_table("notes")? {
            let moved = |e: rusqlite::Error| Error::Kanban(e.to_string());
            // Onix Kanban doesn't keep creation times, so the last update stands in for them.
            tx.execute(
                "INSERT INTO main.notes (id, title, detail, created_at, updated_at, deleted_at)
                 SELECT id, title, detail, updated_at, updated_at, deleted_at FROM kanban.notes",
                [],
            )
            .map_err(moved)?;
            if has_table("tags")? {
                tx.execute_batch(
                    "INSERT INTO main.tags (id, name) SELECT id, name FROM kanban.tags;
                     INSERT INTO main.note_tags (note_id, tag_id)
                     SELECT note_id, tag_id FROM kanban.note_tags;
                     DELETE FROM kanban.note_tags;
                     DELETE FROM kanban.tags;",
                )
                .map_err(moved)?;
            }
            tx.execute("DELETE FROM kanban.notes", []).map_err(moved)?;
        }
        // Before committing, so notes that can't be read here stay in Onix Kanban.
        self.check_readable()
            .map_err(|e| Error::Kanban(e.to_string()))?;
        tx.commit()?;
        Ok(())
    }

    fn create(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(&format!(
            "BEGIN;
             {SCHEMA}
             PRAGMA application_id = {APPLICATION_ID};
             PRAGMA user_version = {SCHEMA_VERSION};
             COMMIT;"
        ))?;
        Ok(Self { conn })
    }

    /// Reads every row once, so bad data is reported at startup rather than mid-session.
    fn check_readable(&self) -> Result<()> {
        let unreadable = |e: Error| Error::Invalid(format!("contains unreadable data ({e})"));
        self.list_notes().map_err(unreadable)?;
        self.list_deleted_notes().map_err(unreadable)?;
        self.list_tags().map_err(unreadable)?;
        Ok(())
    }

    /// Notes that aren't deleted, most recently created first.
    pub fn list_notes(&self) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{NOTE_SELECT} WHERE deleted_at IS NULL ORDER BY created_at DESC, id DESC"
        ))?;
        let mut notes = stmt
            .query_map([], note_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        self.attach_tags(&mut notes)?;
        Ok(notes)
    }

    pub fn get_note(&self, id: i64) -> Result<Note> {
        let mut note = self
            .conn
            .query_row(
                &format!("{NOTE_SELECT} WHERE id = ?1 AND deleted_at IS NULL"),
                [id],
                note_from_row,
            )
            .optional()?
            .ok_or(Error::NoteNotFound(id))?;
        self.attach_tags(std::slice::from_mut(&mut note))?;
        Ok(note)
    }

    /// Fills in the tags of `notes`.
    fn attach_tags(&self, notes: &mut [Note]) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT note_tags.note_id, tags.id, tags.name FROM note_tags
             JOIN tags ON tags.id = note_tags.tag_id ORDER BY tags.name COLLATE NOCASE",
        )?;
        let mut by_note: HashMap<i64, Vec<Tag>> = HashMap::new();
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                Tag {
                    id: r.get(1)?,
                    name: r.get(2)?,
                },
            ))
        })?;
        for row in rows {
            let (note_id, tag) = row?;
            by_note.entry(note_id).or_default().push(tag);
        }
        for note in notes {
            note.tags = by_note.remove(&note.id).unwrap_or_default();
        }
        Ok(())
    }

    pub fn create_note(
        &mut self,
        title: Option<&str>,
        detail: &str,
        tag_ids: &[i64],
    ) -> Result<Note> {
        let tx = self.conn.transaction()?;
        let now = Utc::now();
        tx.execute(
            "INSERT INTO notes (title, detail, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![title, detail, now],
        )?;
        let id = tx.last_insert_rowid();
        set_note_tags(&tx, id, tag_ids)?;
        tx.commit()?;
        self.get_note(id)
    }

    /// With `tag_ids` of `None`, the note keeps the tags it has.
    pub fn update_note(
        &mut self,
        id: i64,
        title: Option<&str>,
        detail: &str,
        tag_ids: Option<&[i64]>,
    ) -> Result<Note> {
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE notes SET title = ?2, detail = ?3, updated_at = ?4
             WHERE id = ?1 AND deleted_at IS NULL",
            params![id, title, detail, Utc::now()],
        )?;
        if changed == 0 {
            return Err(Error::NoteNotFound(id));
        }
        if let Some(tag_ids) = tag_ids {
            set_note_tags(&tx, id, tag_ids)?;
        }
        tx.commit()?;
        self.get_note(id)
    }

    /// Soft-deletes a note, keeping it restorable from the deleted notes.
    pub fn delete_note(&mut self, id: i64) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE notes SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
            params![id, Utc::now()],
        )?;
        if changed == 0 {
            return Err(Error::NoteNotFound(id));
        }
        Ok(())
    }

    /// Deleted notes with their deletion times, most recently deleted first.
    pub fn list_deleted_notes(&self) -> Result<Vec<(Note, DateTime<Utc>)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, title, detail, updated_at, deleted_at FROM notes
             WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC",
        )?;
        let notes: Vec<(Note, DateTime<Utc>)> = stmt
            .query_map([], |r| Ok((note_from_row(r)?, r.get(4)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let (mut notes, deleted_at): (Vec<Note>, Vec<_>) = notes.into_iter().unzip();
        self.attach_tags(&mut notes)?;
        Ok(notes.into_iter().zip(deleted_at).collect())
    }

    pub fn restore_note(&mut self, id: i64) -> Result<Note> {
        let changed = self.conn.execute(
            "UPDATE notes SET deleted_at = NULL WHERE id = ?1 AND deleted_at IS NOT NULL",
            [id],
        )?;
        if changed == 0 {
            return Err(Error::NoteNotFound(id));
        }
        self.get_note(id)
    }

    /// All tags, by name.
    pub fn list_tags(&self) -> Result<Vec<Tag>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, name FROM tags ORDER BY name COLLATE NOCASE, id")?;
        let tags = stmt
            .query_map([], |r| {
                Ok(Tag {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tags)
    }

    /// `name` should only have characters that `model::is_tag_char` allows.
    pub fn create_tag(&mut self, name: &str) -> Result<Tag> {
        self.conn
            .execute("INSERT INTO tags (name) VALUES (?1)", [name])
            .map_err(|e| on_unique_violation(e, || Error::DuplicateTagName(name.to_owned())))?;
        Ok(Tag {
            id: self.conn.last_insert_rowid(),
            name: name.to_owned(),
        })
    }

    /// Removes a tag for good, taking it off every note that has it, deleted notes included.
    pub fn delete_tag(&mut self, id: i64) -> Result<()> {
        let changed = self.conn.execute("DELETE FROM tags WHERE id = ?1", [id])?;
        if changed == 0 {
            return Err(Error::TagNotFound(id));
        }
        Ok(())
    }

    /// Removes a deleted note from the database for good. Notes that aren't deleted can't
    /// be purged.
    pub fn purge_note(&mut self, id: i64) -> Result<()> {
        let changed = self.conn.execute(
            "DELETE FROM notes WHERE id = ?1 AND deleted_at IS NOT NULL",
            [id],
        )?;
        if changed == 0 {
            return Err(Error::NoteNotFound(id));
        }
        Ok(())
    }
}

/// Replaces the tags of note `id` with `tag_ids`.
fn set_note_tags(conn: &Connection, id: i64, tag_ids: &[i64]) -> Result<()> {
    conn.execute("DELETE FROM note_tags WHERE note_id = ?1", [id])?;
    let mut stmt =
        conn.prepare_cached("INSERT OR IGNORE INTO note_tags (note_id, tag_id) VALUES (?1, ?2)")?;
    for tag_id in tag_ids {
        stmt.execute([id, *tag_id])?;
    }
    Ok(())
}

/// Turns a unique-index violation into `error()`, and any other error into `Error::Sqlite`.
fn on_unique_violation(e: rusqlite::Error, error: impl FnOnce() -> Error) -> Error {
    match &e {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.extended_code == ffi::SQLITE_CONSTRAINT_UNIQUE =>
        {
            error()
        }
        _ => e.into(),
    }
}

fn note_from_row(row: &Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get(0)?,
        title: row.get(1)?,
        detail: row.get(2)?,
        updated_at: row.get(3)?,
        tags: Vec::new(),
    })
}

/// Checks that `conn` is a notes database, first upgrading it if its schema is an older one.
fn validate(conn: &Connection) -> Result<()> {
    // The first read is where SQLite notices a file that is not a database at all.
    let application_id: i32 = conn
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(|e| Error::Invalid(format!("file is not a SQLite database ({e})")))?;
    if application_id != APPLICATION_ID {
        return Err(Error::Invalid(
            "SQLite file was not created by onix-notes".into(),
        ));
    }

    let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if !(1..=SCHEMA_VERSION).contains(&version) {
        return Err(Error::Invalid(format!(
            "unsupported schema version {version} (expected {SCHEMA_VERSION})"
        )));
    }

    let integrity: String = conn.pragma_query_value(None, "quick_check", |r| r.get(0))?;
    if integrity != "ok" {
        return Err(Error::Invalid(format!(
            "integrity check failed: {integrity}"
        )));
    }

    if version < SCHEMA_VERSION {
        upgrade(conn)?;
    }

    validate_table(conn, "notes", NOTE_COLUMNS)?;
    validate_table(conn, "tags", TAG_COLUMNS)?;
    validate_table(conn, "note_tags", NOTE_TAG_COLUMNS)?;
    Ok(())
}

/// Upgrades a version 1 database, which had no creation times, to the current schema. Its
/// notes' last updates stand in for when they were created.
fn upgrade(conn: &Connection) -> Result<()> {
    let failed = |e: rusqlite::Error| Error::Invalid(format!("could not upgrade its schema ({e})"));
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(&format!(
        "ALTER TABLE notes ADD COLUMN created_at TEXT NOT NULL DEFAULT '';
         UPDATE notes SET created_at = updated_at;
         PRAGMA user_version = {SCHEMA_VERSION};"
    ))
    .map_err(failed)?;
    tx.commit()?;
    Ok(())
}

fn validate_table(conn: &Connection, table: &str, expected: &[Column]) -> Result<()> {
    let mut stmt =
        conn.prepare("SELECT name, type, \"notnull\", pk FROM pragma_table_info(?1) ORDER BY cid")?;
    let columns: Vec<(String, String, bool, bool)> = stmt
        .query_map([table], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, i64>(2)? != 0,
                r.get::<_, i64>(3)? != 0,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;

    if columns.is_empty() {
        return Err(Error::Invalid(format!("missing `{table}` table")));
    }

    let matches = columns.len() == expected.len()
        && columns.iter().zip(expected).all(
            |((name, ty, not_null, pk), (exp_name, exp_ty, exp_not_null, exp_pk))| {
                name == exp_name
                    && ty.eq_ignore_ascii_case(exp_ty)
                    && not_null == exp_not_null
                    && pk == exp_pk
            },
        );
    if !matches {
        return Err(Error::Invalid(format!(
            "`{table}` table does not match the expected schema"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("onix-notes-test-{}-{name}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn creates_nested_directory_and_reopens() {
        let dir = std::env::temp_dir().join(format!("onix-notes-test-{}-dir", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("onix").join("notes.db");

        let mut store = Store::open(&path).unwrap();
        assert!(store.list_notes().unwrap().is_empty(), "starts empty");
        let note = store.create_note(Some("Hello"), "**hi**", &[]).unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        let notes = store.list_notes().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, note.id);
        assert_eq!(notes[0].detail, "**hi**");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notes_crud_and_soft_delete() {
        let path = temp_path("notes");
        let mut store = Store::open(&path).unwrap();
        let a = store.create_note(None, "first", &[]).unwrap();
        let b = store.create_note(Some("Groceries"), "- milk", &[]).unwrap();
        assert_eq!(a.title, None);
        assert_eq!(b.title.as_deref(), Some("Groceries"));

        let ids = |store: &Store| -> Vec<i64> {
            store.list_notes().unwrap().iter().map(|n| n.id).collect()
        };
        assert_eq!(ids(&store), vec![b.id, a.id], "most recently created first");
        let updated = store
            .update_note(a.id, Some("Title"), "changed", None)
            .unwrap();
        assert_eq!(updated.detail, "changed");
        assert_eq!(ids(&store), vec![b.id, a.id], "updating doesn't reorder");

        store.delete_note(a.id).unwrap();
        assert_eq!(ids(&store), vec![b.id]);
        assert!(matches!(store.get_note(a.id), Err(Error::NoteNotFound(_))));
        assert!(matches!(
            store.update_note(a.id, None, "", None),
            Err(Error::NoteNotFound(_))
        ));
        assert!(matches!(
            store.purge_note(b.id),
            Err(Error::NoteNotFound(_))
        ));
        let deleted = store.list_deleted_notes().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].0.id, a.id);

        store.restore_note(a.id).unwrap();
        assert_eq!(ids(&store), vec![b.id, a.id]);
        store.delete_note(b.id).unwrap();
        store.purge_note(b.id).unwrap();
        assert!(store.list_deleted_notes().unwrap().is_empty());
        assert!(matches!(
            store.restore_note(b.id),
            Err(Error::NoteNotFound(_))
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn tags_notes() {
        let path = temp_path("tags");
        let mut store = Store::open(&path).unwrap();
        let work = store.create_tag("work").unwrap();
        let home = store.create_tag("home-office").unwrap();
        assert!(matches!(
            store.create_tag("WORK"),
            Err(Error::DuplicateTagName(_))
        ));
        let names: Vec<String> = store
            .list_tags()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["home-office", "work"], "by name");

        let note = store
            .create_note(Some("a"), "", &[work.id, home.id])
            .unwrap();
        assert_eq!(note.tags, [home.clone(), work.clone()], "sorted by name");
        // Updating without tags keeps them, as when ticking a task in the note's view.
        let note = store.update_note(note.id, Some("a"), "x", None).unwrap();
        assert_eq!(note.tags.len(), 2);
        let note = store
            .update_note(note.id, Some("a"), "x", Some(&[work.id]))
            .unwrap();
        assert_eq!(note.tags, [work.clone()]);
        assert_eq!(store.list_notes().unwrap()[0].tags, [work.clone()]);

        store.delete_note(note.id).unwrap();
        assert_eq!(
            store.list_deleted_notes().unwrap()[0].0.tags,
            [work.clone()]
        );
        store.purge_note(note.id).unwrap();
        let rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM note_tags", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0, "purging a note removes its tags");
        assert_eq!(
            store.list_tags().unwrap().len(),
            2,
            "but not the tags themselves"
        );

        let note = store
            .create_note(Some("b"), "", &[work.id, home.id])
            .unwrap();
        store.delete_tag(work.id).unwrap();
        assert_eq!(store.get_note(note.id).unwrap().tags, [home.clone()]);
        assert_eq!(store.list_tags().unwrap(), [home.clone()]);
        assert!(matches!(
            store.delete_tag(work.id),
            Err(Error::TagNotFound(_))
        ));
        std::fs::remove_file(path).unwrap();
    }

    /// Version 1 of our schema, which Onix Kanban's notes tables are the same as.
    const SCHEMA_V1: &str = "
        CREATE TABLE notes (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            title      TEXT,
            detail     TEXT    NOT NULL DEFAULT '',
            updated_at TEXT    NOT NULL,
            deleted_at TEXT
        );
        CREATE TABLE tags (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL);
        CREATE UNIQUE INDEX tags_name_unique ON tags (name COLLATE NOCASE);
        CREATE TABLE note_tags (
            note_id INTEGER NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
            tag_id  INTEGER NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
            PRIMARY KEY (note_id, tag_id)
        );
        CREATE INDEX note_tags_tag ON note_tags (tag_id);
    ";

    #[test]
    fn upgrades_version_1() {
        let path = temp_path("v1");
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "{SCHEMA_V1}
                 INSERT INTO notes (title, updated_at)
                 VALUES ('Old', '2026-01-01 00:00:00+00:00'), ('New', '2026-01-02 00:00:00+00:00');
                 PRAGMA application_id = {APPLICATION_ID};
                 PRAGMA user_version = 1;"
            ))
            .unwrap();

        let mut store = Store::open(&path).unwrap();
        let notes = store.list_notes().unwrap();
        let titles: Vec<_> = notes.iter().map(|n| n.title.as_deref().unwrap()).collect();
        assert_eq!(titles, ["New", "Old"], "last updates stand in for creation times");
        let created = store.create_note(Some("Newest"), "", &[]).unwrap();
        assert_eq!(store.list_notes().unwrap()[0].id, created.id);
        drop(store);
        assert_eq!(Store::open(&path).unwrap().list_notes().unwrap().len(), 3);
        std::fs::remove_file(path).unwrap();
    }

    /// An Onix Kanban database with a project, a live note with tags and a deleted note.
    fn kanban_db(path: &Path) {
        Connection::open(path)
            .unwrap()
            .execute_batch(&format!(
                "{SCHEMA_V1}
                 CREATE TABLE projects (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
                 INSERT INTO projects (name) VALUES ('Work');
                 INSERT INTO notes (id, title, detail, updated_at, deleted_at)
                 VALUES (3, 'Live', 'body', '2026-01-02 00:00:00+00:00', NULL),
                        (7, 'Gone', '', '2026-01-01 00:00:00+00:00', '2026-01-03 00:00:00+00:00');
                 INSERT INTO tags (id, name) VALUES (2, 'work'), (5, 'unused');
                 INSERT INTO note_tags (note_id, tag_id) VALUES (3, 2);
                 PRAGMA application_id = {KANBAN_APPLICATION_ID};
                 PRAGMA user_version = 7;"
            ))
            .unwrap();
    }

    #[test]
    fn moves_notes_from_kanban() {
        let path = temp_path("move");
        let kanban = temp_path("move-kanban");
        kanban_db(&kanban);

        let mut store = Store::open_moving_from(&path, &kanban).unwrap();
        let notes = store.list_notes().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].id, notes[0].title.as_deref()), (3, Some("Live")));
        assert_eq!(notes[0].detail, "body");
        assert_eq!(notes[0].tags.len(), 1);
        assert_eq!(notes[0].tags[0].name, "work");
        let deleted = store.list_deleted_notes().unwrap();
        assert_eq!(deleted.len(), 1, "deleted notes move too");
        assert_eq!(deleted[0].0.id, 7);
        assert_eq!(store.list_tags().unwrap().len(), 2, "so do unused tags");
        // New notes don't reuse moved ids.
        assert!(store.create_note(Some("New"), "", &[]).unwrap().id > 7);
        drop(store);

        let count = |table: &str| -> i64 {
            Connection::open(&kanban)
                .unwrap()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        for table in ["notes", "tags", "note_tags"] {
            assert_eq!(count(table), 0, "{table} left in kanban");
        }
        assert_eq!(count("projects"), 1, "the rest of kanban is kept");

        // Once the database exists, kanban isn't looked at again.
        Connection::open(&kanban)
            .unwrap()
            .execute(
                "INSERT INTO notes (title, updated_at) VALUES ('Later', '2026-01-04 00:00:00+00:00')",
                [],
            )
            .unwrap();
        let store = Store::open_moving_from(&path, &kanban).unwrap();
        assert_eq!(store.list_notes().unwrap().len(), 2);
        assert_eq!(count("notes"), 1);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(kanban).unwrap();
    }

    #[test]
    fn moves_into_an_empty_database() {
        let path = temp_path("move-empty");
        let kanban = temp_path("move-empty-kanban");
        drop(Store::open(&path).unwrap());
        kanban_db(&kanban);

        let store = Store::open_moving_from(&path, &kanban).unwrap();
        assert_eq!(store.list_notes().unwrap().len(), 1);
        assert_eq!(store.list_tags().unwrap().len(), 2);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(kanban).unwrap();
    }

    #[test]
    fn starts_empty_without_kanban() {
        let path = temp_path("no-kanban");
        let store = Store::open_moving_from(&path, &temp_path("missing-kanban")).unwrap();
        assert!(store.list_notes().unwrap().is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn failed_move_leaves_kanban_alone() {
        let path = temp_path("bad-move");
        let kanban = temp_path("bad-move-kanban");
        kanban_db(&kanban);
        // A note this app can't read.
        Connection::open(&kanban)
            .unwrap()
            .execute(
                "INSERT INTO notes (title, updated_at) VALUES ('Bad', 'not a date')",
                [],
            )
            .unwrap();

        assert!(matches!(
            Store::open_moving_from(&path, &kanban),
            Err(Error::Kanban(_))
        ));
        let notes: i64 = Connection::open(&kanban)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(notes, 3, "nothing was removed");

        // Once fixed, the next open moves them.
        Connection::open(&kanban)
            .unwrap()
            .execute("DELETE FROM notes WHERE title = 'Bad'", [])
            .unwrap();
        let store = Store::open_moving_from(&path, &kanban).unwrap();
        assert_eq!(store.list_notes().unwrap().len(), 1);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(kanban).unwrap();
    }

    #[test]
    fn refuses_to_move_from_foreign_databases() {
        let path = temp_path("foreign-kanban");
        let kanban = temp_path("foreign-kanban-source");
        Connection::open(&kanban)
            .unwrap()
            .execute_batch(SCHEMA_V1)
            .unwrap();
        assert!(matches!(
            Store::open_moving_from(&path, &kanban),
            Err(Error::Kanban(_))
        ));
        let _ = std::fs::remove_file(path);
        std::fs::remove_file(kanban).unwrap();
    }

    #[test]
    fn rejects_foreign_files() {
        let path = temp_path("foreign-text");
        std::fs::write(
            &path,
            "definitely not sqlite, just some text that is long enough",
        )
        .unwrap();
        assert!(matches!(Store::open(&path), Err(Error::Invalid(_))));
        std::fs::remove_file(&path).unwrap();

        let path = temp_path("foreign-db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE notes (id INTEGER)")
            .unwrap();
        assert!(matches!(Store::open(&path), Err(Error::Invalid(_))));
        std::fs::remove_file(&path).unwrap();
    }
}
