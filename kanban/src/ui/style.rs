//! Colors, fonts, sizes and widget styles shared by the pages and dialogs. The colors are
//! libadwaita's dark ones.

use iced::theme::Palette;
use iced::widget::{button, container, text, text_editor, text_input};
use iced::{Background, Border, Color, Font, Shadow, Theme, Vector, font};

use crate::model::Status;

/// libadwaita's dark stylesheet colors.
mod adwaita {
    use iced::Color;

    pub const WINDOW_BG: Color = Color::from_rgb8(0x24, 0x24, 0x24);
    pub const WINDOW_FG: Color = Color::WHITE;
    pub const VIEW_BG: Color = Color::from_rgb8(0x1e, 0x1e, 0x1e);
    pub const HEADERBAR_BG: Color = Color::from_rgb8(0x30, 0x30, 0x30);
    pub const HEADERBAR_SHADE: Color = Color::from_rgba8(0, 0, 0, 0.36);
    pub const CARD_BG: Color = Color::from_rgba8(255, 255, 255, 0.08);
    pub const CARD_SHADE: Color = Color::from_rgba8(0, 0, 0, 0.36);
    pub const DIALOG_BG: Color = Color::from_rgb8(0x38, 0x38, 0x38);
    pub const POPOVER_BG: Color = Color::from_rgb8(0x45, 0x45, 0x45);
    pub const ACCENT_BG: Color = Color::from_rgb8(0x35, 0x84, 0xe4);
    pub const ACCENT: Color = Color::from_rgb8(0x78, 0xae, 0xed);
    pub const DESTRUCTIVE_BG: Color = Color::from_rgb8(0xc0, 0x1c, 0x28);
    pub const DESTRUCTIVE: Color = Color::from_rgb8(0xff, 0x7b, 0x63);
    pub const SUCCESS_BG: Color = Color::from_rgb8(0x26, 0xa2, 0x69);
    pub const WARNING_BG: Color = Color::from_rgb8(0xcd, 0x93, 0x09);
}

/// The accent color for text and lines, such as links.
pub const ACCENT: Color = adwaita::ACCENT;

pub fn theme() -> Theme {
    Theme::custom(
        "Adwaita Dark",
        Palette {
            background: adwaita::WINDOW_BG,
            text: adwaita::WINDOW_FG,
            primary: adwaita::ACCENT_BG,
            success: adwaita::SUCCESS_BG,
            warning: adwaita::WARNING_BG,
            danger: adwaita::DESTRUCTIVE_BG,
        },
    )
}

/// The font of everything but the details editor.
pub const UI_FONT: Font = Font::with_name("Roboto");
/// The font of the details editor.
pub const EDITOR_FONT: Font = Font::with_name("JetBrains Mono");
pub const BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..UI_FONT
};

/// Tighter corners than iced's defaults, for buttons and fields.
pub const RADIUS: f32 = 5.0;
/// Corners of cards, columns and tables.
pub const CARD_RADIUS: f32 = 6.0;
/// Corners of dialogs.
pub const DIALOG_RADIUS: f32 = 8.0;

pub const CAPTION_SIZE: f32 = 12.5;
pub const HEADER_HEIGHT: f32 = 48.0;

/// The window's text color at `alpha`, like libadwaita's `alpha(currentColor, …)`.
fn fg(alpha: f32) -> Color {
    adwaita::WINDOW_FG.scale_alpha(alpha)
}

pub fn dim_text(_theme: &Theme) -> text::Style {
    text::Style {
        color: Some(fg(0.55)),
    }
}

pub fn header_bar(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(adwaita::HEADERBAR_BG.into()),
        shadow: Shadow {
            color: adwaita::HEADERBAR_SHADE,
            offset: Vector::new(0.0, 1.0),
            blur_radius: 0.0,
        },
        ..container::Style::default()
    }
}

/// A board column, highlighted while a ticket is dragged over it.
pub fn board_column(_theme: &Theme, drop_target: bool) -> container::Style {
    let background = if drop_target {
        adwaita::ACCENT_BG.scale_alpha(0.12)
    } else {
        fg(0.04)
    };
    container::Style {
        background: Some(background.into()),
        border: Border::default().rounded(CARD_RADIUS),
        ..container::Style::default()
    }
}

