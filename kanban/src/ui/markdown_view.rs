//! Lays out parsed markdown as widgets for the ticket previews.

use std::borrow::Cow;
use std::ops::Range;

use iced::widget::text::Wrapping;
use iced::widget::{
    checkbox, column, container, rich_text, row, rule, scrollable, space, span, stack, text,
};
use iced::{Color, Element, Fill, Font, Padding, font};

use super::Message;
use super::style;
use crate::markdown::{Block, Inline, ListItem, Span};

/// The message for a task's checkbox being clicked, with its marker range and new state.
/// `None` shows the checkboxes without letting them be clicked.
pub type OnTaskToggled = Option<fn(Range<usize>, bool) -> Message>;

pub const TEXT_SIZE: f32 = 16.0;
const LINE_HEIGHT: f32 = 1.3;
/// Vertical space (px) above a block, by what precedes it.
const GAP_AFTER_HEADING: f32 = 4.0;
const GAP_BEFORE_HEADING: f32 = 18.0;
const GAP_BETWEEN_BLOCKS: f32 = 10.0;
const GAP_BETWEEN_ITEMS: f32 = 4.0;
/// Space between a list marker and the item text.
const GUTTER_SPACING: f32 = 8.0;
/// Width of one digit of a list number.
const DIGIT_WIDTH: f32 = 9.5;
const CHECKBOX_SIZE: f32 = 15.0;
/// Width of a tab in the rendered text, in spaces.
const TAB: &str = "    ";

const MUTED_COLOR: Color = Color::from_rgb(0.5, 0.5, 0.5);
/// Behind inline code; translucent so it suits light and dark themes alike.
const CODE_BACKGROUND: Color = Color::from_rgba(0.5, 0.5, 0.5, 0.2);

pub fn view(blocks: &[Block], on_task_toggled: OnTaskToggled) -> Element<'_, Message> {
    blocks_view(blocks, on_task_toggled)
}

fn blocks_view(blocks: &[Block], on_task_toggled: OnTaskToggled) -> Element<'_, Message> {
    let mut content = column![].width(Fill);
    let mut previous: Option<&Block> = None;
    for block in blocks {
        let gap = match (previous, block) {
            // After a space, the space already stands in for the gap.
            (None | Some(Block::Space(_)), _) => 0.0,
            (Some(Block::Heading(..)), _) => GAP_AFTER_HEADING,
            (Some(_), Block::Heading(..)) => GAP_BEFORE_HEADING,
            _ => GAP_BETWEEN_BLOCKS,
        };
        if gap > 0.0 {
            content = content.push(space().height(gap));
        }
        content = content.push(block_view(block, on_task_toggled));
        previous = Some(block);
    }
    content.into()
}

fn block_view(block: &Block, on_task_toggled: OnTaskToggled) -> Element<'_, Message> {
    match block {
        Block::Paragraph(inline) => inline_text(inline, TEXT_SIZE, false),
        Block::Heading(level, inline) => {
            let size = match level {
                1 => 26.0,
                2 => 22.0,
                3 => 19.0,
                _ => TEXT_SIZE,
            };
            inline_text(inline, size, true)
        }
        Block::Code { lang, code } => {
            let mut content = column![].spacing(4);
            if let Some(lang) = lang {
                content = content.push(text(lang).size(style::CAPTION_SIZE).style(style::dim_text));
            }
            content = content.push(
                text(detab(code))
                    .font(Font::MONOSPACE)
                    .size(TEXT_SIZE - 1.5)
                    .line_height(LINE_HEIGHT),
            );
            container(content)
                .padding([8, 10])
                .width(Fill)
                .style(style::code_block)
                .into()
        }
        Block::Quote { kind, blocks } => {
            let mut content = column![];
            if let Some(kind) = kind {
                content = content.push(text(*kind).font(style::BOLD).size(TEXT_SIZE));
                content = content.push(space().height(4));
            }
            content = content.push(blocks_view(blocks, on_task_toggled));
            // The bar is a layer over the content, so it takes the content's height.
            stack![
                container(content)
                    .padding(Padding::ZERO.left(15))
                    .width(Fill),
                container(space().width(3).height(Fill)).style(style::quote_bar),
            ]
            .into()
        }
        Block::List { start, items } => list(*start, items, on_task_toggled),
        Block::Table(inline) => scrollable(table_text(inline))
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(6).scroller_width(6),
            ))
            .width(Fill)
            .into(),
        Block::Rule => rule::horizontal(1).into(),
        // Empty lines of text, so the space matches the text's line height.
        Block::Space(lines) => {
            #[expect(clippy::cast_precision_loss, reason = "a handful of lines")]
            let height = *lines as f32 * TEXT_SIZE * LINE_HEIGHT;
            space().height(height).into()
        }
    }
}

