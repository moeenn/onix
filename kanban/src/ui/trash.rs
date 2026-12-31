//! Pages listing deleted projects, and a board's archived and deleted tickets, with buttons
//! for restoring each or deleting it (for good, if it's already deleted). Clicking a ticket
//! shows a read-only preview of it, with the same options.

use chrono::Utc;
use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{Element, Fill, Length, Task};

use super::scroll;
use super::ticket_dialog::{dialog_frame, ticket_body};
use super::{
    AlertAction, App, Dialog, Screen, back_button, empty_page, format_time, header_bar, style,
    title_text, title_with_subtitle,
};
use crate::markdown::{self, Block};
use crate::model::{Project, Ticket};

const MAX_WIDTH: f32 = 900.0;
const ID_WIDTH: f32 = 70.0;
const INFO_WIDTH: f32 = 170.0;

#[derive(Debug, Clone)]
pub enum Message {
    RestoreProject(i64),
    AskPurgeProject(Project),
    Preview(Ticket),
    Restore(i64),
    /// Deletes an archived ticket, which can then still be restored from the deleted ones.
    Delete(i64),
    AskPurge(Ticket),
}

impl From<Message> for super::Message {
    fn from(message: Message) -> Self {
        super::Message::Trash(message)
    }
}

/// A read-only archived or deleted ticket, with buttons for deleting and restoring it.
pub struct PreviewDialog {
    ticket: Ticket,
    blocks: Vec<Block>,
    /// Whether the ticket is archived rather than deleted.
    archived: bool,
}

impl PreviewDialog {
    pub fn view(&self) -> Element<'_, super::Message> {
        let id = self.ticket.id;
        let delete = if self.archived {
            button("Delete").on_press(Message::Delete(id).into())
        } else {
            button("Delete Permanently").on_press(Message::AskPurge(self.ticket.clone()).into())
        };
        let restore = button("Restore")
            .padding([6, 14])
            .style(style::restore)
            .on_press(Message::Restore(id).into());
        // No close button, which would crowd Restore; Escape still closes the dialog.
        let title = format!("#{} · {}", id, self.ticket.status.label());
        let header = header_bar(
            delete.padding([6, 14]).style(style::destructive),
            text(title).font(style::BOLD),
            restore,
        );
        // The ticket can't be changed from here, so its checkboxes only show their state.
        dialog_frame(column![header, ticket_body(&self.ticket, &self.blocks, None)].into())
    }
}

impl App {
    pub(super) fn show_deleted_projects(&mut self) {
        self.screen = Screen::DeletedProjects;
        self.reload_deleted_projects();
    }

    fn reload_deleted_projects(&mut self) {
        match self.store.list_deleted_projects() {
            Ok(projects) => self.deleted_projects = projects,
            Err(e) => self.toast(format!("Could not load projects: {e}")),
        }
    }

    /// Loads the archived or deleted tickets of the open board, for the page showing them.
    pub(super) fn reload_trash(&mut self) {
        let Some(project) = self.board.as_ref().map(|b| b.project().id) else {
            return;
        };
        let result = match self.screen {
            // Archives tickets that are due first, so the list is up to date.
            Screen::ArchivedTickets => self
                .store
                .archive_completed(Utc::now())
                .and_then(|_| self.store.list_archived_tickets(project)),
            Screen::DeletedTickets => self.store.list_deleted_tickets(project),
            _ => return,
        };
        match result {
            Ok(tickets) => self.trash = tickets,
            Err(e) => self.toast(format!("Could not load tickets: {e}")),
        }
    }

    pub(super) fn update_trash(&mut self, message: Message) -> Task<super::Message> {
        match message {
            Message::RestoreProject(id) => {
                let message = match self.store.restore_project(id) {
                    Ok(project) => format!("“{}” restored", project.name),
                    Err(e) => format!("Could not restore project: {e}"),
                };
                self.toast(message);
                self.reload_deleted_projects();
            }
            Message::AskPurgeProject(project) => self.ask(
                "Permanently delete project?",
                format!(
                    "“{}” and all of its tickets will be erased. This cannot be undone.",
                    project.name
                ),
                "Delete Permanently",
                AlertAction::PurgeProject(project.id),
            ),
            Message::Preview(ticket) => {
                self.dialog = Some(Dialog::Preview(PreviewDialog {
                    blocks: markdown::parse(&ticket.details),
                    ticket,
                    archived: self.screen == Screen::ArchivedTickets,
                }));
            }
            Message::Restore(id) => {
                self.dialog = None;
                self.restore_ticket(id);
            }
            Message::Delete(id) => {
                self.dialog = None;
                match self.delete_ticket(id) {
                    Ok(()) => self.toast("Ticket deleted"),
                    Err(e) => self.toast(format!("Could not delete ticket: {e}")),
                }
                self.reload_trash();
            }
            Message::AskPurge(ticket) => {
                self.dialog = None;
                self.ask(
                    "Permanently delete ticket?",
                    format!("“{}” will be erased. This cannot be undone.", ticket.title),
                    "Delete Permanently",
                    AlertAction::PurgeTicket(ticket.id),
                );
            }
        }
        Task::none()
    }

    pub(super) fn purge_project(&mut self, id: i64) {
        let message = match self.store.purge_project(id) {
            Ok(()) => "Project permanently deleted".to_owned(),
            Err(e) => format!("Could not delete project: {e}"),
        };
        self.toast(message);
        self.reload_deleted_projects();
    }