/// Ticket and project cards. `selected` is the card the arrow keys move from.
pub fn card(_theme: &Theme, hovered: bool, selected: bool) -> container::Style {
    let background = if hovered { fg(0.11) } else { adwaita::CARD_BG };
    container::Style {
        background: Some(background.into()),
        text_color: Some(adwaita::WINDOW_FG),
        border: Border {
            color: if selected {
                adwaita::ACCENT.scale_alpha(0.8)
            } else {
                Color::TRANSPARENT
            },
            width: if selected { 2.0 } else { 0.0 },
            radius: CARD_RADIUS.into(),
        },
        shadow: Shadow {
            color: adwaita::CARD_SHADE,
            offset: Vector::new(0.0, 1.0),
            blur_radius: 3.0,
        },
        snap: true,
    }
}

/// The card being dragged, which follows the pointer. Opaque, unlike the cards in place.
pub fn floating_card(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(adwaita::POPOVER_BG.into()),
        ..card(theme, false, false)
    }
}

/// A ticket card while it is being dragged, left behind in its column.
pub fn dragged_card(theme: &Theme) -> container::Style {
    let style = card(theme, false, false);
    container::Style {
        background: style.background.map(|b| b.scale_alpha(0.35)),
        text_color: style.text_color.map(|c| c.scale_alpha(0.35)),
        shadow: Shadow::default(),
        ..style
    }
}

/// The insertion marker shown in the gap above or below the card under the pointer.
pub fn drop_marker(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(adwaita::ACCENT_BG.into()),
        border: Border::default().rounded(2.0),
        ..container::Style::default()
    }
}

pub fn status_colors(status: Status) -> (Color, Color) {
    let dark_text = Color::from_rgba(0.0, 0.0, 0.0, 0.8);
    match status {
        Status::Completed => (adwaita::SUCCESS_BG, Color::WHITE),
        Status::Review => (Color::from_rgb8(0x8f, 0xf0, 0xa4), dark_text),
        Status::InProgress => (adwaita::ACCENT_BG, Color::WHITE),
        Status::Ready => (Color::from_rgb8(0xf6, 0xd3, 0x2d), dark_text),
        Status::Backlog => (Color::from_rgb8(0x77, 0x76, 0x7b), Color::WHITE),
    }
}

pub fn status_pill(status: Status) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let (background, text) = status_colors(status);
        container::Style {
            background: Some(background.into()),
            text_color: Some(text),
            border: Border::default().rounded(999.0),
            ..container::Style::default()
        }
    }
}

pub fn dialog(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(adwaita::DIALOG_BG.into()),
        text_color: Some(adwaita::WINDOW_FG),
        border: Border {
            color: fg(0.08),
            width: 1.0,
            radius: DIALOG_RADIUS.into(),
        },
        shadow: Shadow {
            color: Color::BLACK.scale_alpha(0.5),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 24.0,
        },
        snap: true,
    }
}

pub fn backdrop(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Color::BLACK.scale_alpha(0.5).into()),
        ..container::Style::default()
    }
}

/// Toasts, tooltips and menus.
pub fn toast(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(adwaita::POPOVER_BG.into()),
        text_color: Some(adwaita::WINDOW_FG),
        border: Border::default().rounded(RADIUS),
        shadow: Shadow {
            color: Color::BLACK.scale_alpha(0.4),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 8.0,
        },
        snap: true,
    }
}

/// Fenced code in the preview.
pub fn code_block(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(fg(0.07).into()),
        border: Border::default().rounded(RADIUS),
        ..container::Style::default()
    }
}

/// The bar down the left of a block quote.
pub fn quote_bar(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(fg(0.25).into()),
        ..container::Style::default()
    }
}

/// A table of archived or deleted tickets, or a list of deleted projects.
pub fn table(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(adwaita::CARD_BG.into()),
        border: Border::default().rounded(CARD_RADIUS),
        shadow: Shadow {
            color: adwaita::CARD_SHADE,
            offset: Vector::new(0.0, 1.0),
            blur_radius: 3.0,
        },
        ..container::Style::default()
    }
}

pub fn separator(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(fg(0.1).into()),
        ..container::Style::default()
    }
}

/// A table row, which opens its ticket when clicked.
pub fn table_row(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Some(fg(0.04).into()),
        button::Status::Pressed => Some(fg(0.08).into()),
        _ => None,
    };
    button::Style {
        background,
        text_color: adwaita::WINDOW_FG,
        border: Border::default().rounded(CARD_RADIUS),
        ..button::Style::default()
    }
}

/// A plain card used as a button, such as a project card.
pub fn card_button(theme: &Theme, status: button::Status, selected: bool) -> button::Style {
    let style = card(theme, status == button::Status::Hovered, selected);
    button::Style {
        background: style.background,
        text_color: adwaita::WINDOW_FG,
        border: style.border,
        shadow: style.shadow,
        snap: true,
    }
}