/// `text` with tabs widened to `TAB`, as the text renderer's tabs are too narrow.
fn detab(text: &str) -> Cow<'_, str> {
    if text.contains('\t') {
        Cow::Owned(text.replace('\t', TAB))
    } else {
        Cow::Borrowed(text)
    }
}

fn inline_text(inline: &Inline, size: f32, bold: bool) -> Element<'_, Message> {
    let spans: Vec<_> = inline.iter().map(|s| styled_span(s, size, bold)).collect();
    rich_text(spans)
        .size(size)
        .line_height(LINE_HEIGHT)
        .width(Fill)
        .on_link_click(Message::OpenLink)
        .into()
}

/// A table's text, unwrapped so its columns stay aligned, with lines close enough for its
/// borders to join up.
fn table_text(inline: &Inline) -> Element<'_, Message> {
    let size = TEXT_SIZE - 1.0;
    let spans: Vec<_> = inline.iter().map(|s| styled_span(s, size, false)).collect();
    rich_text(spans)
        .size(size)
        .line_height(1.15)
        .wrapping(Wrapping::None)
        .on_link_click(Message::OpenLink)
        .into()
}

fn styled_span(s: &Span, size: f32, bold: bool) -> iced::widget::text::Span<'_, String> {
    let style = s.style;
    let font = Font {
        family: if style.code || style.monospace {
            font::Family::Monospace
        } else {
            style::UI_FONT.family
        },
        weight: if style.bold || bold {
            font::Weight::Bold
        } else {
            font::Weight::Normal
        },
        style: if style.italic {
            font::Style::Italic
        } else {
            font::Style::Normal
        },
        ..style::UI_FONT
    };
    let size = if style.small {
        size * 0.75
    } else if style.code {
        size * 0.9
    } else {
        size
    };
    let color = if s.link.is_some() {
        Some(style::ACCENT)
    } else if style.muted {
        Some(MUTED_COLOR)
    } else {
        None
    };
    let mut result = span(detab(&s.text))
        .font(font)
        .size(size)
        .color_maybe(color)
        .strikethrough(style.strikethrough)
        .underline(s.link.is_some())
        .link_maybe(s.link.clone());
    if style.code {
        result = result
            .background(CODE_BACKGROUND)
            .border(iced::Border::default().rounded(4))
            .padding([0, 3]);
    }
    result
}

/// Each item is a fixed-width marker column next to the item's blocks, so wrapped and
/// continuation lines align with the first line of text.
fn list(
    start: Option<u64>,
    items: &[ListItem],
    on_task_toggled: OnTaskToggled,
) -> Element<'_, Message> {
    // Wide enough for the longest number plus its dot, so the dots line up.
    let gutter_chars = match start {
        Some(first) => {
            (first + items.len().saturating_sub(1) as u64)
                .to_string()
                .len()
                + 1
        }
        None => 1,
    }
    .max(2);
    let has_tasks = items.iter().any(|item| item.task.is_some());
    #[expect(clippy::cast_precision_loss, reason = "a few digits")]
    let gutter_width =
        (gutter_chars as f32 * DIGIT_WIDTH).max(if has_tasks { CHECKBOX_SIZE + 4.0 } else { 0.0 });
    // Puts a checkbox in the middle of the item's first line of text.
    let checkbox_offset = ((TEXT_SIZE * LINE_HEIGHT - CHECKBOX_SIZE) / 2.0).max(0.0);

    let mut list = column![].spacing(GAP_BETWEEN_ITEMS).width(Fill);
    for (index, item) in items.iter().enumerate() {
        let gutter: Element<'_, Message> = match (&item.task, start) {
            (Some(task), _) => {
                let marker = task.marker.clone();
                let check = checkbox(task.checked)
                    .size(CHECKBOX_SIZE)
                    .spacing(0)
                    .on_toggle_maybe(
                        on_task_toggled
                            .map(|on_toggle| move |checked| on_toggle(marker.clone(), checked)),
                    )
                    .style(|theme, status| {
                        // Not dimmed when it can't be clicked, as it still shows the state.
                        let status = match status {
                            checkbox::Status::Disabled { is_checked } => {
                                checkbox::Status::Active { is_checked }
                            }
                            status => status,
                        };
                        checkbox::primary(theme, status)
                    });
                container(check)
                    .padding(Padding::ZERO.top(checkbox_offset))
                    .align_right(gutter_width)
                    .into()
            }
            (None, Some(first)) => marker(format!("{}.", first + index as u64), gutter_width),
            (None, None) => marker("•".to_owned(), gutter_width),
        };
        list = list
            .push(row![gutter, blocks_view(&item.blocks, on_task_toggled)].spacing(GUTTER_SPACING));
    }
    list.into()
}

fn marker(marker: String, width: f32) -> Element<'static, Message> {
    container(
        text(marker)
            .size(TEXT_SIZE)
            .line_height(LINE_HEIGHT)
            .style(style::dim_text),
    )
    .align_right(width)
    .into()
}
