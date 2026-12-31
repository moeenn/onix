//! Modal for viewing, editing and creating tickets.

use std::ops::Range;

use iced::keyboard::key;
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, operation, row, rule, scrollable, space, text, text_editor,
    text_input, tooltip,
};
use iced::{Element, Fill, Padding, Task};

use super::markdown_input::{self, Assist};
use super::markdown_view::{self, OnTaskToggled};
use super::scroll;
use super::{AfterDiscard, AlertAction, App, Dialog, KeyInput, format_time, header_bar, style};
use crate::markdown::{self, Block};
use crate::model::{Status, Ticket};

const TITLE_INPUT: &str = "ticket-title";
pub const DIALOG_WIDTH: f32 = 760.0;
pub const DIALOG_HEIGHT: f32 = 640.0;

#[derive(Debug, Clone)]
pub enum Message {
    Edit,
    Cancel,
    Save,
    AskDelete,
    TitleChanged(String),
    Details(text_editor::Action),
    Assist(Assist),
    Paste,
    Pasted(Option<String>),
    TaskToggled(Range<usize>, bool),
}

impl From<Message> for super::Message {
    fn from(message: Message) -> Self {
        super::Message::Ticket(message)
    }
}

pub struct TicketDialog {
    /// Column a new ticket is created in.
    status: Status,
    /// `None` until a new ticket has been saved.
    ticket: Option<Ticket>,
    editing: bool,
    title: String,
    details: text_editor::Content,
    /// The ticket's details, parsed for the preview.
    blocks: Vec<Block>,
}

impl TicketDialog {
    pub fn existing(ticket: Ticket) -> Self {
        let mut dialog = Self {
            status: ticket.status,
            ticket: Some(ticket),
            editing: false,
            title: String::new(),
            details: text_editor::Content::new(),
            blocks: Vec::new(),
        };
        dialog.show_preview();
        dialog
    }

    pub fn new_ticket(status: Status) -> (Self, Task<super::Message>) {
        let mut dialog = Self {
            status,
            ticket: None,
            editing: false,
            title: String::new(),
            details: text_editor::Content::new(),
            blocks: Vec::new(),
        };
        let task = dialog.show_editor();
        (dialog, task)
    }

    pub fn show_preview(&mut self) {
        let Some(ticket) = &self.ticket else {
            return;
        };
        self.blocks = markdown::parse(&ticket.details);
        self.editing = false;
    }

    fn show_editor(&mut self) -> Task<super::Message> {
        let (title, details) = self.original_content();
        self.title = title;
        self.details = text_editor::Content::with_text(&details);
        self.editing = true;
        Task::batch([
            operation::focus(TITLE_INPUT),
            operation::move_cursor_to_end(TITLE_INPUT),
        ])
    }

    fn original_content(&self) -> (String, String) {
        self.ticket
            .as_ref()
            .map(|t| (t.title.clone(), t.details.clone()))
            .unwrap_or_default()
    }

    fn edited_content(&self) -> (String, String) {
        (self.title.clone(), self.details.text())
    }

    pub fn is_dirty(&self) -> bool {
        self.editing && self.edited_content() != self.original_content()
    }

    fn can_save(&self) -> bool {
        self.editing && !self.title.trim().is_empty() && self.is_dirty()
    }

    fn dialog_title(&self) -> String {
        match (&self.ticket, self.editing) {
            (Some(ticket), false) => format!("#{} · {}", ticket.id, ticket.status.label()),
            (Some(ticket), true) => format!("Edit #{}", ticket.id),
            (None, _) => format!("New {} Ticket", self.status.label()),
        }
    }

