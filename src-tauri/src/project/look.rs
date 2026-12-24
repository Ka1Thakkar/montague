//! How cards look: a style, and its font, colours and corners, which can
//! each be changed. The project has one that all its cards share, and a card
//! can have its own instead. It is part of the video, so it doesn't follow
//! the app's theme.

use serde::{Deserialize, Serialize};

use super::title::Color;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CardStyle {
    /// Light words on a dark, slightly see-through panel.
    #[default]
    Clean,
    /// Dark words on a light panel, in a font with serifs.
    Paper,
    /// Heavy dark words on a panel in the accent colour, with square
    /// corners.
    Bold,
    /// Words straight on the picture, with no panel.
    Plain,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardLook {
    pub style: CardStyle,
    /// The font family, or empty for the style's own. One this computer
    /// doesn't have is drawn in another.
    #[serde(default)]
    pub font: String,
    /// What stands out: a heading, a ring. The panel, when bold.
    pub accent: Color,
    /// The words.
    pub ink: Color,
    /// Behind them. A bold card's is the accent colour, and a plain one only
    /// has one where it covers the whole frame.
    pub panel: Color,
    /// How round a panel's corners are, as a part of the frame's shorter
    /// side.
    pub corner: f64,
}

impl Default for CardLook {
    fn default() -> Self {
        CardStyle::Clean.look()
    }
}

impl CardStyle {
    /// The style as it is before anything is changed.
    pub fn look(self) -> CardLook {
        const YELLOW: Color = Color::new(0xff, 0xc8, 0x57, 255);
        let (accent, ink, panel, corner) = match self {
            Self::Clean => (YELLOW, Color::WHITE, Color::new(0x15, 0x18, 0x1e, 0xe6), 0.016),
            Self::Paper => (Color::new(0xa8, 0x40, 0x1f, 255), Color::new(0x2b, 0x21, 0x18, 255), Color::new(0xf6, 0xed, 0xdc, 255), 0.006),
            Self::Bold => (YELLOW, Color::new(0x14, 0x11, 0x0a, 255), YELLOW, 0.0),
            Self::Plain => (YELLOW, Color::WHITE, Color::new(0x11, 0x14, 0x18, 255), 0.0),
        };
        CardLook { style: self, font: String::new(), accent, ink, panel, corner }
    }
}

impl CardLook {
    /// The roundest corners there can be.
    pub const ROUNDEST: f64 = 0.1;
    const LONGEST_FONT: usize = 200;

    /// The nearest look that is allowed. Expects a finite corner.
    pub fn clamped(self) -> Self {
        let font = self.font.chars().take(Self::LONGEST_FONT).collect();
        Self { font, corner: self.corner.clamp(0.0, Self::ROUNDEST), ..self }
    }

    pub(super) fn valid(&self) -> bool {
        (0.0..=Self::ROUNDEST).contains(&self.corner) && self.font.chars().count() <= Self::LONGEST_FONT
    }
}

/// Changes to a [`CardLook`]. What is left out stays as it is, but for a new
/// style, which starts over as that style is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CardLookChange {
    pub style: Option<CardStyle>,
    pub font: Option<String>,
    pub accent: Option<Color>,
    pub ink: Option<Color>,
    pub panel: Option<Color>,
    pub corner: Option<f64>,
}

impl CardLookChange {
    pub fn of(&self, look: &CardLook) -> CardLook {
        let look = self.style.map_or_else(|| look.clone(), CardStyle::look);
        CardLook {
            style: look.style,
            font: self.font.clone().unwrap_or(look.font),
            accent: self.accent.unwrap_or(look.accent),
            ink: self.ink.unwrap_or(look.ink),
            panel: self.panel.unwrap_or(look.panel),
            corner: self.corner.unwrap_or(look.corner),
        }
    }

    /// Whether `other` changes the same things, to whatever values.
    pub fn same_fields(&self, other: &Self) -> bool {
        let given = |c: &Self| [c.style.is_some(), c.font.is_some(), c.accent.is_some(), c.ink.is_some(), c.panel.is_some(), c.corner.is_some()];
        given(self) == given(other)
    }
}
