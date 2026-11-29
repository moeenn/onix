//! Page for writing a new note or editing one. Unsaved changes are saved every few seconds,
//! and when leaving the page. A note needs a title to be saved.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Padding};
use ratatui_textarea::{TextArea, WrapMode};

use super::widgets::{ACCENT, DESTRUCTIVE, DIM, LineInput, clamp, inset, is_ctrl};
use super::{Action, Ctx, View};
use crate::model::Note;

/// How often unsaved changes are saved.
const AUTOSAVE: Duration = Duration::from_secs(10);

/// Saved for a note left without a title, so its changes aren't lost.
const FALLBACK_TITLE: &str = "Untitled note";

/// The editor is at most this wide.
const PAGE_WIDTH: u16 = 100;

pub struct NoteEditor {
    /// `None` until a new note has been saved.
    note: Option<Note>,
    title: LineInput,
    detail: TextArea<'static>,
    /// Whether the detail, rather than the title, has the focus.
    on_detail: bool,
    last_save: Instant,
}

impl NoteEditor {
    pub fn new(note: Option<Note>) -> Self {
        let (title, detail) = note
            .as_ref()
            .map(|n| (n.title.clone().unwrap_or_default(), n.detail.clone()))
            .unwrap_or_default();
        let mut detail = TextArea::new(detail.split('\n').map(str::to_owned).collect());
        detail.set_tab_length(2);
        detail.set_wrap_mode(WrapMode::WordOrGlyph);
        detail.set_cursor_line_style(Style::new());
        detail.set_placeholder_text("Plain text");
        Self {
            on_detail: note.is_some(),
            note,
            title: LineInput::new(&title),
            detail,
            last_save: Instant::now(),
        }
    }

    /// The title (`None` when blank) and detail as saved.
    fn saved_content(&self) -> (Option<String>, String) {
        self.note
            .as_ref()
            .map(|n| (n.title.clone(), n.detail.clone()))
            .unwrap_or_default()
    }

    /// The title (`None` when blank) and detail as currently typed.
    fn edited_content(&self) -> (Option<String>, String) {
        let title = Some(self.title.text().trim())
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
        (title, self.detail.lines().join("\n"))
    }

    fn is_dirty(&self) -> bool {
        self.edited_content() != self.saved_content()
    }

    fn has_title(&self) -> bool {
        !self.title.text().trim().is_empty()
    }

    /// A new note nothing has been typed into, which isn't saved.
    fn is_blank_new_note(&self) -> bool {
        let (title, detail) = self.edited_content();
        self.note.is_none() && title.is_none() && detail.trim().is_empty()
    }

    /// Whether the note has a title, or has nothing unsaved that would need one. If not, says
    /// so and focuses the title.
    fn has_title_or_ask(&mut self, ctx: &mut Ctx) -> bool {
        if self.has_title() || !self.is_dirty() || self.is_blank_new_note() {
            return true;
        }
        ctx.toast("A note needs a title");
        self.on_detail = false;
        false
    }

    /// Saves unsaved changes, if any. Unless `leaving`, only with a title; when leaving, the
    /// note keeps the title it was saved with, or else gets a placeholder, so nothing is lost.
    /// A new note is only created once something is typed.
    fn save(&mut self, leaving: bool, ctx: &mut Ctx) {
        self.last_save = Instant::now();
        if !self.is_dirty() || self.is_blank_new_note() {
            return;
        }
        let (title, detail) = self.edited_content();
        let title = match title {
            Some(title) => title,
            None if leaving => self
                .saved_content()
                .0
                .unwrap_or_else(|| FALLBACK_TITLE.to_owned()),
            None => return,
        };
        let result = match &self.note {
            Some(note) => ctx.store.update_note(note.id, Some(&title), &detail),
            None => ctx.store.create_note(Some(&title), &detail),
        };
        if let Some(note) = ctx.report(result, "", "Could not save note") {
            self.note = Some(note);
        }
    }

    fn status(&self) -> (&'static str, Style) {
        let dirty = self.is_dirty();
        if dirty && !self.has_title() && !self.is_blank_new_note() {
            ("Needs a title", Style::new().fg(DESTRUCTIVE))
        } else if dirty && !self.is_blank_new_note() {
            ("Unsaved changes", Style::new().fg(DIM))
        } else if self.note.is_some() {
            ("Saved", Style::new().fg(DIM))
        } else {
            ("", Style::new())
        }
    }
}

impl View for NoteEditor {
    fn title(&self) -> String {
        if self.note.is_some() {
            "Edit Note".into()
        } else {
            "New Note".into()
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Ctrl+S", "save"),
            (if self.on_detail { "⇧Tab" } else { "Tab" }, "other field"),
            ("Esc", "save and go back"),
        ]
    }

    fn typing(&self) -> bool {
        true
    }

    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let page = inset(clamp(area, PAGE_WIDTH), 2);
        let [status, title, _, detail] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(page);
        let (text, style) = self.status();
        frame.render_widget(Line::styled(text, style).right_aligned(), status);

        let field = |focused: bool, name: &'static str, error: bool| {
            let color = match (focused, error) {
                (_, true) => DESTRUCTIVE,
                (true, _) => ACCENT,
                _ => DIM,
            };
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(color))
                .title(Line::from(format!(" {name} ")).bold())
        };
        let missing_title = !self.has_title() && !self.is_blank_new_note() && self.is_dirty();
        let title_block = field(!self.on_detail, "Title", missing_title);
        self.title.render(
            frame,
            inset(title_block.inner(title), 1),
            !self.on_detail,
            "Title",
        );
        frame.render_widget(title_block, title);

        self.detail
            .set_block(field(self.on_detail, "Details", false).padding(Padding::horizontal(1)));
        self.detail.set_cursor_style(if self.on_detail {
            Style::new().reversed()
        } else {
            Style::new()
        });
        frame.render_widget(&self.detail, detail);
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        if is_ctrl(&key, 's') {
            if self.has_title_or_ask(ctx) {
                self.save(false, ctx);
            }
            return Action::None;
        }
        match key.code {
            // Leaving saves the note.
            KeyCode::Esc => {
                return if self.has_title_or_ask(ctx) {
                    Action::Pop
                } else {
                    Action::None
                };
            }
            KeyCode::BackTab => {
                self.on_detail = false;
                return Action::None;
            }
            _ => {}
        }
        if self.on_detail {
            self.detail.input(key);
            return Action::None;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Tab | KeyCode::Down => self.on_detail = true,
            _ => {
                self.title.key(&key);
            }
        }
        Action::None
    }

    fn paste(&mut self, text: &str) {
        if self.on_detail {
            self.detail.insert_str(text);
        } else {
            self.title.insert(text);
        }
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        if self.last_save.elapsed() >= AUTOSAVE {
            self.save(false, ctx);
        }
    }

    fn leave(&mut self, ctx: &mut Ctx) {
        self.save(true, ctx);
    }
}
