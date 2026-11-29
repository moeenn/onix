//! Table of notes, the table of deleted notes, and the page showing one note.

use std::ops::Range;

use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Cell, Clear, Paragraph, Row, Table, TableState};

use super::dialog::{Confirm, Menu, MenuItem};
use super::note_editor::NoteEditor;
use super::widgets::{
    DIM, LineInput, Search, card, clamp, copy_to_clipboard, find_matches, format_time,
    highlighted, inset, is_plain, render_status_page, truncate, wrap,
};
use super::{Action, Command, Ctx, Reply, View};
use crate::model::Note;

/// How much of a note's detail stands in for a missing title.
const PREVIEW_CHARS: usize = 60;
/// Width of the table's time column.
const TIME_WIDTH: u16 = 20;
/// The note page is at most this wide.
const PAGE_WIDTH: u16 = 100;
/// Width of the search box shown over a note.
const SEARCH_WIDTH: u16 = 40;

fn confirm_delete(note: &Note) -> Box<Confirm> {
    Confirm::new(
        "Delete note?",
        format!(
            "“{}” can be restored from Deleted Notes.",
            display_title(note)
        ),
        "Delete",
        Command::DeleteNote(note.id),
    )
}

fn confirm_purge(note: &Note) -> Box<Confirm> {
    Confirm::new(
        "Delete permanently?",
        format!(
            "“{}” will be erased. This can't be undone.",
            display_title(note)
        ),
        "Delete Permanently",
        Command::PurgeNote(note.id),
    )
}

fn restore(id: i64, ctx: &mut Ctx) -> bool {
    let result = ctx.store.restore_note(id);
    ctx.report(result, "Note restored", "Could not restore note")
        .is_some()
}

/// Moves the selection with an arrow (or vi) key among `len` rows, returning whether `key`
/// was one.
fn move_selection(table: &mut TableState, key: &KeyEvent, len: usize) -> bool {
    if !is_plain(key) {
        return false;
    }
    let last = len.saturating_sub(1);
    let s = table.selected().unwrap_or(0);
    let next = match key.code {
        KeyCode::Up | KeyCode::Char('k') => s.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => (s + 1).min(last),
        KeyCode::Home => 0,
        KeyCode::End => last,
        _ => return false,
    };
    table.select((len > 0).then_some(next));
    true
}

/// Keeps the selection within `len` rows, such as after some were removed.
fn clamp_selection(table: &mut TableState, len: usize) {
    let selected = table.selected().unwrap_or(0).min(len.saturating_sub(1));
    table.select((len > 0).then_some(selected));
}

/// Draws a table of note titles, with `time_label` heading the times beside them.
fn render_table<'a>(
    frame: &mut Frame,
    area: Rect,
    notes: impl Iterator<Item = (&'a Note, DateTime<Utc>)>,
    time_label: &str,
    table: &mut TableState,
) {
    let title_width = area.width.saturating_sub(TIME_WIDTH + 2) as usize;
    let rows = notes.map(|(note, time)| {
        Row::new(vec![
            Cell::from(truncate(&display_title(note), title_width)),
            Cell::from(format_time(time).fg(DIM)),
        ])
    });
    let widget = Table::new(rows, [Constraint::Fill(1), Constraint::Length(TIME_WIDTH)])
        .header(Row::new(["Title", time_label]).bold().bottom_margin(1))
        .column_spacing(2)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    frame.render_stateful_widget(widget, area, table);
}

pub struct NotesScreen {
    notes: Vec<Note>,
    /// Indexes into `notes` of those the search shows.
    shown: Vec<usize>,
    table: TableState,
    search: Search,
}

impl NotesScreen {
    pub fn new(ctx: &mut Ctx) -> Self {
        let mut this = Self {
            notes: Vec::new(),
            shown: Vec::new(),
            table: TableState::default().with_selected(Some(0)),
            search: Search::default(),
        };
        this.refresh(ctx);
        this
    }

    /// Case-insensitive substring match on the title or detail. `query` is already lowercased.
    fn matches(note: &Note, query: &str) -> bool {
        note.title
            .as_deref()
            .is_some_and(|title| title.to_lowercase().contains(query))
            || note.detail.to_lowercase().contains(query)
    }

