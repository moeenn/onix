//! The main window: the project cards, a project's board, and the pages of deleted and
//! archived things, with dialogs on top of them.

mod board;
mod context_menu;
mod decorations;
mod markdown_input;
mod markdown_view;
mod projects;
mod scroll;
mod style;
mod ticket_dialog;
mod trash;

use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use iced::keyboard::{self, Key, key};
use iced::widget::{
    button, center, column, container, mouse_area, opaque, row, space, stack, text,
};
use iced::{Element, Event, Fill, Point, Size, Subscription, Task, event, mouse, window};

use crate::db::Store;
use crate::model::{Project, Ticket};
use board::Board;
use decorations::Decorations;
use projects::ProjectDialog;
use ticket_dialog::TicketDialog;
use trash::PreviewDialog;

/// Also the name of the installed desktop file and icon, so desktops can match them to the
/// app's windows.
const APP_ID: &str = "dev.onix.Kanban";
const TOAST_TIMEOUT: Duration = Duration::from_secs(4);
const DEFAULT_SIZE: Size = Size::new(1500.0, 900.0);

pub fn run(store: Store) -> iced::Result {
    let store = std::cell::Cell::new(Some(store));
    iced::application(
        move || App::new(store.take().expect("the app boots once")),
        App::update,
        App::view,
    )
    .title("Onix Kanban")
    .subscription(App::subscription)
    .window(window::Settings {
        size: DEFAULT_SIZE,
        min_size: Some(Size::new(600.0, 400.0)),
        decorations: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: APP_ID.to_owned(),
            ..Default::default()
        },
        ..window::Settings::default()
    })
    .theme(style::theme())
    .default_font(style::UI_FONT)
    .run()
}

/// The page the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Projects,
    DeletedProjects,
    Board,
    ArchivedTickets,
    DeletedTickets,
}

enum Dialog {
    Project(ProjectDialog),
    Ticket(TicketDialog),
    /// A read-only archived or deleted ticket.
    Preview(PreviewDialog),
}

/// A question asked before doing something that can't easily be undone.
struct Alert {
    title: &'static str,
    body: String,
    confirm: &'static str,
    action: AlertAction,
}

#[derive(Debug, Clone, Copy)]
enum AlertAction {
    DeleteProject(i64),
    PurgeProject(i64),
    /// Deletes the ticket open in the ticket dialog.
    DeleteTicket(i64),
    PurgeTicket(i64),
    /// Throws away the edits in the ticket dialog.
    Discard(AfterDiscard),
}

#[derive(Debug, Clone, Copy)]
enum AfterDiscard {
    CloseDialog,
    ShowPreview,
}

struct Toast {
    message: String,
    until: Instant,
}

/// A key press, with whether a widget such as a text field already handled it.
#[derive(Debug, Clone)]
pub struct KeyInput {
    /// The key without modifiers applied, for combinations such as Ctrl+N.
    key: Key,
    /// The key with modifiers applied, for keys typed with Shift on some layouts, like `/`.
    modified_key: Key,
    modifiers: keyboard::Modifiers,
    captured: bool,
}

impl KeyInput {
    fn is_named(&self, name: key::Named) -> bool {
        self.key == Key::Named(name)
    }

    /// Whether no modifier such as Ctrl or Shift is held.
    fn is_plain(&self) -> bool {
        self.modifiers.is_empty()
    }

    /// Whether only Ctrl (Cmd on macOS) is held.
    fn is_command(&self) -> bool {
        self.modifiers.command() && !self.modifiers.shift() && !self.modifiers.alt()
    }

    /// Whether this is the letter `c`, ignoring case.
    fn is_char(&self, c: char) -> bool {
        matches!(self.key.as_ref(), Key::Character(s) if s.eq_ignore_ascii_case(c.encode_utf8(&mut [0; 4])))
    }

    /// Whether this types `c`, with whatever modifiers the layout needs for it.
    fn types(&self, c: &str) -> bool {
        self.modified_key.as_ref() == Key::Character(c)
            && !self.modifiers.command()
            && !self.modifiers.alt()
    }

    fn is_activate(&self) -> bool {
        self.is_plain() && (self.is_named(key::Named::Enter) || self.is_named(key::Named::Space))
    }

    fn is_delete(&self) -> bool {
        self.is_plain() && self.is_named(key::Named::Delete)
    }