    pub fn view(&self) -> Element<'_, super::Message> {
        let title = self.dialog_title();
        let (header, body) = match (&self.ticket, self.editing) {
            (Some(ticket), false) => {
                let delete = with_tooltip(
                    button("Delete")
                        .padding([6, 14])
                        .style(style::destructive)
                        .on_press(Message::AskDelete.into()),
                    "Delete ticket (Delete)",
                );
                let edit = with_tooltip(
                    button("Edit")
                        .padding([6, 14])
                        .style(style::regular)
                        .on_press(Message::Edit.into()),
                    "Edit (E)",
                );
                let close = button(text("✕").size(14))
                    .padding([6, 10])
                    .style(style::flat)
                    .on_press(super::Message::CloseDialog);
                let on_task: OnTaskToggled =
                    Some(|marker, checked| Message::TaskToggled(marker, checked).into());
                (
                    header_bar(
                        delete,
                        text(title).font(style::BOLD),
                        row![edit, close].spacing(6),
                    ),
                    ticket_body(ticket, &self.blocks, on_task),
                )
            }
            _ => {
                let cancel = button("Cancel")
                    .padding([6, 14])
                    .style(style::regular)
                    .on_press(Message::Cancel.into());
                let save = with_tooltip(
                    button("Save")
                        .padding([6, 14])
                        .style(style::suggested)
                        .on_press_maybe(self.can_save().then_some(Message::Save.into())),
                    "Save (Ctrl+S)",
                );
                (
                    header_bar(cancel, text(title).font(style::BOLD), save),
                    self.editor(),
                )
            }
        };
        dialog_frame(column![header, body].into())
    }

    fn editor(&self) -> Element<'_, super::Message> {
        let title = text_input("Title", &self.title)
            .id(TITLE_INPUT)
            .padding(12)
            .size(16)
            .style(style::input)
            .on_input(|title| Message::TitleChanged(title).into())
            .on_submit(Message::Save.into());
        let details = text_editor(&self.details)
            .placeholder("Markdown")
            .font(style::EDITOR_FONT)
            .size(15)
            .line_height(1.6)
            .padding(12)
            .wrapping(Wrapping::WordOrGlyph)
            .height(Fill)
            .style(style::editor)
            .on_action(|action| Message::Details(action).into())
            .key_binding(|press| {
                markdown_input::binding(
                    press,
                    |assist| Message::Assist(assist).into(),
                    Message::Paste.into(),
                )
            });
        column![
            title,
            space().height(6),
            text("Details").font(style::BOLD),
            details,
        ]
        .spacing(12)
        .padding(Padding {
            top: 12.0,
            right: 18.0,
            bottom: 18.0,
            left: 18.0,
        })
        .into()
    }
}

fn with_tooltip<'a>(
    content: impl Into<Element<'a, super::Message>>,
    tip: &'a str,
) -> Element<'a, super::Message> {
    tooltip(
        content,
        container(text(tip).size(style::CAPTION_SIZE))
            .padding([4, 8])
            .style(style::toast),
        tooltip::Position::Bottom,
    )
    .into()
}

/// A ticket dialog's frame, as large as it may be in the window.
pub fn dialog_frame(content: Element<'_, super::Message>) -> Element<'_, super::Message> {
    container(content)
        .width(Fill)
        .height(Fill)
        .max_width(DIALOG_WIDTH)
        .max_height(DIALOG_HEIGHT)
        .style(style::dialog)
        .into()
}

/// The preview of a ticket: its title, status and dates, and its rendered details.
pub fn ticket_body<'a>(
    ticket: &'a Ticket,
    blocks: &'a [Block],
    on_task_toggled: OnTaskToggled,
) -> Element<'a, super::Message> {
    let pill = container(
        text(ticket.status.label())
            .size(style::CAPTION_SIZE)
            .font(style::BOLD),
    )
    .padding([4, 10])
    .style(style::status_pill(ticket.status));
    let mut dates = format!("Created {}", format_time(ticket.created_at));
    if let Some(completed_at) = ticket.completed_at {
        dates.push_str(&format!(" · Completed {}", format_time(completed_at)));
    }
    let meta = row![
        pill,
        space::horizontal(),
        text(dates).size(style::CAPTION_SIZE).style(style::dim_text),
    ]
    .align_y(iced::Center);
    let details: Element<'_, super::Message> = if ticket.details.trim().is_empty() {
        text("No details.")
            .size(markdown_view::TEXT_SIZE)
            .style(style::dim_text)
            .into()
    } else {
        markdown_view::view(blocks, on_task_toggled)
    };
    // Also speeds up the tables' scrollables, which are inside it.
    scroll::fast(
        scrollable(
            column![
                text(&ticket.title).size(24).font(style::BOLD).width(Fill),
                meta,
                rule::horizontal(1),
                details,
            ]
            .spacing(12)
            .padding(Padding {
                top: 12.0,
                right: 24.0,
                bottom: 24.0,
                left: 24.0,
            }),
        )
        .height(Fill),
    )
    .into()
}

impl App {
    fn ticket_dialog(&mut self) -> Option<&mut TicketDialog> {
        match &mut self.dialog {
            Some(Dialog::Ticket(dialog)) => Some(dialog),
            _ => None,
        }
    }