    /// Puts an archived ticket back on the board, or undeletes a deleted one.
    fn restore_ticket(&mut self, id: i64) {
        let message = if self.screen == Screen::ArchivedTickets {
            match self.store.unarchive_ticket(id) {
                Ok(ticket) => format!("Restored to {}", ticket.status.label()),
                Err(e) => format!("Could not restore: {e}"),
            }
        } else {
            match self.store.restore_ticket(id) {
                Ok(ticket) if ticket.archived_at.is_some() => {
                    "Restored to Archived Tickets".to_owned()
                }
                Ok(ticket) => format!("Restored to {}", ticket.status.label()),
                Err(e) => format!("Could not restore: {e}"),
            }
        };
        self.toast(message);
        self.refresh_board();
        self.reload_trash();
    }

    /// Erases a deleted ticket. It isn't on the board, so the board needn't be refreshed.
    pub(super) fn purge_ticket(&mut self, id: i64) {
        match self.store.purge_ticket(id) {
            Ok(()) => self.toast("Ticket permanently deleted"),
            Err(e) => self.toast(format!("Could not delete ticket: {e}")),
        }
        self.reload_trash();
    }

    pub(super) fn deleted_projects_view(&self) -> Element<'_, super::Message> {
        let header = header_bar(
            back_button("Back to Projects"),
            title_text("Deleted Projects"),
            space(),
        );
        if self.deleted_projects.is_empty() {
            return column![
                header,
                empty_page(
                    "No Deleted Projects",
                    "Projects you delete can be restored from here.",
                    None,
                ),
            ]
            .into();
        }
        let rows = self.deleted_projects.iter().map(|(project, deleted_at)| {
            let info = column![
                text(&project.name).font(style::BOLD),
                text(format!("Deleted {}", format_time(*deleted_at)))
                    .size(style::CAPTION_SIZE)
                    .style(style::dim_text),
            ]
            .spacing(2)
            .width(Fill);
            let actions = actions(
                Message::RestoreProject(project.id),
                "Delete Permanently",
                Message::AskPurgeProject(project.clone()),
            );
            container(row![info, actions].spacing(12).align_y(iced::Center))
                .padding([10, 14])
                .into()
        });
        column![header, page_table(separated(rows.collect()))].into()
    }

    pub(super) fn trash_view(&self) -> Element<'_, super::Message> {
        let archived = self.screen == Screen::ArchivedTickets;
        let project = self
            .board
            .as_ref()
            .map_or("", |b| b.project().name.as_str());
        let title = if archived {
            "Archived Tickets"
        } else {
            "Deleted Tickets"
        };
        let header = header_bar(
            back_button("Back to Board"),
            title_with_subtitle(title, project),
            space(),
        );
        if self.trash.is_empty() {
            let (title, description) = if archived {
                (
                    "No Archived Tickets",
                    "Completed tickets move here a week after they were completed.",
                )
            } else {
                (
                    "No Deleted Tickets",
                    "Tickets you delete from this board can be restored from here.",
                )
            };
            return column![header, empty_page(title, description, None)].into();
        }

        let heading = |label: &'static str, width: Length| {
            text(label)
                .font(style::BOLD)
                .size(style::CAPTION_SIZE + 1.0)
                .width(width)
        };
        let actions_width = if archived { 190.0 } else { 260.0 };
        let mut rows: Vec<Element<'_, super::Message>> = vec![
            container(
                row![
                    heading("ID", ID_WIDTH.into()),
                    heading("Title", Fill),
                    heading(
                        if archived { "Completed" } else { "Status" },
                        INFO_WIDTH.into()
                    ),
                    space().width(actions_width),
                ]
                .spacing(12),
            )
            .padding([10, 14])
            .into(),
        ];
        rows.extend(self.trash.iter().map(|ticket| {
            let info = if archived {
                ticket.completed_at.map(format_time).unwrap_or_default()
            } else {
                // `label` is the capitalized form ("In-Progress"), not the stored "in-progress".
                ticket.status.label().to_owned()
            };
            let (delete_label, delete) = if archived {
                ("Delete", Message::Delete(ticket.id))
            } else {
                ("Delete Permanently", Message::AskPurge(ticket.clone()))
            };
            let cells = row![
                text(format!("#{}", ticket.id)).width(ID_WIDTH),
                text(&ticket.title).width(Fill),
                text(info).width(INFO_WIDTH),
                container(actions(Message::Restore(ticket.id), delete_label, delete))
                    .align_right(actions_width),
            ]
            .spacing(12)
            .align_y(iced::Center);
            button(cells)
                .padding([6, 14])
                .width(Fill)
                .style(style::table_row)
                .on_press(Message::Preview(ticket.clone()).into())
                .into()
        }));
        column![header, page_table(separated(rows))].into()
    }
}

/// Restore and delete buttons for a row.
fn actions<'a>(
    restore: Message,
    delete_label: &'a str,
    delete: Message,
) -> Element<'a, super::Message> {
    row![
        button(text("Restore").size(style::CAPTION_SIZE + 1.0))
            .padding([5, 12])
            .style(style::restore)
            .on_press(restore.into()),
        button(text(delete_label).size(style::CAPTION_SIZE + 1.0))
            .padding([5, 12])
            .style(style::flat_destructive)
            .on_press(delete.into()),
    ]
    .spacing(6)
    .into()
}

/// `rows` with a line between each.
fn separated(rows: Vec<Element<'_, super::Message>>) -> Element<'_, super::Message> {
    let mut list = column![];
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            list = list.push(container(space().width(Fill).height(1)).style(style::separator));
        }
        list = list.push(row);
    }
    list.into()
}

/// A framed table in the middle of the page, which scrolls when it's longer than the page.
fn page_table(table: Element<'_, super::Message>) -> Element<'_, super::Message> {
    scroll::fast(
        scrollable(
            container(container(table).max_width(MAX_WIDTH).style(style::table))
                .center_x(Fill)
                .padding(18),
        )
        .height(Fill),
    )
    .into()
}
