//! Dialog for viewing, editing and creating tickets, and for previewing archived and deleted
//! ones.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};
use ratatui_textarea::{TextArea, WrapMode};

use super::dialog::{Confirm, modal};
use super::widgets::{
    ACCENT, DESTRUCTIVE, DIM, LineInput, format_time, inset, is_ctrl, is_plain, status_pill, wrap,
};
use super::{Action, Command, Ctx, Dialog, DialogAction, Reply};
use crate::model::{Status, Ticket};

/// Where a ticket is shown from, which decides what can be done with it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TicketMode {
    Board,
    Archived,
    Deleted,
}

pub fn confirm_delete(ticket: &Ticket) -> Box<Confirm> {
    Confirm::new(
        "Delete ticket?",
        format!("“{}” will be removed from the board.", ticket.title),
        "Delete",
        Command::DeleteTicket(ticket.id),
    )
}

fn confirm_purge(ticket: &Ticket) -> Box<Confirm> {
    Confirm::new(
        "Delete permanently?",
        format!("“{}” will be erased. This can't be undone.", ticket.title),
        "Delete Permanently",
        Command::PurgeTicket(ticket.id),
    )
}

/// Puts an archived ticket back on the board, or undeletes a deleted one. Returns whether it
/// worked.
pub fn restore(id: i64, mode: TicketMode, ctx: &mut Ctx) -> bool {
    match mode {
        TicketMode::Archived => {
            let result = ctx.store.unarchive_ticket(id);
            ctx.report(
                result,
                "Ticket restored to the board",
                "Could not restore ticket",
            )
        }
        _ => {
            let result = ctx.store.restore_ticket(id);
            ctx.report(result, "Ticket restored", "Could not restore ticket")
        }
    }
    .is_some()
}

/// Deletes an archived ticket, which can still be restored from the deleted tickets, or asks
/// before erasing a deleted one.
pub fn remove(ticket: &Ticket, mode: TicketMode, ctx: &mut Ctx) -> Action {
    match mode {
        TicketMode::Archived => {
            Command::DeleteTicket(ticket.id).run(ctx);
            Action::None
        }
        TicketMode::Deleted => Action::Open(confirm_purge(ticket)),
        TicketMode::Board => Action::Open(confirm_delete(ticket)),
    }
}

pub struct TicketDialog {
    mode: TicketMode,
    project_id: i64,
    /// Column a new ticket is created in.
    status: Status,
    /// `None` until a new ticket has been saved.
    ticket: Option<Ticket>,
    editing: bool,
    title: LineInput,
    details: TextArea<'static>,
    /// Whether the details, rather than the title, have the focus.
    on_details: bool,
    /// First row of the details shown in the preview.
    scroll: usize,
    error: Option<String>,
}

impl TicketDialog {
    /// The editor for a new ticket at the top of the `status` column.
    pub fn create(project_id: i64, status: Status) -> Box<Self> {
        let mut this = Self::build(TicketMode::Board, project_id, status, None);
        this.edit();
        this
    }

    /// The preview of `ticket`, or its editor if `editing`.
    pub fn existing(ticket: Ticket, mode: TicketMode, editing: bool) -> Box<Self> {
        let mut this = Self::build(mode, 0, ticket.status, Some(ticket));
        if editing {
            this.edit();
        }
        this
    }

    fn build(
        mode: TicketMode,
        project_id: i64,
        status: Status,
        ticket: Option<Ticket>,
    ) -> Box<Self> {
        Box::new(Self {
            mode,
            project_id,
            status,
            ticket,
            editing: false,
            title: LineInput::default(),
            details: TextArea::default(),
            on_details: false,
            scroll: 0,
            error: None,
        })
    }

    fn original_content(&self) -> (String, String) {
        self.ticket
            .as_ref()
            .map(|t| (t.title.clone(), t.details.clone()))
            .unwrap_or_default()
    }

    fn edited_content(&self) -> (String, String) {
        (
            self.title.text().to_owned(),
            self.details.lines().join("\n"),
        )
    }

    fn is_dirty(&self) -> bool {
        self.editing && self.edited_content() != self.original_content()
    }

    fn can_save(&self) -> bool {
        !self.title.text().trim().is_empty() && self.is_dirty()
    }