    /// Updates which notes the search shows, keeping `selected` selected if it's shown.
    fn apply_filter(&mut self, selected: Option<i64>) {
        let query = self.search.query();
        self.shown = (0..self.notes.len())
            .filter(|&i| query.is_empty() || Self::matches(&self.notes[i], &query))
            .collect();
        if let Some(index) =
            selected.and_then(|id| self.shown.iter().position(|&i| self.notes[i].id == id))
        {
            self.table.select(Some(index));
        }
        clamp_selection(&mut self.table, self.shown.len());
    }

    fn selected(&self) -> Option<&Note> {
        self.table
            .selected()
            .and_then(|s| self.shown.get(s))
            .map(|&i| &self.notes[i])
    }

    fn menu(&mut self, item: MenuItem, ctx: &mut Ctx) -> Action {
        match item {
            MenuItem::Create => Action::Push(Box::new(NoteEditor::new(None))),
            MenuItem::Find => {
                self.search.start();
                Action::None
            }
            MenuItem::Deleted | MenuItem::Archived => {
                Action::Push(Box::new(DeletedNotes::new(ctx)))
            }
        }
    }
}

impl View for NotesScreen {
    fn title(&self) -> String {
        "Notes".into()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.search.active {
            return vec![("⏎", "done"), ("Esc", "clear search")];
        }
        vec![
            ("⏎", "open"),
            ("c", "create"),
            ("e", "edit"),
            ("Del", "delete"),
            ("f", "find"),
            ("/", "actions"),
        ]
    }

    fn typing(&self) -> bool {
        self.search.active
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let searching = self.search.active || !self.search.query().is_empty();
        let [search, content] = Layout::vertical([
            Constraint::Length(if searching { 3 } else { 0 }),
            Constraint::Fill(1),
        ])
        .areas(area);
        if searching {
            let count = format!("{}/{}", self.shown.len(), self.notes.len());
            self.search
                .render(frame, inset(search, 1), "Search notes", Some(count));
        }
        let content = inset(
            Rect {
                y: content.y + 1,
                height: content.height.saturating_sub(1),
                ..content
            },
            2,
        );
        if self.notes.is_empty() {
            render_status_page(
                frame,
                content,
                "No Notes",
                "Write a note to keep it here. Press c to create one.",
            );
            return;
        }
        if self.shown.is_empty() {
            render_status_page(frame, content, "No Results", "No notes match your search.");
            return;
        }
        let notes = self.shown.iter().map(|&i| {
            let note = &self.notes[i];
            (note, note.updated_at)
        });
        render_table(frame, content, notes, "Updated", &mut self.table);
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        if self.search.active {
            let selected = self.selected().map(|n| n.id);
            self.search.key(&key);
            self.apply_filter(selected);
            return Action::None;
        }
        if move_selection(&mut self.table, &key, self.shown.len()) || !is_plain(&key) {
            return Action::None;
        }
        match key.code {
            KeyCode::Enter => match self.selected() {
                Some(note) => Action::Push(Box::new(NoteView::new(note.clone(), None))),
                None => Action::None,
            },
            KeyCode::Char('e') => match self.selected() {
                Some(note) => Action::Push(Box::new(NoteEditor::new(Some(note.clone())))),
                None => Action::None,
            },
            KeyCode::Char('c') => self.menu(MenuItem::Create, ctx),
            KeyCode::Char('f') => self.menu(MenuItem::Find, ctx),
            KeyCode::Delete => match self.selected() {
                Some(note) => Action::Open(confirm_delete(note)),
                None => Action::None,
            },
            KeyCode::Char('/') => Action::Open(Menu::new(&[
                (MenuItem::Create, "Create note"),
                (MenuItem::Find, "Find notes"),
                (MenuItem::Deleted, "Deleted notes"),
            ])),
            KeyCode::Esc => {
                let selected = self.selected().map(|n| n.id);
                if self.search.clear() {
                    self.apply_filter(selected);
                }
                Action::None
            }
            _ => Action::None,
        }
    }

    fn paste(&mut self, text: &str) {
        if self.search.active {
            let selected = self.selected().map(|n| n.id);
            self.search.paste(text);
            self.apply_filter(selected);
        }
    }

    fn reply(&mut self, reply: Reply, ctx: &mut Ctx) -> Action {
        match reply {
            Reply::Confirmed(command) => {
                command.run(ctx);
                Action::None
            }
            Reply::Menu(item) => self.menu(item, ctx),
        }
    }

