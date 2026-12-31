//! The window's own decorations, drawn in place of the desktop's: the page header doubles as
//! the title bar, with the window buttons at its end, and the window's edges resize it.

use iced::widget::{button, column, container, mouse_area, row, space, text};
use iced::window::{self, Direction};
use iced::{Element, Fill, Length, Task, mouse};

use super::style;

/// How far into the window its edges can be grabbed to resize it.
const EDGE: f32 = 5.0;
/// How far along the edges each corner reaches.
const CORNER: f32 = 16.0;
const BUTTON_SIZE: f32 = 24.0;
/// The size of the shapes drawn on the window buttons.
const ICON_SIZE: f32 = 10.0;

#[derive(Debug, Clone, Copy)]
pub enum Message {
    Drag,
    Resize(Direction),
    Minimize,
    ToggleMaximize,
    Close,
    /// Asks the desktop whether the window is maximized, after it changed size.
    Resized,
    Maximized(bool),
}

impl From<Message> for super::Message {
    fn from(message: Message) -> Self {
        super::Message::Window(message)
    }
}

/// Window state the decorations depend on.
#[derive(Default)]
pub struct Decorations {
    /// Maximized windows can't be resized from their edges.
    maximized: bool,
}

impl Decorations {
    pub fn update(&mut self, message: Message) -> Task<super::Message> {
        // The app has one window.
        let window = window::latest();
        match message {
            Message::Drag => window.and_then(window::drag),
            Message::Resize(direction) => {
                window.and_then(move |id| window::drag_resize(id, direction))
            }
            Message::Minimize => window.and_then(|id| window::minimize(id, true)),
            Message::ToggleMaximize => window.and_then(window::toggle_maximize),
            Message::Close => window.and_then(window::close),
            Message::Resized => window
                .and_then(window::is_maximized)
                .map(|maximized| Message::Maximized(maximized).into()),
            Message::Maximized(maximized) => {
                self.maximized = maximized;
                Task::none()
            }
        }
    }

    /// Handles along the window's edges that resize it, to lay over everything else.
    pub fn resize_handles(&self) -> Option<Element<'_, super::Message>> {
        if self.maximized {
            return None;
        }
        let side = |first, middle, last| {
            column![
                handle(first, EDGE, CORNER - EDGE),
                handle(middle, EDGE, Fill),
                handle(last, EDGE, CORNER - EDGE),
            ]
        };
        let end = |first, middle, last| {
            row![
                handle(first, CORNER, EDGE),
                handle(middle, Fill, EDGE),
                handle(last, CORNER, EDGE),
            ]
        };
        let middle = row![
            side(Direction::NorthWest, Direction::West, Direction::SouthWest),
            space().width(Fill).height(Fill),
            side(Direction::NorthEast, Direction::East, Direction::SouthEast),
        ]
        .height(Fill);
        Some(
            column![
                end(Direction::NorthWest, Direction::North, Direction::NorthEast),
                middle,
                end(Direction::SouthWest, Direction::South, Direction::SouthEast),
            ]
            .into(),
        )
    }
}

fn handle<'a>(
    direction: Direction,
    width: impl Into<Length>,
    height: impl Into<Length>,
) -> Element<'a, super::Message> {
    let interaction = match direction {
        Direction::North | Direction::South => mouse::Interaction::ResizingVertically,
        Direction::East | Direction::West => mouse::Interaction::ResizingHorizontally,
        Direction::NorthEast | Direction::SouthWest => mouse::Interaction::ResizingDiagonallyUp,
        Direction::NorthWest | Direction::SouthEast => mouse::Interaction::ResizingDiagonallyDown,
    };
    mouse_area(space().width(width).height(height))
        .interaction(interaction)
        .on_press(Message::Resize(direction).into())
        .into()
}

/// Makes a page's header bar the window's title bar, which moves the window when dragged and
/// maximizes it when double-clicked.
pub fn title_bar(header: Element<'_, super::Message>) -> Element<'_, super::Message> {
    mouse_area(header)
        .on_press(Message::Drag.into())
        .on_double_click(Message::ToggleMaximize.into())
        .into()
}

/// The minimize, maximize and close buttons.
pub fn window_buttons<'a>() -> Element<'a, super::Message> {
    // The shapes are drawn rather than taken from a font, which may not have them.
    let line = |height| {
        container(space())
            .width(ICON_SIZE)
            .height(height)
            .style(style::window_button_icon)
    };
    let minimize = column![space().height(ICON_SIZE - 1.5), line(1.5)];
    let maximize = container(space())
        .width(ICON_SIZE)
        .height(ICON_SIZE)
        .style(style::window_button_outline);
    let close = text("×").size(18).line_height(1.0);
    row![
        window_button(minimize, Message::Minimize),
        window_button(maximize, Message::ToggleMaximize),
        window_button(close, Message::Close),
    ]
    .spacing(6)
    .padding([0, 4])
    .align_y(iced::Center)
    .into()
}

fn window_button<'a>(
    icon: impl Into<Element<'a, super::Message>>,
    message: Message,
) -> Element<'a, super::Message> {
    button(container(icon).center(Fill))
        .width(BUTTON_SIZE)
        .height(BUTTON_SIZE)
        .padding(0)
        .style(style::window_button)
        .on_press(message.into())
        .into()
}