    /// The direction of an arrow key.
    fn direction(&self) -> Option<Direction> {
        match self.key.as_ref() {
            Key::Named(key::Named::ArrowUp) => Some(Direction::Up),
            Key::Named(key::Named::ArrowDown) => Some(Direction::Down),
            Key::Named(key::Named::ArrowLeft) => Some(Direction::Left),
            Key::Named(key::Named::ArrowRight) => Some(Direction::Right),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone)]
pub enum Message {
    Key(KeyInput),
    CursorMoved(Point),
    MouseReleased,
    WindowResized(Size),
    Tick(Instant),
    OpenLink(String),
    /// Goes back to the page under the current one.
    Back,
    AlertConfirm,
    AlertCancel,
    CloseDialog,
    Projects(projects::Message),
    Board(board::Message),
    Ticket(ticket_dialog::Message),
    Trash(trash::Message),
    Window(decorations::Message),
}

pub struct App {
    store: Store,
    screen: Screen,
    projects: Vec<Project>,
    /// Index of the project card the arrow keys move from.
    selected_project: Option<usize>,
    deleted_projects: Vec<(Project, DateTime<Utc>)>,
    /// The open project's board, while the board or its pages are shown.
    board: Option<Board>,
    /// Archived or deleted tickets of the open board, for those pages.
    trash: Vec<Ticket>,
    dialog: Option<Dialog>,
    alert: Option<Alert>,
    toast: Option<Toast>,
    window_size: Size,
    decorations: Decorations,
}

impl App {
    fn new(store: Store) -> Self {
        let mut app = Self {
            store,
            screen: Screen::Projects,
            projects: Vec::new(),
            selected_project: None,
            deleted_projects: Vec::new(),
            board: None,
            trash: Vec::new(),
            dialog: None,
            alert: None,
            toast: None,
            window_size: DEFAULT_SIZE,
            decorations: Decorations::default(),
        };
        app.refresh_projects();
        app
    }

    fn toast(&mut self, message: impl Into<String>) {
        self.toast = Some(Toast {
            message: message.into(),
            until: Instant::now() + TOAST_TIMEOUT,
        });
    }

    fn ask(
        &mut self,
        title: &'static str,
        body: String,
        confirm: &'static str,
        action: AlertAction,
    ) {
        self.alert = Some(Alert {
            title,
            body,
            confirm,
            action,
        });
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Key(input) => return self.key_pressed(&input),
            Message::CursorMoved(position) => {
                if let Some(board) = &mut self.board {
                    board.cursor_moved(position);
                }
            }
            Message::MouseReleased => return self.mouse_released(),
            Message::WindowResized(size) => {
                self.window_size = size;
                return self.decorations.update(decorations::Message::Resized);
            }
            Message::Tick(now) => {
                if self.toast.as_ref().is_some_and(|toast| toast.until <= now) {
                    self.toast = None;
                }
            }
            Message::OpenLink(url) => open_link(&url),
            Message::Back => self.back(),
            Message::AlertCancel => self.alert = None,
            Message::AlertConfirm => {
                if let Some(alert) = self.alert.take() {
                    return self.confirmed(alert.action);
                }
            }
            Message::CloseDialog => return self.close_dialog(),
            Message::Projects(message) => return self.update_projects(message),
            Message::Board(message) => return self.update_board(message),
            Message::Ticket(message) => return self.update_ticket_dialog(message),
            Message::Trash(message) => return self.update_trash(message),
            Message::Window(message) => return self.decorations.update(message),
        }
        Task::none()
    }

    fn confirmed(&mut self, action: AlertAction) -> Task<Message> {
        match action {
            AlertAction::DeleteProject(id) => self.delete_project(id),
            AlertAction::PurgeProject(id) => self.purge_project(id),
            AlertAction::DeleteTicket(id) => self.delete_dialog_ticket(id),
            AlertAction::PurgeTicket(id) => self.purge_ticket(id),
            AlertAction::Discard(AfterDiscard::CloseDialog) => self.dialog = None,
            AlertAction::Discard(AfterDiscard::ShowPreview) => {
                if let Some(Dialog::Ticket(dialog)) = &mut self.dialog {
                    dialog.show_preview();
                }
            }
        }
        Task::none()
    }