    fn refresh(&mut self, ctx: &mut Ctx) {
        let selected = self.selected().map(|n| n.id);
        match ctx.store.list_notes() {
            Ok(notes) => {
                self.notes = notes;
                // The old indexes don't fit the new list.
                self.shown.clear();
            }
            Err(e) => ctx.toast(format!("Could not load notes: {e}")),
        }
        self.apply_filter(selected);
    }
}

/// Deleted notes, most recently deleted first, which can be restored or erased.
pub struct DeletedNotes {
    notes: Vec<(Note, DateTime<Utc>)>,
    table: TableState,
}

impl DeletedNotes {
    pub fn new(ctx: &mut Ctx) -> Self {
        let mut this = Self {
            notes: Vec::new(),
            table: TableState::default().with_selected(Some(0)),
        };
        this.refresh(ctx);
        this
    }

    fn selected(&self) -> Option<&(Note, DateTime<Utc>)> {
        self.table.selected().and_then(|i| self.notes.get(i))
    }
}

impl View for DeletedNotes {
    fn title(&self) -> String {
        "Deleted Notes".into()
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("⏎", "open"),
            ("r", "restore"),
            ("Del", "delete permanently"),
            ("Esc", "back"),
        ]
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let area = inset(
            Rect {
                y: area.y + 1,
                height: area.height.saturating_sub(1),
                ..area
            },
            2,
        );
        if self.notes.is_empty() {
            render_status_page(
                frame,
                area,
                "No Deleted Notes",
                "Deleted notes show up here.",
            );
            return;
        }
        let notes = self.notes.iter().map(|(note, at)| (note, *at));
        render_table(frame, area, notes, "Deleted", &mut self.table);
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        if move_selection(&mut self.table, &key, self.notes.len()) || !is_plain(&key) {
            return Action::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => Action::Pop,
            KeyCode::Enter => match self.selected() {
                Some((note, deleted_at)) => {
                    Action::Push(Box::new(NoteView::new(note.clone(), Some(*deleted_at))))
                }
                None => Action::None,
            },
            KeyCode::Char('r') => {
                if let Some((note, _)) = self.selected() {
                    restore(note.id, ctx);
                }
                Action::None
            }
            KeyCode::Delete => match self.selected() {
                Some((note, _)) => Action::Open(confirm_purge(note)),
                None => Action::None,
            },
            _ => Action::None,
        }
    }

    fn refresh(&mut self, ctx: &mut Ctx) {
        match ctx.store.list_deleted_notes() {
            Ok(notes) => self.notes = notes,
            Err(e) => ctx.toast(format!("Could not load notes: {e}")),
        }
        clamp_selection(&mut self.table, self.notes.len());
    }
}

/// A note, read-only, from which it can be edited or deleted, or for a deleted note,
/// restored.
pub struct NoteView {
    note: Note,
    /// Set for a deleted note, in place of editing and deleting it.
    deleted_at: Option<DateTime<Utc>>,
    /// First row of the detail shown.
    scroll: usize,
    search: LineInput,
    /// Whether keys go to the search box.
    searching: bool,
    /// Whether the search box is shown.
    search_open: bool,
    /// The selected match, an index into the detail's matches.
    current: Option<usize>,
    /// Width and height of the detail at the last render, for scrolling to matches.
    body: (usize, usize),
}

impl NoteView {
    pub fn new(note: Note, deleted_at: Option<DateTime<Utc>>) -> Self {
        Self {
            note,
            deleted_at,
            scroll: 0,
            search: LineInput::default(),
            searching: false,
            search_open: false,
            current: None,
            body: (80, 20),
        }
    }

    fn matches(&self) -> Vec<Range<usize>> {
        if self.search_open {
            find_matches(&self.note.detail, self.search.text())
        } else {
            Vec::new()
        }
    }

    /// Selects the next match after the current one, or the previous, wrapping around, and
    /// scrolls to it.
    fn select_match(&mut self, forward: bool) {
        let matches = self.matches();
        if matches.is_empty() {
            self.current = None;
            return;
        }
        let last = matches.len() - 1;
        self.current = Some(match (self.current, forward) {
            (None, true) => 0,
            (None, false) => last,
            (Some(i), true) => (i + 1) % matches.len(),
            (Some(i), false) => i.checked_sub(1).unwrap_or(last),
        });
        self.scroll_to(matches[self.current.unwrap()].start);
    }

