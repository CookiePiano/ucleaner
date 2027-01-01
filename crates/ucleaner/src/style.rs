//! Colours and widget styles. Only white, black and the greys between them.

#![expect(
    clippy::unreadable_literal,
    reason = "colours are easier to recognise in the usual rrggbb form"
)]

use std::f32::consts::PI;

use iced::gradient::Linear;
use iced::theme::{Mode, Palette};
use iced::widget::{button, container, scrollable, text};
use iced::{Background, Border, Color, Font, Padding, Theme, color, font};

/// The text font, embedded in the app.
pub(crate) const FONTS: [&[u8]; 3] = [
    include_bytes!("../../../assets/fonts/Pretendard-Regular.otf"),
    include_bytes!("../../../assets/fonts/Pretendard-Medium.otf"),
    include_bytes!("../../../assets/fonts/Pretendard-SemiBold.otf"),
];
pub(crate) const REGULAR: Font = Font::with_name("Pretendard");
pub(crate) const MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..REGULAR
};
pub(crate) const BOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..REGULAR
};

/// Whether something is chosen or switched on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Current,
    Other,
}

impl From<bool> for Choice {
    fn from(is_current: bool) -> Self {
        if is_current {
            Self::Current
        } else {
            Self::Other
        }
    }
}

/// How much a text wants to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Loud,
    Quiet,
}

/// What a big button stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Weight {
    /// The button that cleans.
    Main,
    Plain,
}

/// The colours of one theme.
#[derive(Debug)]
struct Colors {
    page: Color,
    card: Color,
    ink: Color,
    muted: Color,
    /// Between rows.
    line: Color,
    /// Plain buttons and the empty part of the progress.
    soft: Color,
    /// Behind a text that can be pressed.
    hover: Color,
    /// Outline of a switch that is off.
    edge: Color,
    /// Light on the upper edge of the main button, then its top and bottom.
    key: [Color; 3],
    key_ink: Color,
    /// Shadow close to the main button, further away, and below the card.
    shadow: [Color; 3],
}

static LIGHT: Colors = Colors {
    page: color!(0xffffff),
    card: color!(0xffffff),
    ink: color!(0x111111),
    muted: color!(0x5a5a5a),
    line: color!(0x000000, 0.1),
    soft: color!(0xe6e6e6),
    hover: color!(0x000000, 0.06),
    edge: color!(0x8a8a8a),
    key: [color!(0x555555), color!(0x2b2b2b), color!(0x111111)],
    key_ink: color!(0xffffff),
    shadow: [
        color!(0x000000, 0.04),
        color!(0x000000, 0.022),
        color!(0x000000, 0.018),
    ],
};

static DARK: Colors = Colors {
    page: color!(0x121212),
    card: color!(0x262626),
    ink: color!(0xffffff),
    muted: color!(0xb8b8b8),
    line: color!(0xffffff, 0.12),
    soft: color!(0x2f2f2f),
    hover: color!(0xffffff, 0.08),
    edge: color!(0x8e8e8e),
    key: [color!(0xffffff), color!(0xffffff), color!(0xe9e9e9)],
    key_ink: color!(0x111111),
    shadow: [
        color!(0x000000, 0.12),
        color!(0x000000, 0.05),
        color!(0x000000, 0.06),
    ],
};

/// Colours that belong to an iced theme.
fn colors(theme: &Theme) -> &'static Colors {
    if theme.extended_palette().is_dark {
        &DARK
    } else {
        &LIGHT
    }
}

/// The theme for light or dark surroundings.
pub(crate) fn theme(mode: Mode) -> Theme {
    let (name, colors) = match mode {
        Mode::Dark => ("UCleaner Dark", &DARK),
        Mode::Light | Mode::None => ("UCleaner Light", &LIGHT),
    };
    Theme::custom(
        name,
        Palette {
            background: colors.page,
            text: colors.ink,
            primary: colors.ink,
            success: colors.ink,
            warning: colors.ink,
            danger: colors.ink,
        },
    )
}