    pub(super) fn update_ticket_dialog(&mut self, message: Message) -> Task<super::Message> {
        let Some(dialog) = self.ticket_dialog() else {
            return Task::none();
        };
        match message {
            Message::Edit => {
                if !dialog.editing {
                    return dialog.show_editor();
                }
            }
            Message::Cancel => self.leave_editor(),
            Message::Save => return self.save_ticket(),
            Message::AskDelete => self.ask_delete_ticket(),
            Message::TitleChanged(title) => dialog.title = title,
            Message::Details(action) => dialog.details.perform(action),
            Message::Assist(assist) => markdown_input::assist(&mut dialog.details, assist),
            Message::Paste => {
                return iced::clipboard::read().map(|text| Message::Pasted(text).into());
            }
            Message::Pasted(Some(pasted)) => {
                markdown_input::paste_trimmed(&mut dialog.details, &pasted);
            }
            Message::Pasted(None) => {}
            Message::TaskToggled(marker, checked) => self.set_task(&marker, checked),
        }
        Task::none()
    }

    pub(super) fn ticket_key_pressed(&mut self, input: &KeyInput) -> Task<super::Message> {
        let Some(dialog) = self.ticket_dialog() else {
            return Task::none();
        };
        let editing = dialog.editing;
        if input.is_command() && (input.is_char('s') || input.is_named(key::Named::Enter)) {
            return self.save_ticket();
        }
        if input.is_named(key::Named::Escape) {
            if editing {
                self.leave_editor();
            } else {
                self.dialog = None;
            }
            return Task::none();
        }
        // Plain keys only act on the preview, so they still reach the editor's fields.
        if editing || input.captured {
            return Task::none();
        }
        if input.is_char('e') && (input.is_plain() || input.is_command()) {
            if let Some(dialog) = self.ticket_dialog() {
                return dialog.show_editor();
            }
        } else if input.is_delete() {
            self.ask_delete_ticket();
        }
        Task::none()
    }

    /// Leaving the editor of a saved ticket returns to its preview, and of a new one closes
    /// the dialog, confirming either if anything was typed.
    fn leave_editor(&mut self) {
        let Some(dialog) = self.ticket_dialog() else {
            return;
        };
        let saved = dialog.ticket.is_some();
        match (saved, dialog.is_dirty()) {
            (true, true) => self.ask_discard(AfterDiscard::ShowPreview),
            (true, false) => dialog.show_preview(),
            (false, true) => self.ask_discard(AfterDiscard::CloseDialog),
            (false, false) => self.dialog = None,
        }
    }

    fn save_ticket(&mut self) -> Task<super::Message> {
        let Some(dialog) = self.ticket_dialog() else {
            return Task::none();
        };
        if !dialog.can_save() {
            return Task::none();
        }
        let (title, details) = dialog.edited_content();
        let title = title.trim().to_owned();
        let existing = dialog.ticket.as_ref().map(|t| t.id);
        let status = dialog.status;

        let result = match existing {
            Some(id) => self
                .update_ticket(id, &title, &details)
                .map(|ticket| (ticket, Task::none())),
            None => self.create_ticket(status, &title, &details),
        };
        let (ticket, task) = match result {
            Ok(saved) => saved,
            Err(e) => {
                self.toast(format!("Could not save: {e}"));
                return Task::none();
            }
        };
        if let Some(dialog) = self.ticket_dialog() {
            dialog.ticket = Some(ticket);
            if existing.is_some() {
                dialog.show_preview();
            } else {
                // A new ticket stays open in the editor, now editing the saved ticket.
                dialog.title = title;
            }
        }
        task
    }

    /// Saves a checkbox clicked in the preview by rewriting its marker in the details.
    fn set_task(&mut self, marker: &Range<usize>, checked: bool) {
        let Some(ticket) = self.ticket_dialog().and_then(|d| d.ticket.clone()) else {
            return;
        };
        let details = markdown::set_task(&ticket.details, marker, checked);
        match self.update_ticket(ticket.id, &ticket.title, &details) {
            Ok(updated) => {
                if let Some(dialog) = self.ticket_dialog() {
                    dialog.ticket = Some(updated);
                    dialog.show_preview();
                }
            }
            // The preview still shows the stored state, so the checkbox goes back.
            Err(e) => self.toast(format!("Could not update task: {e}")),
        }
    }

    fn ask_delete_ticket(&mut self) {
        let Some(ticket) = self.ticket_dialog().and_then(|d| d.ticket.clone()) else {
            return;
        };
        self.ask(
            "Delete ticket?",
            format!("“{}” will be removed from the board.", ticket.title),
            "Delete",
            AlertAction::DeleteTicket(ticket.id),
        );
    }

    pub(super) fn delete_dialog_ticket(&mut self, id: i64) {
        match self.delete_ticket(id) {
            Ok(()) => {
                self.dialog = None;
                self.toast("Ticket deleted");
            }
            Err(e) => self.toast(format!("Could not delete: {e}")),
        }
    }
}