    /// Closes the open dialog, asking first if it holds unsaved edits.
    fn close_dialog(&mut self) -> Task<Message> {
        if let Some(Dialog::Ticket(dialog)) = &self.dialog
            && dialog.is_dirty()
        {
            self.ask_discard(AfterDiscard::CloseDialog);
            return Task::none();
        }
        self.dialog = None;
        Task::none()
    }

    fn ask_discard(&mut self, then: AfterDiscard) {
        self.alert = Some(Alert {
            title: "Discard changes?",
            body: "Your edits to this ticket have not been saved.".to_owned(),
            confirm: "Discard",
            action: AlertAction::Discard(then),
        });
    }

    fn back(&mut self) {
        match self.screen {
            Screen::Projects => {}
            Screen::DeletedProjects | Screen::Board => {
                self.screen = Screen::Projects;
                self.board = None;
                // Picks up projects restored on the deleted projects page.
                self.refresh_projects();
            }
            Screen::ArchivedTickets | Screen::DeletedTickets => {
                self.screen = Screen::Board;
                self.trash.clear();
            }
        }
    }

    fn key_pressed(&mut self, input: &KeyInput) -> Task<Message> {
        if self.alert.is_some() {
            // Like the alerts' default response, Enter cancels too.
            if input.is_named(key::Named::Escape)
                || input.is_plain() && input.is_named(key::Named::Enter)
            {
                self.alert = None;
            }
            return Task::none();
        }
        if let Some(dialog) = &self.dialog {
            return match dialog {
                Dialog::Project(_) | Dialog::Preview(_) => {
                    if input.is_named(key::Named::Escape) {
                        self.dialog = None;
                    }
                    Task::none()
                }
                Dialog::Ticket(_) => self.ticket_key_pressed(input),
            };
        }
        let alt_left = input.modifiers.alt()
            && !input.modifiers.command()
            && input.is_named(key::Named::ArrowLeft);
        match self.screen {
            Screen::Projects => self.projects_key_pressed(input),
            Screen::Board => {
                if alt_left {
                    self.back();
                    return Task::none();
                }
                self.board_key_pressed(input)
            }
            Screen::DeletedProjects | Screen::ArchivedTickets | Screen::DeletedTickets => {
                if alt_left || input.is_named(key::Named::Escape) && !input.captured {
                    self.back();
                }
                Task::none()
            }
        }
    }

    fn mouse_released(&mut self) -> Task<Message> {
        let Some(board) = &mut self.board else {
            return Task::none();
        };
        match board.release() {
            board::Release::None => Task::none(),
            board::Release::Click(id) => self.open_ticket(id),
            board::Release::Drop { id, status, index } => {
                self.move_ticket(id, status, index);
                Task::none()
            }
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![event::listen_with(|event, status, _| match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                ..
            }) => Some(Message::Key(KeyInput {
                key,
                modified_key,
                modifiers,
                captured: status == event::Status::Captured,
            })),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                Some(Message::MouseReleased)
            }
            Event::Window(window::Event::Resized(size)) => Some(Message::WindowResized(size)),
            _ => None,
        })];
        // The pointer is only followed while a ticket may be dragged.
        if self.board.as_ref().is_some_and(Board::is_pressed) {
            subscriptions.push(event::listen_with(|event, _, _| match event {
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::CursorMoved(position))
                }
                _ => None,
            }));
        }
        if self.toast.is_some() {
            subscriptions.push(iced::time::every(Duration::from_millis(250)).map(Message::Tick));
        }
        Subscription::batch(subscriptions)
    }

    fn view(&self) -> Element<'_, Message> {
        let page = match self.screen {
            Screen::Projects => self.projects_view(),
            Screen::DeletedProjects => self.deleted_projects_view(),
            Screen::Board => self.board_view(),
            Screen::ArchivedTickets | Screen::DeletedTickets => self.trash_view(),
        };
        let mut layers = stack![page].width(Fill).height(Fill);
        if let Some(dragged) = self.board.as_ref().and_then(Board::dragged_view) {
            layers = layers.push(dragged);
        }
        if let Some(menu) = self
            .board
            .as_ref()
            .and_then(|b| b.menu_view(self.window_size))
        {
            layers = layers.push(menu);
        }
        if let Some(dialog) = &self.dialog {
            let content = match dialog {
                Dialog::Project(dialog) => dialog.view(),
                Dialog::Ticket(dialog) => dialog.view(),
                Dialog::Preview(dialog) => dialog.view(),
            };
            layers = layers.push(modal(content));
        }
        if let Some(alert) = &self.alert {
            layers = layers.push(modal(alert_view(alert)));
        }
        if let Some(toast) = &self.toast {
            layers = layers.push(
                container(
                    container(text(&toast.message))
                        .padding([10, 18])
                        .style(style::toast),
                )
                .center_x(Fill)
                .align_bottom(Fill)
                .padding(24),
            );
        }
        if let Some(handles) = self.decorations.resize_handles() {
            layers = layers.push(handles);
        }
        layers.into()
    }
}