    fn edit(&mut self) {
        let (title, details) = self.original_content();
        self.title = LineInput::new(&title);
        self.details = TextArea::new(details.split('\n').map(str::to_owned).collect());
        self.details.set_tab_length(2);
        self.details.set_wrap_mode(WrapMode::WordOrGlyph);
        self.details.set_cursor_line_style(Style::new());
        self.details.set_placeholder_text("Plain text");
        self.on_details = false;
        self.editing = true;
        self.error = None;
    }

    fn save(&mut self, ctx: &mut Ctx) {
        if !self.can_save() {
            return;
        }
        let (title, details) = self.edited_content();
        let title = title.trim();
        let result = match &self.ticket {
            Some(ticket) => ctx.store.update_ticket(ticket.id, title, &details),
            None => ctx
                .store
                .create_ticket(self.project_id, self.status, title, &details),
        };
        ctx.changed = true;
        match result {
            Ok(ticket) => {
                // A new ticket stays open in the editor, now editing the saved ticket.
                let created = self.ticket.is_none();
                self.ticket = Some(ticket);
                self.error = None;
                if !created {
                    self.editing = false;
                    self.scroll = 0;
                }
            }
            Err(e) => self.error = Some(format!("Could not save: {e}")),
        }
    }

    /// Leaves the editor without saving: back to the preview, or closed for a new ticket.
    fn leave_editor(&mut self) -> DialogAction {
        if self.ticket.is_none() {
            return DialogAction::Close;
        }
        self.editing = false;
        self.error = None;
        DialogAction::Keep
    }

    fn dialog_title(&self) -> String {
        match (&self.ticket, self.editing) {
            (Some(ticket), true) => format!("Edit #{}", ticket.id),
            (None, _) => format!("New {} Ticket", self.status.label()),
            (Some(ticket), false) => format!("#{} · {}", ticket.id, ticket.status.label()),
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.editing {
            return vec![("Ctrl+S", "save"), ("Tab", "next field"), ("Esc", "cancel")];
        }
        match self.mode {
            TicketMode::Board => vec![("e", "edit"), ("Del", "delete"), ("Esc", "close")],
            TicketMode::Archived => vec![
                ("r", "restore to board"),
                ("Del", "delete"),
                ("Esc", "close"),
            ],
            TicketMode::Deleted => vec![
                ("r", "restore"),
                ("Del", "delete permanently"),
                ("Esc", "close"),
            ],
        }
    }

    fn render_preview(&mut self, frame: &mut Frame, area: Rect) {
        let Some(ticket) = &self.ticket else {
            return;
        };
        let width = area.width as usize;
        let title_rows = wrap(&ticket.title, width);
        let lines: Vec<Line> = title_rows
            .iter()
            .map(|r| Line::from(ticket.title[r.clone()].to_owned().bold()))
            .collect();
        let mut dates = format!("Created {}", format_time(ticket.created_at));
        if let Some(completed_at) = ticket.completed_at {
            dates.push_str(&format!(" · Completed {}", format_time(completed_at)));
        }
        let header_rows = lines.len() as u16 + 3;
        frame.render_widget(Paragraph::new(lines), area);
        let meta = Rect {
            y: area.y + header_rows - 3,
            height: 1,
            ..area
        };
        frame.render_widget(status_pill(ticket.status), meta);
        frame.render_widget(Line::from(dates.fg(DIM)).right_aligned(), meta);
        frame.render_widget(
            Line::from("─".repeat(width).fg(DIM)),
            Rect {
                y: meta.y + 1,
                ..meta
            },
        );

        let body = Rect {
            y: area.y + header_rows,
            height: area.height.saturating_sub(header_rows),
            ..area
        };
        if ticket.details.trim().is_empty() {
            frame.render_widget(Line::from("No details.".fg(DIM)), body);
            return;
        }
        let rows = wrap(&ticket.details, width);
        self.scroll = self
            .scroll
            .min(rows.len().saturating_sub(body.height as usize));
        let lines: Vec<Line> = rows
            .iter()
            .skip(self.scroll)
            .take(body.height as usize)
            .map(|r| Line::from(&ticket.details[r.clone()]))
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }

    fn render_editor(&mut self, frame: &mut Frame, area: Rect) {
        let [title, details, error] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let field = |focused: bool, name: &'static str| {
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(if focused { ACCENT } else { DIM }))
                .title(format!(" {name} "))
        };
        let title_block = field(!self.on_details, "Title");
        self.title.render(
            frame,
            inset(title_block.inner(title), 1),
            !self.on_details,
            "Title",
        );
        frame.render_widget(title_block, title);