    /// Scrolls so that the row with byte `offset` of the detail is in view.
    fn scroll_to(&mut self, offset: usize) {
        let (width, height) = self.body;
        let rows = wrap(&self.note.detail, width);
        let Some(row) = rows.iter().position(|r| offset <= r.end) else {
            return;
        };
        if row < self.scroll || row >= self.scroll + height {
            self.scroll = row.saturating_sub(height / 3);
        }
    }

    fn close_search(&mut self) {
        self.search.clear();
        self.searching = false;
        self.search_open = false;
        self.current = None;
    }

    fn copy(&self, ctx: &mut Ctx) {
        match copy_to_clipboard(&self.note.detail) {
            Ok(()) => ctx.toast("Note copied to clipboard"),
            Err(e) => ctx.toast(format!("Could not copy note: {e}")),
        }
    }
}

impl View for NoteView {
    fn title(&self) -> String {
        if self.deleted_at.is_some() {
            "Deleted Note".into()
        } else {
            "Note".into()
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.searching {
            return vec![("⏎", "next match"), ("Esc", "close search")];
        }
        let mut hints = if self.deleted_at.is_some() {
            vec![("r", "restore"), ("Del", "delete permanently")]
        } else {
            vec![("e", "edit"), ("Del", "delete")]
        };
        hints.extend([("y", "copy"), ("f", "find")]);
        if self.search_open {
            hints.push(("n/N", "next/previous match"));
        }
        hints.push(("Esc", "back"));
        hints
    }

    fn typing(&self) -> bool {
        self.searching
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let page = inset(clamp(area, PAGE_WIDTH), 2);
        let page = Rect {
            y: page.y + 1,
            height: page.height.saturating_sub(1),
            ..page
        };
        let width = page.width as usize;
        let title = display_title(&self.note);
        let mut lines: Vec<Line> = wrap(&title, width)
            .into_iter()
            .map(|r| Line::from(title[r].to_owned().bold()))
            .collect();
        let meta = match self.deleted_at {
            Some(at) => format!("Deleted {}", format_time(at)),
            None => format!("Updated {}", format_time(self.note.updated_at)),
        };
        lines.push(Line::from(meta.fg(DIM)));
        lines.push(Line::from("─".repeat(width).fg(DIM)));
        let header = lines.len() as u16 + 1;
        frame.render_widget(Paragraph::new(lines), page);

        let body = Rect {
            y: page.y + header,
            height: page.height.saturating_sub(header),
            ..page
        };
        self.body = (width.max(1), (body.height as usize).max(1));
        let detail = &self.note.detail;
        if detail.trim().is_empty() {
            frame.render_widget(Line::from("No details.".fg(DIM)), body);
        } else {
            let rows = wrap(detail, width);
            self.scroll = self
                .scroll
                .min(rows.len().saturating_sub(body.height as usize));
            let matches = self.matches();
            let lines: Vec<Line> = rows
                .into_iter()
                .skip(self.scroll)
                .take(body.height as usize)
                .map(|r| highlighted(detail, r, &matches, self.current, Style::new()))
                .collect();
            frame.render_widget(Paragraph::new(lines), body);
        }

        if self.search_open {
            let matches = self.matches().len();
            let count = match (self.current, matches) {
                _ if self.search.text().is_empty() => String::new(),
                (_, 0) => "No matches".to_owned(),
                (Some(i), n) => format!("{} of {n}", i + 1),
                (None, 1) => "1 match".to_owned(),
                (None, n) => format!("{n} matches"),
            };
            let width = SEARCH_WIDTH.min(area.width);
            let box_area = Rect {
                x: area.right().saturating_sub(width + 1),
                y: area.y,
                width,
                height: 3,
            };
            frame.render_widget(Clear, box_area);
            let block = card(self.searching)
                .title(" Find in note ")
                .title(Line::from(format!(" {count} ").fg(DIM)).right_aligned());
            let inner = inset(block.inner(box_area), 1);
            frame.render_widget(block, box_area);
            self.search.render(frame, inner, self.searching, "Search");
        }
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        if self.searching {
            match key.code {
                KeyCode::Esc => self.close_search(),
                KeyCode::Enter => self.select_match(true),
                KeyCode::Down | KeyCode::Up | KeyCode::Tab => self.searching = false,
                _ => {
                    if self.search.key(&key) {
                        // Restart from the first match, so typing more finds the earliest.
                        self.current = None;
                        self.select_match(true);
                    }
                }
            }
            return Action::None;
        }
        if !is_plain(&key) {
            return Action::None;
        }
        let page = self.body.1.saturating_sub(2).max(1);
        match key.code {
            KeyCode::Esc | KeyCode::Backspace if self.search_open => {
                self.close_search();
                Action::None
            }
            KeyCode::Esc | KeyCode::Backspace => Action::Pop,
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
                Action::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll += 1;
                Action::None
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(page);
                Action::None
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.scroll += page;
                Action::None
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.scroll = 0;
                Action::None
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.scroll = usize::MAX;
                Action::None
            }
            KeyCode::Char('f') => {
                self.search_open = true;
                self.searching = true;
                Action::None
            }
            KeyCode::Char('n') => {
                self.select_match(true);
                Action::None
            }
            KeyCode::Char('N') => {
                self.select_match(false);
                Action::None
            }
            KeyCode::Char('y') => {
                self.copy(ctx);
                Action::None
            }
            KeyCode::Char('e') if self.deleted_at.is_none() => {
                Action::Push(Box::new(NoteEditor::new(Some(self.note.clone()))))
            }
            KeyCode::Char('r') if self.deleted_at.is_some() => {
                if restore(self.note.id, ctx) {
                    Action::Pop
                } else {
                    Action::None
                }
            }
            KeyCode::Delete if self.deleted_at.is_some() => Action::Open(confirm_purge(&self.note)),
            KeyCode::Delete => Action::Open(confirm_delete(&self.note)),
            _ => Action::None,
        }
    }