/// The two colours of the progress: the empty and the filled part.
pub(crate) fn progress(theme: &Theme) -> [Color; 2] {
    let colors = colors(theme);
    [colors.soft, colors.ink]
}

fn rounded(radius: f32) -> Border {
    Border::default().rounded(radius)
}

pub(crate) fn tone(tone: Tone) -> impl Fn(&Theme) -> text::Style {
    move |theme| text::Style {
        color: Some(match tone {
            Tone::Loud => colors(theme).ink,
            Tone::Quiet => colors(theme).muted,
        }),
    }
}

pub(crate) fn surface(theme: &Theme) -> container::Style {
    container::background(colors(theme).page)
}

/// A one pixel line between rows.
pub(crate) fn line(theme: &Theme) -> container::Style {
    container::background(colors(theme).line)
}

/// A card that floats above the page.
pub(crate) fn card(theme: &Theme) -> container::Style {
    let colors = colors(theme);
    container::background(colors.card).border(rounded(16.0).color(colors.line).width(1.0))
}

/// Something that throws a shadow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Raised {
    Button,
    Card,
}

impl Raised {
    /// Layers that the shadow is made of.
    pub(crate) const LAYERS: u8 = 10;

    /// How far the shadow reaches on each side.
    pub(crate) const fn reach(self) -> Padding {
        match self {
            Self::Button => Padding {
                top: 2.0,
                right: 8.0,
                bottom: 14.0,
                left: 8.0,
            },
            Self::Card => Padding {
                top: 12.0,
                right: 12.0,
                bottom: 28.0,
                left: 20.0,
            },
        }
    }

    /// One layer of the shadow, counted from the inside.
    pub(crate) fn layer(self, layer: u8) -> impl Fn(&Theme) -> container::Style {
        move |theme| {
            let [near, far, below] = colors(theme).shadow;
            // The shadow gets lighter towards its edge.
            let light = f32::from(Self::LAYERS - layer) / f32::from(Self::LAYERS);
            let (color, radius, step) = match self {
                Self::Button if layer < 2 => (near, 28.0, 0.8),
                Self::Button => (far.scale_alpha(light), 28.0, 0.8),
                Self::Card => (below.scale_alpha(light), 16.0, 1.6),
            };
            container::Style {
                border: rounded(f32::from(layer + 1).mul_add(step, radius)),
                snap: false,
                ..container::background(color)
            }
        }
    }
}

/// Mixes a part of the page into a colour.
fn faded(color: Color, page: Color, part: f32) -> Color {
    let mix = |color: f32, page: f32| (page - color).mul_add(part, color);
    Color {
        r: mix(color.r, page.r),
        g: mix(color.g, page.g),
        b: mix(color.b, page.b),
        a: color.a,
    }
}

/// The one big button of a screen.
pub(crate) fn big_button(weight: Weight) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let colors = colors(theme);
        let part = match status {
            button::Status::Active => 0.0,
            button::Status::Hovered => 0.14,
            button::Status::Pressed | button::Status::Disabled => 0.28,
        };
        let (background, text_color) = match weight {
            Weight::Main => {
                let [light, top, bottom] = colors.key.map(|color| faded(color, colors.page, part));
                let gradient = Linear::new(PI)
                    .add_stop(0.0, light)
                    // One pixel of the height.
                    .add_stop(0.018, light)
                    .add_stop(0.019, top)
                    .add_stop(1.0, bottom);
                (Background::from(gradient), colors.key_ink)
            }
            Weight::Plain => (faded(colors.soft, colors.page, part).into(), colors.ink),
        };
        button::Style {
            background: Some(background),
            text_color,
            border: rounded(28.0),
            ..button::Style::default()
        }
    }
}

/// A text or an icon that can be pressed.
pub(crate) fn text_button(theme: &Theme, status: button::Status) -> button::Style {
    let colors = colors(theme);
    button::Style {
        background: match status {
            button::Status::Active | button::Status::Disabled => None,
            button::Status::Hovered | button::Status::Pressed => Some(colors.hover.into()),
        },
        text_color: match status {
            button::Status::Disabled => colors.muted,
            _ => colors.ink,
        },
        border: rounded(8.0),
        ..button::Style::default()
    }
}

