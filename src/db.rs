use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, ffi, params};

use crate::model::{Note, Project, Status, Tag, Ticket};

/// Stored in the SQLite header so onix databases can be told apart from others ("ONIX").
const APPLICATION_ID: i32 = 0x4F52_4758;
/// 1 and 2 were single-board `project.db` files; 3 is `data.db` with multiple projects;
/// 4 makes the names of projects that aren't deleted unique; 5 adds notes; 6 adds ticket
/// completion and archiving; 7 adds note tags.
const SCHEMA_VERSION: i32 = 7;
/// The oldest version that can still be upgraded.
const MIN_SCHEMA_VERSION: i32 = 3;

/// Names are compared case-insensitively, so "Work" and "work" can't both exist. Deleted
/// projects don't count, so a name can be reused after deleting its project.
const PROJECT_NAME_INDEX: &str = "projects_name_unique";
const PROJECT_NAME_INDEX_SQL: &str = "
CREATE UNIQUE INDEX projects_name_unique ON projects (name COLLATE NOCASE)
WHERE deleted_at IS NULL;
";

const SCHEMA: &str = "
CREATE TABLE projects (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT    NOT NULL,
    deleted_at TEXT
);
CREATE TABLE tickets (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects (id),
    title      TEXT    NOT NULL,
    details    TEXT    NOT NULL DEFAULT '',
    status     TEXT    NOT NULL CHECK (status IN ('backlog', 'ready', 'in-progress', 'review', 'completed')),
    position   INTEGER NOT NULL,
    created_at TEXT    NOT NULL,
    updated_at TEXT    NOT NULL,
    deleted_at TEXT
);
CREATE INDEX tickets_project_status_position ON tickets (project_id, status, position);
";

/// Added in version 5, so files from before it get it on open.
const NOTES_SCHEMA: &str = "
CREATE TABLE notes (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    title      TEXT,
    detail     TEXT    NOT NULL DEFAULT '',
    updated_at TEXT    NOT NULL,
    deleted_at TEXT
);
";

/// Added in version 6. Tickets already completed count as completed when they last changed.
const TICKET_ARCHIVE_SCHEMA: &str = "
ALTER TABLE tickets ADD COLUMN completed_at TEXT;
ALTER TABLE tickets ADD COLUMN archived_at TEXT;
UPDATE tickets SET completed_at = updated_at WHERE status = 'completed';
";

/// Added in version 7. Tag names are unique regardless of case, like project names. A
/// note's tags go with it when it is purged.
const TAGS_SCHEMA: &str = "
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

/// Completed tickets are archived once they have been completed this long.
const ARCHIVE_AFTER: TimeDelta = TimeDelta::days(7);

/// Tickets shown on the board: neither deleted nor archived.
const LIVE_TICKET: &str = "deleted_at IS NULL AND archived_at IS NULL";

/// (name, declared type, not null, primary key)
type Column = (&'static str, &'static str, bool, bool);

const PROJECT_COLUMNS: &[Column] = &[
    ("id", "INTEGER", false, true),
    ("name", "TEXT", true, false),
    ("deleted_at", "TEXT", false, false),
];

const TICKET_COLUMNS: &[Column] = &[
    ("id", "INTEGER", false, true),
    ("project_id", "INTEGER", true, false),
    ("title", "TEXT", true, false),
    ("details", "TEXT", true, false),
    ("status", "TEXT", true, false),
    ("position", "INTEGER", true, false),
    ("created_at", "TEXT", true, false),
    ("updated_at", "TEXT", true, false),
    ("deleted_at", "TEXT", false, false),
    ("completed_at", "TEXT", false, false),
    ("archived_at", "TEXT", false, false),
];

const NOTE_COLUMNS: &[Column] = &[
    ("id", "INTEGER", false, true),
    ("title", "TEXT", false, false),
    ("detail", "TEXT", true, false),
    ("updated_at", "TEXT", true, false),
    ("deleted_at", "TEXT", false, false),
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
    /// The file exists but is not a usable onix database.
    Invalid(String),
    NotFound(i64),
    ProjectNotFound(i64),
    NoteNotFound(i64),
    /// Another project that isn't deleted already has this name.
    DuplicateProjectName(String),
    /// Another tag already has this name.
    DuplicateTagName(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Sqlite(e) => write!(f, "database error: {e}"),
            Error::Invalid(reason) => write!(f, "not a valid onix database: {reason}"),
            Error::NotFound(id) => write!(f, "ticket #{id} no longer exists"),
            Error::ProjectNotFound(id) => write!(f, "project #{id} no longer exists"),
            Error::NoteNotFound(id) => write!(f, "note #{id} no longer exists"),
            Error::DuplicateProjectName(name) => {
                write!(f, "a project named “{name}” already exists")
            }
            Error::DuplicateTagName(name) => write!(f, "a tag named “{name}” already exists"),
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

impl ToSql for Status {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.as_str()))
    }
}

impl FromSql for Status {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        Status::parse(text)
            .ok_or_else(|| FromSqlError::Other(format!("unknown status {text:?}").into()))
    }
}

