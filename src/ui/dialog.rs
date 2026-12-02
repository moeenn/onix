//! Small dialogs: confirmations, the actions menu, and the project name dialog.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};

use super::widgets::{ACCENT, DESTRUCTIVE, DIM, LineInput, centered, inset, is_plain, wrap};
use super::{Command, Ctx, Dialog, DialogAction, Reply};
use crate::model::Project;

/// Clears a box of `width` by `height` in the middle of `area` and frames it with `title`,
/// returning the space inside.
pub fn modal(frame: &mut Frame, area: Rect, width: u16, height: u16, title: &str) -> Rect {
    let area = centered(area, width, height);
    frame.render_widget(Clear, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Line::from(format!(" {title} ").bold()).centered());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inset(inner, 1)
}

/// A row of buttons, the focused one highlighted. The last is styled `destructive` if set.
fn buttons(labels: &[&str], focused: usize, destructive: bool) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        let mut style = Style::new();
        if destructive && i + 1 == labels.len() {
            style = style.fg(DESTRUCTIVE);
        }
        if i == focused {
            style = style.add_modifier(Modifier::REVERSED | Modifier::BOLD);
        }
        spans.push(Span::styled(format!(" {label} "), style));
    }
    Line::from(spans).right_aligned()
}

/// Asks before a change, defaulting to not making it.
pub struct Confirm {
    title: String,
    message: String,
    cancel: &'static str,
    confirm: &'static str,
    command: Command,
    /// Whether the confirm button, rather than cancel, has the focus.
    on_confirm: bool,
}

impl Confirm {
    pub fn new(title: &str, message: String, confirm: &'static str, command: Command) -> Box<Self> {
        Box::new(Self {
            title: title.to_owned(),
            message,
            cancel: "Cancel",
            confirm,
            command,
            on_confirm: false,
        })
    }

    pub fn discard() -> Box<Self> {
        Box::new(Self {
            cancel: "Keep Editing",
            ..*Self::new(
                "Discard changes?",
                "Your edits to this ticket have not been saved.".into(),
                "Discard",
                Command::Discard,
            )
        })
    }
}

impl Dialog for Confirm {
    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let width = 56;
        let rows = wrap(&self.message, width as usize - 4).len() as u16;
        let inner = modal(frame, area, width, rows + 6, &self.title);
        frame.render_widget(
            Paragraph::new(self.message.as_str()).wrap(Wrap { trim: false }),
            Rect {
                y: inner.y + 1,
                height: rows,
                ..inner
            },
        );
        frame.render_widget(
            buttons(
                &[self.cancel, self.confirm],
                usize::from(self.on_confirm),
                true,
            ),
            Rect {
                y: inner.y + inner.height.saturating_sub(1),
                height: 1,
                ..inner
            },
        );
    }

    fn key(&mut self, key: KeyEvent, _ctx: &mut Ctx) -> DialogAction {
        if !is_plain(&key) {
            return DialogAction::Keep;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('n') => DialogAction::Close,
            KeyCode::Char('y') => DialogAction::Reply(Reply::Confirmed(self.command)),
            KeyCode::Enter if self.on_confirm => {
                DialogAction::Reply(Reply::Confirmed(self.command))
            }
            KeyCode::Enter => DialogAction::Close,
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Char('h' | 'l') => {
                self.on_confirm = !self.on_confirm;
                DialogAction::Keep
            }
            _ => DialogAction::Keep,
        }
    }
}

/// An option of the actions menu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Create,
    Find,
    Archived,
    Deleted,
}

impl MenuItem {
    fn key(self) -> char {
        match self {
            MenuItem::Create => 'c',
            MenuItem::Find => 'f',
            MenuItem::Archived => 'a',
            MenuItem::Deleted => 'd',
        }
    }
}

/// The actions of a screen, opened with `/`.
pub struct Menu {
    items: Vec<(MenuItem, String)>,
    selected: usize,
}

impl Menu {
    /// `items` with their labels, such as "Create project".
    pub fn new(items: &[(MenuItem, &str)]) -> Box<Self> {
        Box::new(Self {
            items: items.iter().map(|(i, l)| (*i, (*l).to_owned())).collect(),
            selected: 0,
        })
    }
}

