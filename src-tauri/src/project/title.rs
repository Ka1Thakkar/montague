//! Titles: words drawn over the picture, such as a title card, a name or a
//! caption. A title is a clip of its own with no media behind it. Sizes are
//! parts of the frame, so a title looks the same at any resolution.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::model::Placement;

/// A colour and how solid it is, written `#rrggbb` or `#rrggbbaa`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const WHITE: Self = Self::new(255, 255, 255, 255);
    pub const BLACK: Self = Self::new(0, 0, 0, 255);
    pub const NONE: Self = Self::new(0, 0, 0, 0);

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Color { r, g, b, a } = self;
        write!(f, "#{r:02x}{g:02x}{b:02x}")?;
        if *a == 255 { Ok(()) } else { write!(f, "{a:02x}") }
    }
}

impl From<Color> for String {
    fn from(c: Color) -> String {
        c.to_string()
    }
}

impl FromStr for Color {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let bad = || format!("\"{text}\" isn't a colour; write it like #ff8800, or #ff880080 for half see-through");
        let hex = text.trim().strip_prefix('#').ok_or_else(bad)?;
        if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let part = |i: usize| hex.get(i..i + 2).map_or(Ok(255), |p| u8::from_str_radix(p, 16)).map_err(|_| bad());
        Ok(Self { r: part(0)?, g: part(2)?, b: part(4)?, a: part(6)? })
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

/// What a title says and how it looks. Where it goes is its clip's
/// [`Placement`], which moves the middle of its box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Title {
    pub text: String,
    /// A smaller second line, such as what the person named does. Not drawn
    /// when empty.
    pub detail: String,
    /// The font family, or empty for the system's own. One this computer
    /// doesn't have falls back to that too.
    pub font: String,
    /// How big the letters are, as a part of the frame's shorter side.
    pub size: f64,
    /// 100 to 900, where 400 is regular and 700 bold.
    pub weight: u16,
    pub italic: bool,
    pub color: Color,
    pub align: Align,
    /// From one line to the next, in letter sizes.
    pub line_height: f64,
    /// How wide its box is, as a part of the frame's width. Longer lines
    /// wrap.
    pub width: f64,
    /// Drawn behind the words.
    pub background: Color,
    /// The background covers the whole frame rather than just the words.
    pub fill: bool,
    pub outline: Color,
    /// In letter sizes; 0 for none.
    pub outline_width: f64,
    /// How strong the soft shadow behind the words is, from 0 to 1.
    pub shadow: f64,
}

impl Default for Title {
    fn default() -> Self {
        Self {
            text: String::new(),
            detail: String::new(),
            font: String::new(),
            size: 0.11,
            weight: 700,
            italic: false,
            color: Color::WHITE,
            align: Align::Center,
            line_height: 1.15,
            width: 0.9,
            background: Color::NONE,
            fill: false,
            outline: Color::BLACK,
            outline_width: 0.0,
            shadow: 0.0,
        }
    }
}

impl Title {
    /// The most characters each of its two texts can have.
    pub const LONGEST: usize = 2000;

    /// The nearest title that is allowed. Expects finite numbers.
    pub fn clamped(self) -> Self {
        let short = |s: String, most: usize| match s.char_indices().nth(most) {
            Some((end, _)) => s[..end].to_string(),
            None => s,
        };
        Self {
            text: short(self.text, Self::LONGEST),
            detail: short(self.detail, Self::LONGEST),
            font: short(self.font, 200),
            size: self.size.clamp(0.01, 1.0),
            weight: self.weight.clamp(100, 900),
            line_height: self.line_height.clamp(0.7, 3.0),
            width: self.width.clamp(0.05, 1.0),
            outline_width: self.outline_width.clamp(0.0, 0.3),
            shadow: self.shadow.clamp(0.0, 1.0),
            ..self
        }
    }

    pub fn is_finite(&self) -> bool {
        [self.size, self.line_height, self.width, self.outline_width, self.shadow].iter().all(|v| v.is_finite())
    }

    pub(super) fn valid(&self) -> bool {
        self.is_finite() && self.clone().clamped() == *self
    }

    /// Whether it leaves nothing of what is below it to see, when it is
    /// placed to fill the frame.
    pub fn solid(&self) -> bool {
        self.fill && self.background.a == 255
    }

    /// Its first line, for showing in a list or on its clip.
    pub fn name(&self) -> &str {
        self.text.lines().chain(self.detail.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("Title")
    }
}

/// Changes to a [`Title`]. What is left out stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TitleChange {
    pub text: Option<String>,
    pub detail: Option<String>,
    pub font: Option<String>,
    pub size: Option<f64>,
    pub weight: Option<u16>,
    pub italic: Option<bool>,
    pub color: Option<Color>,
    pub align: Option<Align>,
    pub line_height: Option<f64>,
    pub width: Option<f64>,
    pub background: Option<Color>,
    pub fill: Option<bool>,
    pub outline: Option<Color>,
    pub outline_width: Option<f64>,
    pub shadow: Option<f64>,
}

