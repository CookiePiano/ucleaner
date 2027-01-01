//! Icons from Lucide, embedded as a small font.

use iced::Font;
use iced::widget::{Text, text};

/// The font file with exactly the icons listed below.
pub(crate) const FONT: &[u8] = include_bytes!("../../../assets/fonts/UCleanerIcons.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Icon {
    Back,
    Settings,
}

impl Icon {
    const fn code(self) -> char {
        match self {
            Self::Back => '\u{e048}',
            Self::Settings => '\u{e245}',
        }
    }

    pub(crate) fn view<'a>(self, size: f32) -> Text<'a> {
        text(self.code())
            .font(Font::with_name("UCleanerIcons"))
            .size(size)
            .line_height(1.0)
            .shaping(text::Shaping::Basic)
    }
}