/// A whole row that can be pressed. Its switch shows what that does.
pub(crate) fn row_button(theme: &Theme, _status: button::Status) -> button::Style {
    button::Style {
        text_color: colors(theme).ink,
        ..button::Style::default()
    }
}

/// One of several choices, filled for the current one.
pub(crate) fn choice_button(choice: Choice) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let colors = colors(theme);
        let plain = text_button(theme, status);
        let (background, text_color) = match choice {
            Choice::Current => (Some(colors.ink.into()), colors.page),
            Choice::Other => (plain.background, colors.muted),
        };
        button::Style {
            background,
            text_color,
            border: rounded(18.0),
            ..plain
        }
    }
}

/// The frame of a switch.
pub(crate) fn track(choice: Choice) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let colors = colors(theme);
        match choice {
            Choice::Current => container::background(colors.ink).border(rounded(13.0)),
            Choice::Other => {
                container::Style::default().border(rounded(13.0).color(colors.edge).width(1.5))
            }
        }
    }
}

/// The round part of a switch.
pub(crate) fn knob(choice: Choice) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let colors = colors(theme);
        let color = match choice {
            Choice::Current => colors.page,
            Choice::Other => colors.edge,
        };
        container::background(color).border(rounded(10.0))
    }
}

pub(crate) fn scroll(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let colors = colors(theme);
    let color = match status {
        scrollable::Status::Active { .. } => colors.line,
        scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. } => colors.edge,
    };
    let rail = scrollable::Rail {
        background: None,
        border: rounded(4.0),
        scroller: scrollable::Scroller {
            background: color.into(),
            border: rounded(4.0),
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        ..scrollable::default(theme, status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contrast of two colours as WCAG defines it.
    fn contrast(one: Color, other: Color) -> f32 {
        let [one, other] = [one, other].map(Color::relative_luminance);
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    /// The colour that a half transparent one has on a background.
    fn on(background: Color, color: Color) -> Color {
        Color {
            a: 1.0,
            ..faded(color, background, 1.0 - color.a)
        }
    }

    #[test]
    fn text_should_be_easy_to_read() {
        for colors in [&LIGHT, &DARK] {
            let hovered = [colors.page, colors.card].map(|below| on(below, colors.hover));
            for background in [colors.page, colors.card].into_iter().chain(hovered) {
                for ink in [colors.ink, colors.muted] {
                    let contrast = contrast(ink, background);
                    assert!(contrast >= 4.5, "{ink:?} on {background:?}: {contrast}");
                }
            }
            let buttons = [
                (colors.key[1], colors.key_ink),
                (colors.key[2], colors.key_ink),
                (colors.soft, colors.ink),
            ];
            for (background, ink) in buttons {
                for part in [0.0, 0.14, 0.28] {
                    let background = faded(background, colors.page, part);
                    let contrast = contrast(ink, background);
                    assert!(contrast >= 4.5, "button {background:?}: {contrast}");
                }
            }
        }
    }

    #[test]
    fn switches_should_be_easy_to_see() {
        for colors in [&LIGHT, &DARK] {
            let contrast = contrast(colors.edge, colors.page);
            assert!(contrast >= 3.0, "switch: {contrast}");
        }
    }

    #[test]
    fn there_should_be_no_colour_but_black_and_white() {
        for colors in [&LIGHT, &DARK] {
            let Colors {
                page,
                card,
                ink,
                muted,
                line,
                soft,
                hover,
                edge,
                key,
                key_ink,
                shadow,
            } = *colors;
            let one = [page, card, ink, muted, line, soft, hover, edge, key_ink];
            for color in one.into_iter().chain(key).chain(shadow) {
                let [red, green, blue, _] = color.into_rgba8();
                assert!(red == green && green == blue, "{color:?} is not grey");
            }
        }
    }
}