    fn paste(&mut self, text: &str) {
        if self.searching {
            self.search.insert(text);
            self.current = None;
            self.select_match(true);
        }
    }

    fn reply(&mut self, reply: Reply, ctx: &mut Ctx) -> Action {
        match reply {
            Reply::Confirmed(command) if command.run(ctx) => Action::Pop,
            _ => Action::None,
        }
    }

    /// Reads the note again, such as after it was edited.
    fn refresh(&mut self, ctx: &mut Ctx) {
        if self.deleted_at.is_some() {
            return;
        }
        if let Ok(note) = ctx.store.get_note(self.note.id) {
            self.note = note;
        }
    }
}

/// How a note is named: its title, or the start of its detail.
pub fn display_title(note: &Note) -> String {
    match &note.title {
        Some(title) => title.clone(),
        None => match preview(&note.detail) {
            excerpt if excerpt.is_empty() => "Untitled note".to_owned(),
            excerpt => excerpt,
        },
    }
}

/// The first `PREVIEW_CHARS` characters of `detail`, with runs of whitespace (including line
/// breaks) shown as single spaces.
fn preview(detail: &str) -> String {
    let text = detail.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(PREVIEW_CHARS) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::{NotesScreen, PREVIEW_CHARS, preview};
    use crate::model::Note;

    #[test]
    fn preview_takes_the_first_characters_on_one_line() {
        assert_eq!(
            preview("  # Title\n\n- one\n- two  "),
            "# Title - one - two"
        );
        assert_eq!(preview(""), "");
        let long = "é".repeat(PREVIEW_CHARS + 5);
        let shown = preview(&long);
        assert_eq!(
            shown.chars().count(),
            PREVIEW_CHARS + 1,
            "counts characters"
        );
        assert!(shown.ends_with('…'));
        assert_eq!(
            preview(&"a".repeat(PREVIEW_CHARS)),
            "a".repeat(PREVIEW_CHARS)
        );
    }

    #[test]
    fn search_matches_title_or_detail() {
        let note = Note {
            id: 1,
            title: Some("Meeting Notes".into()),
            detail: "Discuss the Q3 roadmap".into(),
            updated_at: chrono::Utc::now(),
        };
        assert!(NotesScreen::matches(&note, "meeting"));
        assert!(NotesScreen::matches(&note, "q3 road"));
        assert!(!NotesScreen::matches(&note, "budget"));
        let untitled = Note {
            title: None,
            ..note
        };
        assert!(!NotesScreen::matches(&untitled, "meeting"));
    }
}
