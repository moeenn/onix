//! Right-click menus: an area that reports where in the window it was right-clicked, and
//! the menu shown there, over the page.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, overlay, renderer};
use iced::widget::{button, column, container, mouse_area, opaque, pin, space, stack, text};
use iced::{Element, Event, Fill, Length, Point, Rectangle, Size, Vector, mouse};

use super::style;

const MENU_WIDTH: f32 = 220.0;
const ITEM_HEIGHT: f32 = 32.0;
const MENU_PADDING: f32 = 4.0;
const SEPARATOR_HEIGHT: f32 = 9.0;
/// Space kept between a menu and the window's edges.
const WINDOW_MARGIN: f32 = 4.0;

/// Wraps `content`, publishing `on_open` with the pointer's position in the window when it
/// is right-clicked.
pub fn context_area<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    on_open: impl Fn(Point) -> Message + 'a,
) -> ContextArea<'a, Message, Theme, Renderer> {
    ContextArea {
        content: content.into(),
        on_open: Box::new(on_open),
    }
}

pub struct ContextArea<'a, Message, Theme = iced::Theme, Renderer = iced::Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    on_open: Box<dyn Fn(Point) -> Message + 'a>,
}

/// How far the area is drawn from where it's laid out, as the scrollables around it move
/// it. The cursor a widget gets is in layout coordinates, and this turns it into the
/// window's. Only overlays are told it, and they're asked for before every update.
#[derive(Default)]
struct State {
    translation: Vector,
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for ContextArea<'_, Message, Theme, Renderer>
where
    Renderer: iced::advanced::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if shell.is_event_captured() {
            return;
        }
        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) = event
            && let Some(position) = cursor.position_over(layout.bounds())
        {
            let translation = tree.state.downcast_ref::<State>().translation;
            shell.publish((self.on_open)(position + translation));
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        tree.state.downcast_mut::<State>().translation = translation;
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<ContextArea<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    fn from(area: ContextArea<'a, Message, Theme, Renderer>) -> Self {
        Element::new(area)
    }
}

/// A menu's items, top to bottom.
pub struct Menu<'a, Message> {
    items: Vec<Element<'a, Message>>,
    height: f32,
}

impl<'a, Message: Clone + 'a> Menu<'a, Message> {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            height: 2.0 * MENU_PADDING,
        }
    }

    pub fn item(self, label: impl text::IntoFragment<'a>, message: Message) -> Self {
        self.button(label, message, style::flat)
    }

    /// An item that deletes something, in the destructive color.
    pub fn destructive(self, label: impl text::IntoFragment<'a>, message: Message) -> Self {
        self.button(label, message, style::flat_destructive)
    }

    fn button(
        mut self,
        label: impl text::IntoFragment<'a>,
        message: Message,
        style: fn(&iced::Theme, button::Status) -> button::Style,
    ) -> Self {
        self.items.push(
            button(text(label).height(Fill).align_y(iced::Center))
                .width(Fill)
                .height(ITEM_HEIGHT)
                .padding([0, 12])
                .style(style)
                .on_press(message)
                .into(),
        );
        self.height += ITEM_HEIGHT;
        self
    }

    pub fn separator(mut self) -> Self {
        self.items.push(
            container(container(space().width(Fill).height(1)).style(style::separator))
                .padding([4, 0])
                .into(),
        );
        self.height += SEPARATOR_HEIGHT;
        self
    }

    /// The menu at `position` in a window of size `window`, over everything else, which
    /// can't be used until it closes. Clicking or scrolling outside it sends `on_close`.
    pub fn view(self, position: Point, window: Size, on_close: Message) -> Element<'a, Message> {
        let size = Size::new(MENU_WIDTH, self.height);
        let menu = container(column(self.items))
            .padding(MENU_PADDING)
            .width(size.width)
            .style(style::toast);
        let close = on_close.clone();
        let outside = mouse_area(space().width(Fill).height(Fill))
            .interaction(mouse::Interaction::Idle)
            .on_press(on_close.clone())
            .on_right_press(on_close)
            .on_scroll(move |_| close.clone());
        stack![
            outside,
            pin(opaque(menu)).position(place(position, size, window))
        ]
        .width(Fill)
        .height(Fill)
        .into()
    }
}

/// Where a menu of size `menu` opened at `position` goes: below and right of it, or above
/// or left of it where there's no room, and inside the window regardless.
fn place(position: Point, menu: Size, window: Size) -> Point {
    let axis = |at: f32, size: f32, room: f32| {
        let start = if at + size + WINDOW_MARGIN > room {
            at - size
        } else {
            at
        };
        start.min(room - size - WINDOW_MARGIN).max(WINDOW_MARGIN)
    };
    Point::new(
        axis(position.x, menu.width, window.width),
        axis(position.y, menu.height, window.height),
    )
}

#[cfg(test)]
mod tests {
    use super::{Point, Size, WINDOW_MARGIN, place};

    #[test]
    fn menus_flip_and_stay_inside_the_window() {
        let menu = Size::new(200.0, 100.0);
        let window = Size::new(800.0, 600.0);
        assert_eq!(
            place(Point::new(10.0, 20.0), menu, window),
            Point::new(10.0, 20.0)
        );
        assert_eq!(
            place(Point::new(700.0, 550.0), menu, window),
            Point::new(500.0, 450.0),
            "flipped left and up"
        );
        assert_eq!(
            place(Point::new(100.0, 50.0), menu, Size::new(150.0, 120.0)),
            Point::new(WINDOW_MARGIN, WINDOW_MARGIN),
            "too big to fit either way"
        );
    }
}