impl Dialog for Menu {
    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let inner = modal(frame, area, 72, self.items.len() as u16 + 4, "Actions");
        for (i, (item, label)) in self.items.iter().enumerate() {
            let selected = i == self.selected;
            let mut style = Style::new();
            if *item == MenuItem::Deleted {
                style = style.fg(DESTRUCTIVE);
            }
            // The selected row is highlighted across the whole box, padding included.
            let row = Rect {
                x: inner.x - 1,
                y: inner.y + 1 + i as u16,
                width: inner.width + 2,
                height: 1,
            };
            if row.bottom() > inner.bottom() {
                break;
            }
            let line = Line::from(vec![
                Span::raw(" "),
                Span::styled(format!(" {} ", item.key()), Style::new().fg(ACCENT)),
                Span::styled(format!(" {label}"), style),
            ]);
            let mut paragraph = Paragraph::new(line);
            if selected {
                paragraph = paragraph.style(Style::new().add_modifier(Modifier::REVERSED));
            }
            frame.render_widget(paragraph, row);
        }
    }

    fn key(&mut self, key: KeyEvent, _ctx: &mut Ctx) -> DialogAction {
        if !is_plain(&key) {
            return DialogAction::Keep;
        }
        let last = self.items.len() - 1;
        match key.code {
            KeyCode::Esc | KeyCode::Char('/' | 'q') => DialogAction::Close,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.checked_sub(1).unwrap_or(last);
                DialogAction::Keep
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = if self.selected == last {
                    0
                } else {
                    self.selected + 1
                };
                DialogAction::Keep
            }
            KeyCode::Enter => DialogAction::Reply(Reply::Menu(self.items[self.selected].0)),
            KeyCode::Char(c) => match self.items.iter().find(|(item, _)| item.key() == c) {
                Some((item, _)) => DialogAction::Reply(Reply::Menu(*item)),
                None => DialogAction::Keep,
            },
            _ => DialogAction::Keep,
        }
    }
}

/// Asks for the name of a new project, or a new name for `project`.
pub struct ProjectDialog {
    project: Option<Project>,
    name: LineInput,
    error: Option<String>,
}

impl ProjectDialog {
    pub fn new(project: Option<Project>) -> Box<Self> {
        let name = LineInput::new(project.as_ref().map_or("", |p| p.name.as_str()));
        Box::new(Self {
            project,
            name,
            error: None,
        })
    }

    fn can_save(&self) -> bool {
        let name = self.name.text().trim();
        !name.is_empty() && self.project.as_ref().is_none_or(|p| p.name != name)
    }

    fn save(&mut self, ctx: &mut Ctx) -> DialogAction {
        if !self.can_save() {
            return DialogAction::Keep;
        }
        let name = self.name.text().trim().to_owned();
        let result = match &self.project {
            Some(project) => ctx.store.update_project(project.id, &name),
            None => ctx.store.create_project(&name),
        };
        // Also on failure, in case the project was deleted meanwhile.
        ctx.changed = true;
        match result {
            Ok(_) => DialogAction::Close,
            Err(e) => {
                self.error = Some(format!("Could not save: {e}"));
                DialogAction::Keep
            }
        }
    }
}

impl Dialog for ProjectDialog {
    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let title = if self.project.is_some() {
            "Edit Project"
        } else {
            "New Project"
        };
        let inner = modal(frame, area, 56, 10, title);
        let field = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(ACCENT))
            .title(" Name ");
        let field_area = Rect {
            y: inner.y + 1,
            height: 3,
            ..inner
        };
        frame.render_widget(&field, field_area);
        self.name.render(
            frame,
            inset(field.inner(field_area), 1),
            true,
            "Project name",
        );
        if let Some(error) = &self.error {
            frame.render_widget(
                Span::styled(error.as_str(), Style::new().fg(DESTRUCTIVE)),
                Rect {
                    y: inner.y + 4,
                    height: 1,
                    ..inner
                },
            );
        }
        let save = if self.project.is_some() {
            "Save ⏎"
        } else {
            "Create ⏎"
        };
        let mut line = buttons(&["Cancel Esc", save], 1, false);
        if !self.can_save() {
            line = line.style(Style::new().fg(DIM));
        }
        frame.render_widget(
            line,
            Rect {
                y: inner.y + inner.height - 1,
                height: 1,
                ..inner
            },
        );
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> DialogAction {
        match key.code {
            KeyCode::Esc => DialogAction::Close,
            KeyCode::Enter => self.save(ctx),
            _ => {
                if self.name.key(&key) {
                    self.error = None;
                }
                DialogAction::Keep
            }
        }
    }

    fn paste(&mut self, text: &str) {
        self.name.insert(text);
    }
}