        self.details
            .set_block(field(self.on_details, "Details").padding(Padding::horizontal(1)));
        self.details.set_cursor_style(if self.on_details {
            Style::new().reversed()
        } else {
            Style::new()
        });
        frame.render_widget(&self.details, details);
        if let Some(e) = &self.error {
            frame.render_widget(
                Span::styled(e.as_str(), Style::new().fg(DESTRUCTIVE)),
                error,
            );
        }
    }

    fn preview_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> DialogAction {
        if !is_plain(&key) {
            return DialogAction::Keep;
        }
        let Some(ticket) = self.ticket.clone() else {
            return DialogAction::Close;
        };
        match (key.code, self.mode) {
            (KeyCode::Esc | KeyCode::Char('q'), _) => DialogAction::Close,
            (KeyCode::Up | KeyCode::Char('k'), _) => {
                self.scroll = self.scroll.saturating_sub(1);
                DialogAction::Keep
            }
            (KeyCode::Down | KeyCode::Char('j'), _) => {
                self.scroll += 1;
                DialogAction::Keep
            }
            (KeyCode::PageUp, _) => {
                self.scroll = self.scroll.saturating_sub(10);
                DialogAction::Keep
            }
            (KeyCode::PageDown, _) => {
                self.scroll += 10;
                DialogAction::Keep
            }
            (KeyCode::Char('e'), TicketMode::Board) => {
                self.edit();
                DialogAction::Keep
            }
            (KeyCode::Delete, TicketMode::Board) => DialogAction::Open(confirm_delete(&ticket)),
            (KeyCode::Delete, TicketMode::Deleted) => DialogAction::Open(confirm_purge(&ticket)),
            (KeyCode::Delete, TicketMode::Archived) => {
                if Command::DeleteTicket(ticket.id).run(ctx) {
                    DialogAction::Close
                } else {
                    DialogAction::Keep
                }
            }
            (KeyCode::Char('r'), TicketMode::Archived | TicketMode::Deleted) => {
                if restore(ticket.id, self.mode, ctx) {
                    DialogAction::Close
                } else {
                    DialogAction::Keep
                }
            }
            _ => DialogAction::Keep,
        }
    }

    fn editor_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> DialogAction {
        if is_ctrl(&key, 's') {
            self.save(ctx);
            return DialogAction::Keep;
        }
        match key.code {
            KeyCode::Esc if self.is_dirty() => return DialogAction::Open(Confirm::discard()),
            KeyCode::Esc => return self.leave_editor(),
            KeyCode::BackTab => {
                self.on_details = false;
                return DialogAction::Keep;
            }
            _ => {}
        }
        if self.on_details {
            self.details.input(key);
            return DialogAction::Keep;
        }
        match key.code {
            KeyCode::Enter => self.save(ctx),
            KeyCode::Tab | KeyCode::Down => self.on_details = true,
            _ => {
                self.title.key(&key);
            }
        }
        DialogAction::Keep
    }
}

impl Dialog for TicketDialog {
    fn render(&mut self, frame: &mut Frame, area: Rect) {
        let width = area.width.saturating_sub(4).min(96);
        let height = area.height.saturating_sub(2).min(34);
        let inner = modal(frame, area, width, height, &self.dialog_title());
        let [body, _, hints] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        if self.editing {
            self.render_editor(frame, body);
        } else {
            self.render_preview(frame, body);
        }
        let mut spans = Vec::new();
        for (key, what) in self.hints() {
            if !spans.is_empty() {
                spans.push(Span::styled(" · ", Style::new().fg(DIM)));
            }
            spans.push(Span::styled(key, Style::new().fg(ACCENT)));
            spans.push(Span::styled(format!(" {what}"), Style::new().fg(DIM)));
        }
        frame.render_widget(Line::from(spans).right_aligned(), hints);
    }

    fn key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> DialogAction {
        if self.editing {
            self.editor_key(key, ctx)
        } else {
            self.preview_key(key, ctx)
        }
    }

    fn paste(&mut self, text: &str) {
        if !self.editing {
            return;
        }
        if self.on_details {
            self.details.insert_str(text);
        } else {
            self.title.insert(text);
        }
    }

    fn reply(&mut self, reply: Reply, ctx: &mut Ctx) -> DialogAction {
        match reply {
            Reply::Confirmed(Command::Discard) => self.leave_editor(),
            Reply::Confirmed(command) => {
                if command.run(ctx) {
                    DialogAction::Close
                } else {
                    DialogAction::Keep
                }
            }
            Reply::Menu(_) => DialogAction::Keep,
        }
    }
}