impl TitleChange {
    pub fn of(&self, t: Title) -> Title {
        Title {
            text: self.text.clone().unwrap_or(t.text),
            detail: self.detail.clone().unwrap_or(t.detail),
            font: self.font.clone().unwrap_or(t.font),
            size: self.size.unwrap_or(t.size),
            weight: self.weight.unwrap_or(t.weight),
            italic: self.italic.unwrap_or(t.italic),
            color: self.color.unwrap_or(t.color),
            align: self.align.unwrap_or(t.align),
            line_height: self.line_height.unwrap_or(t.line_height),
            width: self.width.unwrap_or(t.width),
            background: self.background.unwrap_or(t.background),
            fill: self.fill.unwrap_or(t.fill),
            outline: self.outline.unwrap_or(t.outline),
            outline_width: self.outline_width.unwrap_or(t.outline_width),
            shadow: self.shadow.unwrap_or(t.shadow),
        }
    }

    /// Whether `other` changes the same things, to whatever values.
    pub fn same_fields(&self, other: &TitleChange) -> bool {
        let given = |c: &TitleChange| {
            [
                c.text.is_some(),
                c.detail.is_some(),
                c.font.is_some(),
                c.size.is_some(),
                c.weight.is_some(),
                c.italic.is_some(),
                c.color.is_some(),
                c.align.is_some(),
                c.line_height.is_some(),
                c.width.is_some(),
                c.background.is_some(),
                c.fill.is_some(),
                c.outline.is_some(),
                c.outline_width.is_some(),
                c.shadow.is_some(),
            ]
        };
        given(self) == given(other)
    }
}

/// What a new title starts as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TitleStyle {
    /// Large words over the picture.
    #[default]
    Title,
    /// Words on a plain background that covers the picture.
    Card,
    /// A name, and who they are, low on the left.
    LowerThird,
    /// A line of text along the bottom.
    Caption,
}

impl TitleStyle {
    pub fn title(self) -> (Title, Placement) {
        let see_through = Color::new(0, 0, 0, 0xa6);
        let middle = Placement::default();
        match self {
            Self::Title => (Title { text: "Title".into(), shadow: 0.6, ..Default::default() }, middle),
            Self::Card => (
                Title { text: "Title".into(), size: 0.1, width: 0.8, background: Color::new(0x12, 0x12, 0x16, 255), fill: true, ..Default::default() },
                middle,
            ),
            Self::LowerThird => (
                Title {
                    text: "Name".into(),
                    detail: "What they do".into(),
                    size: 0.055,
                    align: Align::Left,
                    width: 0.4,
                    background: see_through,
                    ..Default::default()
                },
                // Its left edge a twentieth of the frame in.
                Placement { x: -0.25, y: 0.33, ..middle },
            ),
            Self::Caption => (
                Title { text: "Caption".into(), size: 0.05, weight: 600, width: 0.8, background: see_through, ..Default::default() },
                Placement { y: 0.39, ..middle },
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_read_and_write_as_hex() {
        assert_eq!("#ff8800".parse(), Ok(Color::new(255, 136, 0, 255)));
        assert_eq!("#FF880080".parse(), Ok(Color::new(255, 136, 0, 128)));
        assert_eq!(Color::new(255, 136, 0, 255).to_string(), "#ff8800");
        assert_eq!(Color::NONE.to_string(), "#00000000");
        for bad in ["ff8800", "#ff88", "#ff88000", "#gg8800", "#ééé", "red", ""] {
            assert!(bad.parse::<Color>().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_title_is_named_by_its_first_line_with_something_on_it() {
        let named = |text: &str, detail: &str| Title { text: text.into(), detail: detail.into(), ..Default::default() }.name().to_string();
        assert_eq!(named("\n  Hello there \nmore", ""), "Hello there");
        assert_eq!(named(" ", "Below"), "Below");
        assert_eq!(named("", ""), "Title");
    }

    #[test]
    fn clamping_cuts_text_between_characters() {
        let long = Title { text: "é".repeat(Title::LONGEST + 5), size: 9.0, ..Default::default() }.clamped();
        assert_eq!(long.text.chars().count(), Title::LONGEST);
        assert_eq!(long.size, 1.0);
        assert!(long.valid());
        assert!(TitleStyle::LowerThird.title().0.valid());
    }
}