/// A button filled with `background`, lighter while hovered and darker while pressed.
fn filled(background: Color, text_color: Color, status: button::Status) -> button::Style {
    let overlay = match status {
        button::Status::Hovered => Some(Color::WHITE.scale_alpha(0.1)),
        button::Status::Pressed => Some(Color::BLACK.scale_alpha(0.2)),
        _ => None,
    };
    let background = match overlay {
        Some(overlay) => blend(background, overlay),
        None => background,
    };
    let (background, text_color) = if status == button::Status::Disabled {
        (background.scale_alpha(0.5), text_color.scale_alpha(0.5))
    } else {
        (background, text_color)
    };
    button::Style {
        background: Some(background.into()),
        text_color,
        border: Border::default().rounded(RADIUS),
        ..button::Style::default()
    }
}

/// `top` drawn over `bottom`.
fn blend(bottom: Color, top: Color) -> Color {
    let mix = |b: f32, t: f32| b + (t - b) * top.a;
    Color {
        r: mix(bottom.r, top.r),
        g: mix(bottom.g, top.g),
        b: mix(bottom.b, top.b),
        a: bottom.a + (1.0 - bottom.a) * top.a,
    }
}

pub fn suggested(_theme: &Theme, status: button::Status) -> button::Style {
    filled(adwaita::ACCENT_BG, Color::WHITE, status)
}

pub fn destructive(_theme: &Theme, status: button::Status) -> button::Style {
    filled(adwaita::DESTRUCTIVE_BG, Color::WHITE, status)
}

/// Restore buttons, which bring something back rather than create or save it.
pub fn restore(_theme: &Theme, status: button::Status) -> button::Style {
    filled(adwaita::SUCCESS_BG, Color::WHITE, status)
}

/// A button with no background until hovered, as in a header bar.
pub fn flat(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Some(fg(0.07).into()),
        button::Status::Pressed => Some(fg(0.16).into()),
        _ => None,
    };
    let text_color = match status {
        button::Status::Disabled => fg(0.5),
        _ => adwaita::WINDOW_FG,
    };
    button::Style {
        background,
        text_color,
        border: Border::default().rounded(RADIUS),
        ..button::Style::default()
    }
}

/// A flat button whose text is in the destructive color, for options that delete.
pub fn flat_destructive(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        text_color: adwaita::DESTRUCTIVE,
        ..flat(theme, status)
    }
}

/// The round minimize, maximize and close buttons at the end of the title bar.
pub fn window_button(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        border: Border::default().rounded(999),
        ..regular(theme, status)
    }
}

/// The filled shapes drawn on the window buttons.
pub fn window_button_icon(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(adwaita::WINDOW_FG.into()),
        ..container::Style::default()
    }
}

/// The outlined shapes drawn on the window buttons.
pub fn window_button_outline(_theme: &Theme) -> container::Style {
    container::Style {
        border: Border {
            color: adwaita::WINDOW_FG,
            width: 1.5,
            radius: 1.0.into(),
        },
        ..container::Style::default()
    }
}

/// A regular button, with a background of its own.
pub fn regular(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => fg(0.15),
        button::Status::Pressed => fg(0.3),
        _ => fg(0.1),
    };
    let text_color = match status {
        button::Status::Disabled => fg(0.5),
        _ => adwaita::WINDOW_FG,
    };
    button::Style {
        background: Some(background.into()),
        text_color,
        border: Border::default().rounded(RADIUS),
        ..button::Style::default()
    }
}

/// The outline of a focused field.
fn field_border(focused: bool, radius: f32) -> Border {
    Border {
        color: if focused {
            adwaita::ACCENT.scale_alpha(0.5)
        } else {
            Color::TRANSPARENT
        },
        width: 2.0,
        radius: radius.into(),
    }
}

pub fn input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(fg(0.1)),
        border: field_border(focused, RADIUS),
        placeholder: fg(0.5),
        value: adwaita::WINDOW_FG,
        selection: adwaita::ACCENT_BG.scale_alpha(0.5),
        ..text_input::default(theme, status)
    }
}

pub fn editor(_theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let focused = matches!(status, text_editor::Status::Focused { .. });
    text_editor::Style {
        background: Background::Color(adwaita::VIEW_BG),
        border: field_border(focused, CARD_RADIUS),
        placeholder: fg(0.5),
        value: adwaita::WINDOW_FG,
        selection: adwaita::ACCENT_BG.scale_alpha(0.5),
    }
}