/// `$XDG_CONFIG_HOME/onix/data.db`, normally `~/.config/onix/data.db`.
pub fn default_path() -> PathBuf {
    gtk::glib::user_config_dir().join("onix").join("data.db")
}

const TICKET_SELECT: &str = "SELECT id, title, details, status, created_at, updated_at,
     completed_at, archived_at FROM tickets";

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

    fn create(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(&format!(
            "BEGIN;
             {SCHEMA}
             {PROJECT_NAME_INDEX_SQL}
             {NOTES_SCHEMA}
             {TICKET_ARCHIVE_SCHEMA}
             {TAGS_SCHEMA}
             PRAGMA application_id = {APPLICATION_ID};
             PRAGMA user_version = {SCHEMA_VERSION};
             COMMIT;"
        ))?;
        Ok(Self { conn })
    }

    /// Reads every row once, so bad data is reported at startup rather than mid-session.
    fn check_readable(&self) -> Result<()> {
        let unreadable = |e: Error| Error::Invalid(format!("contains unreadable data ({e})"));
        for project in self.list_projects().map_err(unreadable)? {
            self.list(project.id).map_err(unreadable)?;
            self.list_archived_tickets(project.id).map_err(unreadable)?;
            self.list_deleted_tickets(project.id).map_err(unreadable)?;
        }
        self.list_notes().map_err(unreadable)?;
        self.list_deleted_notes().map_err(unreadable)?;
        self.list_tags().map_err(unreadable)?;
        Ok(())
    }

    /// Projects that aren't deleted, oldest first.
    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, name FROM projects WHERE deleted_at IS NULL ORDER BY id")?;
        let projects = stmt
            .query_map([], |r| {
                Ok(Project {
                    id: r.get(0)?,
                    name: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(projects)
    }

    pub fn get_project(&self, id: i64) -> Result<Project> {
        self.conn
            .query_row(
                "SELECT id, name FROM projects WHERE id = ?1 AND deleted_at IS NULL",
                [id],
                |r| {
                    Ok(Project {
                        id: r.get(0)?,
                        name: r.get(1)?,
                    })
                },
            )
            .optional()?
            .ok_or(Error::ProjectNotFound(id))
    }

    pub fn create_project(&mut self, name: &str) -> Result<Project> {
        self.conn
            .execute("INSERT INTO projects (name) VALUES (?1)", [name])
            .map_err(|e| duplicate_project_name(e, name))?;
        Ok(Project {
            id: self.conn.last_insert_rowid(),
            name: name.to_owned(),
        })
    }

    pub fn update_project(&mut self, id: i64, name: &str) -> Result<Project> {
        let changed = self
            .conn
            .execute(
                "UPDATE projects SET name = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                params![id, name],
            )
            .map_err(|e| duplicate_project_name(e, name))?;
        if changed == 0 {
            return Err(Error::ProjectNotFound(id));
        }
        self.get_project(id)
    }

    /// Soft-deletes a project. Its tickets are left as they are, but can no longer be reached.
    pub fn delete_project(&mut self, id: i64) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE projects SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
            params![id, Utc::now()],
        )?;
        if changed == 0 {
            return Err(Error::ProjectNotFound(id));
        }
        Ok(())
    }

    /// Deleted projects with their deletion times, most recently deleted first.
    pub fn list_deleted_projects(&self) -> Result<Vec<(Project, DateTime<Utc>)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, deleted_at FROM projects
             WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC",
        )?;
        let projects = stmt
            .query_map([], |r| {
                Ok((
                    Project {
                        id: r.get(0)?,
                        name: r.get(1)?,
                    },
                    r.get(2)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(projects)
    }

    /// Undeletes a project. Fails if another project has taken its name meanwhile.
    pub fn restore_project(&mut self, id: i64) -> Result<Project> {
        let name: String = self
            .conn
            .query_row(
                "SELECT name FROM projects WHERE id = ?1 AND deleted_at IS NOT NULL",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::ProjectNotFound(id))?;
        self.conn
            .execute("UPDATE projects SET deleted_at = NULL WHERE id = ?1", [id])
            .map_err(|e| duplicate_project_name(e, &name))?;
        self.get_project(id)
    }

    /// Removes a deleted project and all of its tickets from the database for good. Projects
    /// that aren't deleted can't be purged, so this never removes a live board.
    pub fn purge_project(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let deleted = tx
            .query_row(
                "SELECT 1 FROM projects WHERE id = ?1 AND deleted_at IS NOT NULL",
                [id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !deleted {
            return Err(Error::ProjectNotFound(id));
        }
        tx.execute("DELETE FROM tickets WHERE project_id = ?1", [id])?;
        tx.execute("DELETE FROM projects WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Tickets of a project that are neither deleted nor archived, ordered by their position within each column.
    pub fn list(&self, project_id: i64) -> Result<Vec<Ticket>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{TICKET_SELECT} WHERE project_id = ?1 AND {LIVE_TICKET} ORDER BY position, id"
        ))?;
        let tickets = stmt
            .query_map([project_id], ticket_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tickets)
    }

    pub fn get(&self, id: i64) -> Result<Ticket> {
        self.conn
            .query_row(
                &format!("{TICKET_SELECT} WHERE id = ?1 AND {LIVE_TICKET}"),
                [id],
                ticket_from_row,
            )
            .optional()?
            .ok_or(Error::NotFound(id))
    }

    /// Inserts a ticket at the top of its column in `project_id`.
    pub fn create_ticket(
        &mut self,
        project_id: i64,
        status: Status,
        title: &str,
        details: &str,
    ) -> Result<Ticket> {
        let now = Utc::now();
        let tx = self.conn.transaction()?;
        let project_exists = tx
            .query_row(
                "SELECT 1 FROM projects WHERE id = ?1 AND deleted_at IS NULL",
                [project_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !project_exists {
            return Err(Error::ProjectNotFound(project_id));
        }
        shift_down(&tx, project_id, status)?;
        let completed_at = (status == Status::Completed).then_some(now);
        tx.execute(
            "INSERT INTO tickets
                 (project_id, title, details, status, position, created_at, updated_at, completed_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5, ?6)",
            params![project_id, title, details, status, now, completed_at],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        self.get(id)
    }

    pub fn update_ticket(&mut self, id: i64, title: &str, details: &str) -> Result<Ticket> {
        let changed = self.conn.execute(
            &format!(
                "UPDATE tickets SET title = ?2, details = ?3, updated_at = ?4
                 WHERE id = ?1 AND {LIVE_TICKET}"
            ),
            params![id, title, details, Utc::now()],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(id));
        }
        self.get(id)
    }

    /// Soft-deletes a ticket: it stays in the table with `deleted_at` set, and is hidden
    /// from every other query. Archived tickets can be deleted too, and stay archived.
    pub fn delete_ticket(&mut self, id: i64) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE tickets SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
            params![id, Utc::now()],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(id));
        }
        Ok(())
    }

    /// Deleted tickets of a project, by id.
    pub fn list_deleted_tickets(&self, project_id: i64) -> Result<Vec<Ticket>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{TICKET_SELECT} WHERE project_id = ?1 AND deleted_at IS NOT NULL ORDER BY id"
        ))?;
        let tickets = stmt
            .query_map([project_id], ticket_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tickets)
    }

    /// Undeletes a ticket, putting it back at the top of the column it was deleted from, or
    /// back among the archived tickets if it was archived.
    pub fn restore_ticket(&mut self, id: i64) -> Result<Ticket> {
        let tx = self.conn.transaction()?;
        let (project_id, status): (i64, Status) = tx
            .query_row(
                "SELECT project_id, status FROM tickets WHERE id = ?1 AND deleted_at IS NOT NULL",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound(id))?;
        shift_down(&tx, project_id, status)?;
        tx.execute(
            "UPDATE tickets SET deleted_at = NULL, position = 0 WHERE id = ?1",
            [id],
        )?;
        let ticket = tx.query_row(
            &format!("{TICKET_SELECT} WHERE id = ?1"),
            [id],
            ticket_from_row,
        )?;
        tx.commit()?;
        Ok(ticket)
    }

    /// Archives the tickets completed at least `ARCHIVE_AFTER` before `now`. Returns how many.
    pub fn archive_completed(&mut self, now: DateTime<Utc>) -> Result<usize> {
        let archived = self.conn.execute(
            &format!(
                "UPDATE tickets SET archived_at = ?1
                 WHERE status = 'completed' AND completed_at <= ?2 AND {LIVE_TICKET}"
            ),
            params![now, now - ARCHIVE_AFTER],
        )?;
        Ok(archived)
    }

    /// Archived tickets of a project that aren't deleted, most recently completed first.
    pub fn list_archived_tickets(&self, project_id: i64) -> Result<Vec<Ticket>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{TICKET_SELECT} WHERE project_id = ?1 AND archived_at IS NOT NULL
             AND deleted_at IS NULL ORDER BY completed_at DESC, id DESC"
        ))?;
        let tickets = stmt
            .query_map([project_id], ticket_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tickets)
    }

    /// Puts an archived ticket back at the top of the Completed column. Its completion date
    /// becomes now, so it stays there for another `ARCHIVE_AFTER`.
    pub fn unarchive_ticket(&mut self, id: i64) -> Result<Ticket> {
        let tx = self.conn.transaction()?;
        let (project_id, status): (i64, Status) = tx
            .query_row(
                "SELECT project_id, status FROM tickets
                 WHERE id = ?1 AND archived_at IS NOT NULL AND deleted_at IS NULL",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound(id))?;
        shift_down(&tx, project_id, status)?;
        tx.execute(
            "UPDATE tickets SET archived_at = NULL, completed_at = ?2, position = 0 WHERE id = ?1",
            params![id, Utc::now()],
        )?;
        tx.commit()?;
        self.get(id)
    }

    /// Removes a deleted ticket from the database for good. Tickets that aren't deleted can't
    /// be purged.
    pub fn purge_ticket(&mut self, id: i64) -> Result<()> {
        let changed = self.conn.execute(
            "DELETE FROM tickets WHERE id = ?1 AND deleted_at IS NOT NULL",
            [id],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(id));
        }
        Ok(())
    }

    /// Moves a ticket to `index` within the `status` column of its project (which may be its
    /// current column).
    pub fn move_ticket(&mut self, id: i64, status: Status, index: usize) -> Result<()> {
        let tx = self.conn.transaction()?;
        let (project_id, current): (i64, Status) = tx
            .query_row(
                &format!("SELECT project_id, status FROM tickets WHERE id = ?1 AND {LIVE_TICKET}"),
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound(id))?;

        let mut order: Vec<i64> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT id FROM tickets
                 WHERE project_id = ?1 AND status = ?2 AND id <> ?3 AND {LIVE_TICKET}
                 ORDER BY position, id"
            ))?;
            stmt.query_map(params![project_id, status, id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        order.insert(index.min(order.len()), id);

        // Completing a ticket records when; moving it out of Completed forgets it again.
        if current != status {
            let now = Utc::now();
            let completed_at = (status == Status::Completed).then_some(now);
            tx.execute(
                "UPDATE tickets SET status = ?2, updated_at = ?3, completed_at = ?4 WHERE id = ?1",
                params![id, status, now, completed_at],
            )?;
        }
        {
            let mut stmt = tx.prepare("UPDATE tickets SET position = ?2 WHERE id = ?1")?;
            for (position, ticket_id) in order.iter().enumerate() {
                stmt.execute(params![ticket_id, position as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Notes that aren't deleted, most recently updated first.
    pub fn list_notes(&self) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "{NOTE_SELECT} WHERE deleted_at IS NULL ORDER BY updated_at DESC, id DESC"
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
        tx.execute(
            "INSERT INTO notes (title, detail, updated_at) VALUES (?1, ?2, ?3)",
            params![title, detail, Utc::now()],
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

/// Makes room at the top of the `status` column of `project_id`'s board.
fn shift_down(conn: &Connection, project_id: i64, status: Status) -> Result<()> {
    conn.execute(
        &format!(
            "UPDATE tickets SET position = position + 1
             WHERE project_id = ?1 AND status = ?2 AND {LIVE_TICKET}"
        ),
        params![project_id, status],
    )?;
    Ok(())
}

/// Turns a unique-index violation on the project name into `DuplicateProjectName`.
fn duplicate_project_name(e: rusqlite::Error, name: &str) -> Error {
    on_unique_violation(e, || Error::DuplicateProjectName(name.to_owned()))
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

fn ticket_from_row(row: &Row<'_>) -> rusqlite::Result<Ticket> {
    Ok(Ticket {
        id: row.get(0)?,
        title: row.get(1)?,
        details: row.get(2)?,
        status: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        completed_at: row.get(6)?,
        archived_at: row.get(7)?,
    })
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

fn validate(conn: &Connection) -> Result<()> {
    // The first read is where SQLite notices a file that is not a database at all.
    let application_id: i32 = conn
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(|e| Error::Invalid(format!("file is not a SQLite database ({e})")))?;
    if application_id != APPLICATION_ID {
        return Err(Error::Invalid("SQLite file was not created by onix".into()));
    }

    let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if !(MIN_SCHEMA_VERSION..=SCHEMA_VERSION).contains(&version) {
        return Err(Error::Invalid(format!(
            "unsupported schema version {version} (expected {SCHEMA_VERSION}); \
             files from before multi-project support can't be opened"
        )));
    }

    let integrity: String = conn.pragma_query_value(None, "quick_check", |r| r.get(0))?;
    if integrity != "ok" {
        return Err(Error::Invalid(format!(
            "integrity check failed: {integrity}"
        )));
    }

    validate_table(conn, "projects", PROJECT_COLUMNS)?;
    // Files from before version 6 don't have the archiving columns yet; they get them below.
    let ticket_columns = if version >= 6 {
        TICKET_COLUMNS
    } else {
        &TICKET_COLUMNS[..TICKET_COLUMNS.len() - 2]
    };
    validate_table(conn, "tickets", ticket_columns)?;

    let references_projects: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM pragma_foreign_key_list('tickets')
         WHERE \"table\" = 'projects' AND \"from\" = 'project_id' AND \"to\" = 'id'",
        [],
        |r| r.get(0),
    )?;
    if !references_projects {
        return Err(Error::Invalid(
            "`tickets.project_id` is not a foreign key to `projects.id`".into(),
        ));
    }

    if version == 3 {
        conn.execute_batch(&format!(
            "BEGIN;
             {PROJECT_NAME_INDEX_SQL}
             PRAGMA user_version = 4;
             COMMIT;"
        ))
        .map_err(|e| {
            let _ = conn.execute_batch("ROLLBACK");
            Error::Invalid(format!(
                "could not make project names unique; rename duplicate projects first ({e})"
            ))
        })?;
    }
    let unique_names: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM pragma_index_list('projects')
         WHERE name = ?1 AND \"unique\" AND partial",
        [PROJECT_NAME_INDEX],
        |r| r.get(0),
    )?;
    if !unique_names {
        return Err(Error::Invalid(format!(
            "missing unique index `{PROJECT_NAME_INDEX}` on project names"
        )));
    }

    if version <= 4 {
        conn.execute_batch(&format!(
            "BEGIN;
             {NOTES_SCHEMA}
             PRAGMA user_version = 5;
             COMMIT;"
        ))
        .map_err(|e| {
            let _ = conn.execute_batch("ROLLBACK");
            Error::Invalid(format!("could not add the notes table ({e})"))
        })?;
    }
    validate_table(conn, "notes", NOTE_COLUMNS)?;

    if version <= 5 {
        conn.execute_batch(&format!(
            "BEGIN;
             {TICKET_ARCHIVE_SCHEMA}
             PRAGMA user_version = 6;
             COMMIT;"
        ))
        .map_err(|e| {
            let _ = conn.execute_batch("ROLLBACK");
            Error::Invalid(format!("could not add ticket archiving ({e})"))
        })?;
    }
    validate_table(conn, "tickets", TICKET_COLUMNS)?;

    if version <= 6 {
        conn.execute_batch(&format!(
            "BEGIN;
             {TAGS_SCHEMA}
             PRAGMA user_version = {SCHEMA_VERSION};
             COMMIT;"
        ))
        .map_err(|e| {
            let _ = conn.execute_batch("ROLLBACK");
            Error::Invalid(format!("could not add note tags ({e})"))
        })?;
    }
    validate_table(conn, "tags", TAG_COLUMNS)?;
    validate_table(conn, "note_tags", NOTE_TAG_COLUMNS)?;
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
        let path = std::env::temp_dir().join(format!("onix-test-{}-{name}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn creates_nested_directory_and_reopens() {
        let dir = std::env::temp_dir().join(format!("onix-test-{}-dir", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("onix").join("data.db");

        let mut store = Store::open(&path).unwrap();
        assert!(store.list_projects().unwrap().is_empty(), "starts empty");
        let project = store.create_project("Work").unwrap();
        store
            .create_ticket(project.id, Status::Backlog, "first", "")
            .unwrap();
        let second = store
            .create_ticket(project.id, Status::Backlog, "second", "**hi**")
            .unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        let projects = store.list_projects().unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].name, "Work");
        let tickets = store.list(project.id).unwrap();
        assert_eq!(tickets.len(), 2);
        assert_eq!(tickets[0].id, second.id, "new tickets go to the top");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_projects_separate() {
        let path = temp_path("projects");
        let mut store = Store::open(&path).unwrap();
        let work = store.create_project("Work").unwrap();
        let home = store.create_project("Home").unwrap();
        let w1 = store
            .create_ticket(work.id, Status::Ready, "w1", "")
            .unwrap();
        let h1 = store
            .create_ticket(home.id, Status::Ready, "h1", "")
            .unwrap();
        let w2 = store
            .create_ticket(work.id, Status::Ready, "w2", "")
            .unwrap();

        let ids = |store: &Store, project: i64| -> Vec<i64> {
            store.list(project).unwrap().iter().map(|t| t.id).collect()
        };
        assert_eq!(ids(&store, work.id), vec![w2.id, w1.id]);
        assert_eq!(ids(&store, home.id), vec![h1.id]);

        // Reordering in one project leaves the other's positions alone.
        store.move_ticket(w2.id, Status::Ready, 1).unwrap();
        assert_eq!(ids(&store, work.id), vec![w1.id, w2.id]);
        assert_eq!(ids(&store, home.id), vec![h1.id]);

        assert!(matches!(
            store.create_ticket(999, Status::Ready, "orphan", ""),
            Err(Error::ProjectNotFound(999))
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn enforces_project_foreign_key() {
        let path = temp_path("fk");
        let store = Store::open(&path).unwrap();
        let result = store.conn.execute(
            "INSERT INTO tickets (project_id, title, status, position, created_at, updated_at)
             VALUES (999, 'x', 'ready', 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        );
        assert!(result.is_err(), "foreign keys are enforced");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn moves_between_and_within_columns() {
        let path = temp_path("move");
        let mut store = Store::open(&path).unwrap();
        let p = store.create_project("Work").unwrap().id;
        let a = store.create_ticket(p, Status::Ready, "a", "").unwrap();
        let b = store.create_ticket(p, Status::Ready, "b", "").unwrap();
        let c = store.create_ticket(p, Status::Review, "c", "").unwrap();

        store.move_ticket(b.id, Status::Ready, 1).unwrap();
        store.move_ticket(c.id, Status::Ready, 1).unwrap();
        let ready: Vec<i64> = store
            .list(p)
            .unwrap()
            .into_iter()
            .filter(|t| t.status == Status::Ready)
            .map(|t| t.id)
            .collect();
        assert_eq!(ready, vec![a.id, c.id, b.id]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn soft_deletes_tickets() {
        let path = temp_path("delete");
        let mut store = Store::open(&path).unwrap();
        let p = store.create_project("Work").unwrap().id;
        let a = store.create_ticket(p, Status::Backlog, "a", "").unwrap();
        let b = store.create_ticket(p, Status::Backlog, "b", "").unwrap();

        store.delete_ticket(a.id).unwrap();
        let ids: Vec<i64> = store.list(p).unwrap().into_iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![b.id]);
        assert!(matches!(store.get(a.id), Err(Error::NotFound(_))));
        assert!(matches!(store.delete_ticket(a.id), Err(Error::NotFound(_))));
        assert!(matches!(
            store.update_ticket(a.id, "x", ""),
            Err(Error::NotFound(_))
        ));
        assert!(matches!(
            store.move_ticket(a.id, Status::Ready, 0),
            Err(Error::NotFound(_))
        ));

        // The row is kept, with its deletion time.
        let (title, deleted_at): (String, Option<String>) = store
            .conn
            .query_row(
                "SELECT title, deleted_at FROM tickets WHERE id = ?1",
                [a.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(title, "a");
        assert!(deleted_at.is_some());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn renames_and_soft_deletes_projects() {
        let path = temp_path("project-crud");
        let mut store = Store::open(&path).unwrap();
        let work = store.create_project("Work").unwrap();
        let home = store.create_project("Home").unwrap();

        let renamed = store.update_project(work.id, "Office").unwrap();
        assert_eq!(renamed.name, "Office");
        assert_eq!(store.get_project(work.id).unwrap().name, "Office");

        store.delete_project(work.id).unwrap();
        let ids: Vec<i64> = store
            .list_projects()
            .unwrap()
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, vec![home.id]);
        assert!(matches!(
            store.get_project(work.id),
            Err(Error::ProjectNotFound(_))
        ));
        assert!(matches!(
            store.update_project(work.id, "x"),
            Err(Error::ProjectNotFound(_))
        ));
        assert!(matches!(
            store.delete_project(work.id),
            Err(Error::ProjectNotFound(_))
        ));
        assert!(matches!(
            store.create_ticket(work.id, Status::Ready, "t", ""),
            Err(Error::ProjectNotFound(_))
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn project_names_are_unique_among_live_projects() {
        let path = temp_path("unique-names");
        let mut store = Store::open(&path).unwrap();
        let work = store.create_project("Work").unwrap();
        let home = store.create_project("Home").unwrap();

        assert!(matches!(
            store.create_project("work"),
            Err(Error::DuplicateProjectName(_))
        ));
        assert!(matches!(
            store.update_project(home.id, "WORK"),
            Err(Error::DuplicateProjectName(_))
        ));
        // Renaming a project to itself, in another case, is fine.
        store.update_project(work.id, "work").unwrap();

        // A deleted project's name is free, but it can't be restored while it's taken.
        store.delete_project(work.id).unwrap();
        let new_work = store.create_project("Work").unwrap();
        assert!(matches!(
            store.restore_project(work.id),
            Err(Error::DuplicateProjectName(_))
        ));
        store.delete_project(new_work.id).unwrap();
        assert_eq!(store.restore_project(work.id).unwrap().name, "work");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn lists_and_restores_deleted_projects() {
        let path = temp_path("restore-projects");
        let mut store = Store::open(&path).unwrap();
        let a = store.create_project("A").unwrap();
        let b = store.create_project("B").unwrap();
        store.delete_project(a.id).unwrap();
        store.delete_project(b.id).unwrap();

        let deleted: Vec<i64> = store
            .list_deleted_projects()
            .unwrap()
            .iter()
            .map(|(p, _)| p.id)
            .collect();
        assert_eq!(deleted, vec![b.id, a.id], "most recently deleted first");

        store.restore_project(a.id).unwrap();
        assert_eq!(store.list_projects().unwrap()[0].id, a.id);
        assert_eq!(store.list_deleted_projects().unwrap().len(), 1);
        assert!(matches!(
            store.restore_project(a.id),
            Err(Error::ProjectNotFound(_))
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn purges_only_deleted_projects() {
        let path = temp_path("purge");
        let mut store = Store::open(&path).unwrap();
        let live = store.create_project("Live").unwrap();
        let gone = store.create_project("Gone").unwrap();
        store
            .create_ticket(live.id, Status::Ready, "keep", "")
            .unwrap();
        let t = store
            .create_ticket(gone.id, Status::Ready, "t", "")
            .unwrap();
        store.delete_ticket(t.id).unwrap();
        store
            .create_ticket(gone.id, Status::Ready, "u", "")
            .unwrap();

        assert!(matches!(
            store.purge_project(live.id),
            Err(Error::ProjectNotFound(_))
        ));
        store.delete_project(gone.id).unwrap();
        store.purge_project(gone.id).unwrap();

        let count = |sql: &str| -> i64 { store.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM projects"), 1);
        assert_eq!(
            count("SELECT COUNT(*) FROM tickets"),
            1,
            "its tickets go too"
        );
        assert!(store.list_deleted_projects().unwrap().is_empty());
        assert_eq!(store.list(live.id).unwrap().len(), 1);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn lists_and_restores_deleted_tickets() {
        let path = temp_path("restore-tickets");
        let mut store = Store::open(&path).unwrap();
        let p = store.create_project("Work").unwrap().id;
        let other = store.create_project("Home").unwrap().id;
        let a = store.create_ticket(p, Status::Review, "a", "").unwrap();
        let b = store.create_ticket(p, Status::Review, "b", "").unwrap();
        let c = store.create_ticket(other, Status::Review, "c", "").unwrap();
        store.delete_ticket(a.id).unwrap();
        store.delete_ticket(c.id).unwrap();

        let deleted: Vec<i64> = store
            .list_deleted_tickets(p)
            .unwrap()
            .iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(deleted, vec![a.id], "only this project's tickets");

        // `a` was below `b`; it comes back at the top of its column.
        let restored = store.restore_ticket(a.id).unwrap();
        assert_eq!(restored.status, Status::Review);
        let ids: Vec<i64> = store.list(p).unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![a.id, b.id]);
        assert!(store.list_deleted_tickets(p).unwrap().is_empty());
        assert!(matches!(
            store.restore_ticket(a.id),
            Err(Error::NotFound(_))
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn purges_only_deleted_tickets() {
        let path = temp_path("purge-tickets");
        let mut store = Store::open(&path).unwrap();
        let p = store.create_project("Work").unwrap().id;
        let live = store.create_ticket(p, Status::Ready, "live", "").unwrap();
        let gone = store.create_ticket(p, Status::Ready, "gone", "").unwrap();

        assert!(matches!(
            store.purge_ticket(live.id),
            Err(Error::NotFound(_))
        ));
        store.delete_ticket(gone.id).unwrap();
        store.purge_ticket(gone.id).unwrap();

        assert!(store.list_deleted_tickets(p).unwrap().is_empty());
        assert!(matches!(
            store.restore_ticket(gone.id),
            Err(Error::NotFound(_))
        ));
        let rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM tickets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1, "the row is gone, not just hidden");
        assert_eq!(store.list(p).unwrap()[0].id, live.id);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn migrates_version_3_files() {
        let path = temp_path("migrate-v3");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(&format!(
            "{SCHEMA}
             INSERT INTO projects (name) VALUES ('Work');
             PRAGMA application_id = {APPLICATION_ID};
             PRAGMA user_version = 3;"
        ))
        .unwrap();
        drop(conn);

        let mut store = Store::open(&path).unwrap();
        assert!(matches!(
            store.create_project("Work"),
            Err(Error::DuplicateProjectName(_))
        ));
        drop(store);
        let version: i32 = Connection::open(&path)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        std::fs::remove_file(&path).unwrap();

        // Duplicate names from before the constraint are reported, and the file is left alone.
        let path = temp_path("migrate-v3-duplicates");
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "{SCHEMA}
                 INSERT INTO projects (name) VALUES ('Work'), ('work');
                 PRAGMA application_id = {APPLICATION_ID};
                 PRAGMA user_version = 3;"
            ))
            .unwrap();
        let Err(Error::Invalid(reason)) = Store::open(&path) else {
            panic!("duplicate names accepted");
        };
        assert!(reason.contains("rename duplicate projects"), "{reason}");
        std::fs::remove_file(&path).unwrap();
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
        assert_eq!(ids(&store), vec![b.id, a.id], "most recently updated first");
        let updated = store
            .update_note(a.id, Some("Title"), "changed", None)
            .unwrap();
        assert_eq!(updated.detail, "changed");
        assert_eq!(ids(&store), vec![a.id, b.id]);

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
        assert_eq!(ids(&store), vec![a.id, b.id]);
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
    fn migrates_version_4_files() {
        let path = temp_path("migrate-v4");
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "{SCHEMA}
                 {PROJECT_NAME_INDEX_SQL}
                 PRAGMA application_id = {APPLICATION_ID};
                 PRAGMA user_version = 4;"
            ))
            .unwrap();

        let mut store = Store::open(&path).unwrap();
        store.create_note(None, "hello", &[]).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.list_notes().unwrap().len(), 1);
        let version: i32 = store
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn records_and_clears_completion_dates() {
        let path = temp_path("completion");
        let mut store = Store::open(&path).unwrap();
        let p = store.create_project("Work").unwrap().id;
        let a = store.create_ticket(p, Status::Review, "a", "").unwrap();
        assert_eq!(a.completed_at, None);
        let done = store
            .create_ticket(p, Status::Completed, "done", "")
            .unwrap();
        assert!(done.completed_at.is_some(), "created as completed");

        store.move_ticket(a.id, Status::Completed, 0).unwrap();
        let completed_at = store.get(a.id).unwrap().completed_at;
        assert!(completed_at.is_some());
        // Reordering within Completed keeps the date.
        store.move_ticket(a.id, Status::Completed, 1).unwrap();
        assert_eq!(store.get(a.id).unwrap().completed_at, completed_at);
        store.move_ticket(a.id, Status::Ready, 0).unwrap();
        assert_eq!(store.get(a.id).unwrap().completed_at, None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn archives_tickets_a_week_after_completion() {
        let path = temp_path("archive");
        let mut store = Store::open(&path).unwrap();
        let p = store.create_project("Work").unwrap().id;
        let old = store
            .create_ticket(p, Status::Completed, "old", "")
            .unwrap();
        let recent = store
            .create_ticket(p, Status::Completed, "recent", "")
            .unwrap();
        let open = store.create_ticket(p, Status::Ready, "open", "").unwrap();
        let completed_at = old.completed_at.unwrap();

        let soon = completed_at + ARCHIVE_AFTER - TimeDelta::seconds(1);
        assert_eq!(store.archive_completed(soon).unwrap(), 0);
        store
            .conn
            .execute(
                "UPDATE tickets SET completed_at = ?2 WHERE id = ?1",
                params![old.id, completed_at - TimeDelta::days(1)],
            )
            .unwrap();
        assert_eq!(store.archive_completed(soon).unwrap(), 1);

        let ids: Vec<i64> = store.list(p).unwrap().iter().map(|t| t.id).collect();
        assert_eq!(
            ids,
            vec![recent.id, open.id],
            "archived tickets leave the board"
        );
        assert!(matches!(store.get(old.id), Err(Error::NotFound(_))));
        assert!(matches!(
            store.move_ticket(old.id, Status::Ready, 0),
            Err(Error::NotFound(_))
        ));
        let archived = store.list_archived_tickets(p).unwrap();
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].id, old.id);
        assert!(archived[0].archived_at.is_some());

        // Deleted while archived, it goes back to the archive when restored.
        store.delete_ticket(old.id).unwrap();
        assert!(store.list_archived_tickets(p).unwrap().is_empty());
        assert!(store.restore_ticket(old.id).unwrap().archived_at.is_some());
        assert_eq!(store.list_archived_tickets(p).unwrap().len(), 1);

        // Unarchived, it is back on top of Completed, with a fresh completion date.
        let restored = store.unarchive_ticket(old.id).unwrap();
        assert_eq!(restored.status, Status::Completed);
        assert!(restored.completed_at.unwrap() > completed_at);
        assert_eq!(store.list(p).unwrap()[0].id, old.id);
        assert!(store.list_archived_tickets(p).unwrap().is_empty());
        assert!(matches!(
            store.unarchive_ticket(old.id),
            Err(Error::NotFound(_))
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn migrates_version_5_files() {
        let path = temp_path("migrate-v5");
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "{SCHEMA}
                 {PROJECT_NAME_INDEX_SQL}
                 {NOTES_SCHEMA}
                 INSERT INTO projects (name) VALUES ('Work');
                 INSERT INTO tickets (project_id, title, status, position, created_at, updated_at)
                 VALUES (1, 'done', 'completed', 0, '2026-01-01 00:00:00+00:00',
                         '2026-01-02 00:00:00+00:00'),
                        (1, 'open', 'ready', 0, '2026-01-01 00:00:00+00:00',
                         '2026-01-02 00:00:00+00:00');
                 PRAGMA application_id = {APPLICATION_ID};
                 PRAGMA user_version = 5;"
            ))
            .unwrap();

        let mut store = Store::open(&path).unwrap();
        let tickets = store.list(1).unwrap();
        let done = tickets.iter().find(|t| t.title == "done").unwrap();
        let open = tickets.iter().find(|t| t.title == "open").unwrap();
        assert_eq!(done.completed_at, Some(done.updated_at));
        assert_eq!(open.completed_at, None);
        assert_eq!(store.archive_completed(Utc::now()).unwrap(), 1);
        drop(store);
        let version: i32 = Connection::open(&path)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        std::fs::remove_file(&path).unwrap();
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
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn migrates_version_6_files() {
        let path = temp_path("migrate-v6");
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "{SCHEMA}
                 {PROJECT_NAME_INDEX_SQL}
                 {NOTES_SCHEMA}
                 {TICKET_ARCHIVE_SCHEMA}
                 INSERT INTO notes (title, detail, updated_at)
                 VALUES ('Old', '', '2026-01-01 00:00:00+00:00');
                 PRAGMA application_id = {APPLICATION_ID};
                 PRAGMA user_version = 6;"
            ))
            .unwrap();

        let mut store = Store::open(&path).unwrap();
        assert!(store.list_notes().unwrap()[0].tags.is_empty());
        let tag = store.create_tag("old").unwrap();
        store
            .update_note(1, Some("Old"), "", Some(&[tag.id]))
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_note(1).unwrap().tags, [tag]);
        let version: i32 = store
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn rejects_foreign_and_old_files() {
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
            .execute_batch("CREATE TABLE tickets (id INTEGER)")
            .unwrap();
        assert!(matches!(Store::open(&path), Err(Error::Invalid(_))));
        std::fs::remove_file(&path).unwrap();

        // A single-board `project.db` from before projects existed.
        let path = temp_path("old-version");
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TABLE tickets (id INTEGER PRIMARY KEY);
                 PRAGMA application_id = {APPLICATION_ID};
                 PRAGMA user_version = 2;"
            ))
            .unwrap();
        let Err(Error::Invalid(reason)) = Store::open(&path) else {
            panic!("old schema accepted");
        };
        assert!(reason.contains("schema version 2"), "{reason}");
        std::fs::remove_file(&path).unwrap();
    }
}
