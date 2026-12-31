//! Faster wheel and touchpad scrolling than iced's scrollables have on their own.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};

/// How much farther each wheel step or touchpad movement scrolls.
const SPEED: f32 = 1.3;

/// Wraps `content` so the scrollables in it scroll faster. Wrap only the outermost
/// scrollable of a page, or the ones inside it speed up twice.
pub fn fast<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Fast<'a, Message, Theme, Renderer> {
    Fast {
        content: content.into(),
    }
}

pub struct Fast<'a, Message, Theme = iced::Theme, Renderer = iced::Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
}

/// `event`, scrolling farther if it's a scroll.
fn sped_up(event: &Event) -> Option<Event> {
    let Event::Mouse(mouse::Event::WheelScrolled { delta }) = event else {
        return None;
    };
    let delta = match *delta {
        mouse::ScrollDelta::Lines { x, y } => mouse::ScrollDelta::Lines {
            x: x * SPEED,
            y: y * SPEED,
        },
        mouse::ScrollDelta::Pixels { x, y } => mouse::ScrollDelta::Pixels {
            x: x * SPEED,
            y: y * SPEED,
        },
    };
    Some(Event::Mouse(mouse::Event::WheelScrolled { delta }))
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Fast<'_, Message, Theme, Renderer>
where
    Renderer: iced::advanced::Renderer,
{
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
        let sped_up = sped_up(event);
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            sped_up.as_ref().unwrap_or(event),
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<Fast<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    fn from(fast: Fast<'a, Message, Theme, Renderer>) -> Self {
        Element::new(fast)
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, mouse, sped_up};

    #[test]
    fn scrolls_go_farther_and_other_events_pass_through() {
        let wheel = |delta| Event::Mouse(mouse::Event::WheelScrolled { delta });
        assert_eq!(
            sped_up(&wheel(mouse::ScrollDelta::Lines { x: 0.0, y: -2.0 })),
            Some(wheel(mouse::ScrollDelta::Lines { x: 0.0, y: -2.6 }))
        );
        assert_eq!(
            sped_up(&wheel(mouse::ScrollDelta::Pixels { x: 10.0, y: 0.0 })),
            Some(wheel(mouse::ScrollDelta::Pixels { x: 13.0, y: 0.0 }))
        );
        assert_eq!(sped_up(&Event::Mouse(mouse::Event::CursorLeft)), None);
    }
}
