//! How the pointer is drawn over a recording of the screen. The recording
//! itself is without it.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Cursor {
    pub shown: bool,
    /// How many times larger than it was on the screen.
    pub size: f64,
    /// How much its small moves are smoothed away, from 0 to 1. It is where
    /// it really was at every click.
    pub smooth: f64,
    /// Show a ring where it clicks.
    pub clicks: bool,
    /// Leave it out while it rests.
    pub hides: bool,
}

impl Default for Cursor {
    fn default() -> Self {
        Self { shown: true, size: 1.6, smooth: 0.5, clicks: true, hides: false }
    }
}

impl Cursor {
    pub const LEAST: f64 = 1.0;
    pub const MOST: f64 = 4.0;

    pub fn is_usual(&self) -> bool {
        *self == Self::default()
    }

    /// The nearest that is allowed. Expects finite numbers.
    pub fn clamped(self) -> Self {
        Self { size: self.size.clamp(Self::LEAST, Self::MOST), smooth: self.smooth.clamp(0.0, 1.0), ..self }
    }

    pub fn is_finite(&self) -> bool {
        self.size.is_finite() && self.smooth.is_finite()
    }

    pub(super) fn valid(&self) -> bool {
        self.is_finite() && self.clamped() == *self
    }
}

/// Changes to a [`Cursor`]. What is left out stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CursorChange {
    pub shown: Option<bool>,
    pub size: Option<f64>,
    pub smooth: Option<f64>,
    pub clicks: Option<bool>,
    pub hides: Option<bool>,
}

impl CursorChange {
    pub fn of(&self, c: Cursor) -> Cursor {
        Cursor {
            shown: self.shown.unwrap_or(c.shown),
            size: self.size.unwrap_or(c.size),
            smooth: self.smooth.unwrap_or(c.smooth),
            clicks: self.clicks.unwrap_or(c.clicks),
            hides: self.hides.unwrap_or(c.hides),
        }
    }
}