/// Shows `content` over the page, which can't be used until it closes.
fn modal(content: Element<'_, Message>) -> Element<'_, Message> {
    opaque(
        mouse_area(center(opaque(content)).padding(24).style(style::backdrop))
            .interaction(mouse::Interaction::Idle),
    )
}

fn alert_view(alert: &Alert) -> Element<'_, Message> {
    let buttons = row![
        button(center_text("Cancel"))
            .width(Fill)
            .padding([8, 12])
            .style(style::regular)
            .on_press(Message::AlertCancel),
        button(center_text(alert.confirm))
            .width(Fill)
            .padding([8, 12])
            .style(style::destructive)
            .on_press(Message::AlertConfirm),
    ]
    .spacing(12);
    container(
        column![
            text(alert.title)
                .font(style::BOLD)
                .size(20)
                .center()
                .width(Fill),
            text(&alert.body).center().width(Fill),
            space().height(8),
            buttons,
        ]
        .spacing(10),
    )
    .padding(24)
    .max_width(420)
    .style(style::dialog)
    .into()
}

fn center_text(label: &str) -> Element<'_, Message> {
    text(label).center().width(Fill).into()
}

/// A bar across the top of a page or dialog: buttons at its `start` and `end`, and a title
/// in the middle.
fn header_bar<'a>(
    start: impl Into<Element<'a, Message>>,
    title: impl Into<Element<'a, Message>>,
    end: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let buttons = row![start.into(), space::horizontal(), end.into()]
        .align_y(iced::Center)
        .padding([0, 8])
        .height(style::HEADER_HEIGHT);
    container(stack![buttons, center(title).height(style::HEADER_HEIGHT)])
        .width(Fill)
        .style(style::header_bar)
        .into()
}

/// A page's header bar, which is also the window's title bar.
fn page_header_bar<'a>(
    start: impl Into<Element<'a, Message>>,
    title: impl Into<Element<'a, Message>>,
    end: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let end = row![end.into(), decorations::window_buttons()]
        .spacing(8)
        .align_y(iced::Center);
    decorations::title_bar(header_bar(start, title, end))
}

fn title_text(title: &str) -> Element<'_, Message> {
    text(title).font(style::BOLD).into()
}

/// A title with a smaller line under it.
fn title_with_subtitle<'a>(title: &'a str, subtitle: &'a str) -> Element<'a, Message> {
    column![
        text(title).font(style::BOLD),
        text(subtitle)
            .size(style::CAPTION_SIZE)
            .style(style::dim_text),
    ]
    .align_x(iced::Center)
    .into()
}

/// The back button of pages pushed on top of another.
fn back_button(tooltip: &str) -> Element<'_, Message> {
    iced::widget::tooltip(
        button(text("‹").size(22).line_height(1.0))
            .padding([2, 12])
            .style(style::flat)
            .on_press(Message::Back),
        container(text(tooltip).size(style::CAPTION_SIZE))
            .padding([4, 8])
            .style(style::toast),
        iced::widget::tooltip::Position::Bottom,
    )
    .into()
}

/// A page's content when it has nothing to show.
fn empty_page<'a>(
    title: &'a str,
    description: &'a str,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut content = column![
        text(title).font(style::BOLD).size(26),
        text(description).style(style::dim_text),
    ]
    .spacing(12)
    .align_x(iced::Center);
    if let Some(action) = action {
        content = content.push(space().height(12)).push(action);
    }
    center(content).into()
}

/// Opens `url` in the desktop's default handler for it.
fn open_link(url: &str) {
    if let Err(e) = std::process::Command::new("xdg-open").arg(url).spawn() {
        eprintln!("error: could not open {url}: {e}");
    }
}

pub fn format_time(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local)
        .format("%b %-d, %Y %H:%M")
        .to_string()
}
