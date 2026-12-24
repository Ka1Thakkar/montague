//! A clip's colour: its light, contrast and warmth, and a LUT.

use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

use super::keys::Prop;

/// How a clip's colours are changed. Everything at 0, and no LUT, is as shot.
/// The LUT comes first, so the rest is judged on the picture it makes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Grade {
    /// Stops brighter, or darker.
    pub exposure: f64,
    /// The rest go from -1 to 1.
    pub contrast: f64,
    /// The bright parts and the dark parts, brighter or darker.
    pub highlights: f64,
    pub shadows: f64,
    /// Warmer, or cooler.
    pub temperature: f64,
    /// More magenta, or more green.
    pub tint: f64,
    /// -1 is grey, and 1 twice as colourful.
    pub saturation: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lut: Option<Lut>,
}

/// A table of colours, from a `.cube` file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lut {
    pub path: PathBuf,
    /// How much of it there is, from 0 to 1.
    #[serde(default = "all")]
    pub amount: f64,
}

fn all() -> f64 {
    1.0
}

impl Grade {
    pub const MOST_STOPS: f64 = 5.0;

    fn values(&self) -> [f64; 8] {
        let lut = self.lut.as_ref().map_or(0.0, |l| l.amount);
        [self.exposure, self.contrast, self.highlights, self.shadows, self.temperature, self.tint, self.saturation, lut]
    }

    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }

    /// Whether it changes the picture before any LUT.
    pub fn adjusts(&self) -> bool {
        self.values()[..7].iter().any(|v| *v != 0.0)
    }

    pub fn is_finite(&self) -> bool {
        self.values().iter().all(|v| v.is_finite())
    }

    /// The nearest grade that is allowed. Expects finite numbers.
    pub fn clamped(self) -> Self {
        let part = |v: f64| v.clamp(-1.0, 1.0);
        Self {
            exposure: self.exposure.clamp(-Self::MOST_STOPS, Self::MOST_STOPS),
            contrast: part(self.contrast),
            highlights: part(self.highlights),
            shadows: part(self.shadows),
            temperature: part(self.temperature),
            tint: part(self.tint),
            saturation: part(self.saturation),
            lut: self.lut.map(|l| Lut { amount: l.amount.clamp(0.0, 1.0), ..l }),
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.is_finite() && self.clone().clamped() == *self
    }
}

/// Changes to a [`Grade`], in its units.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GradeChange {
    pub exposure: Option<f64>,
    pub contrast: Option<f64>,
    pub highlights: Option<f64>,
    pub shadows: Option<f64>,
    pub temperature: Option<f64>,
    pub tint: Option<f64>,
    pub saturation: Option<f64>,
    /// `Some(None)`, or null, takes it off.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub lut: Option<Option<Lut>>,
}

/// Tells null from left out.
fn given<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<Lut>>, D::Error> {
    Option::deserialize(d).map(Some)
}

impl GradeChange {
    /// What it changes, the LUT aside.
    pub(super) fn values(&self) -> Vec<(Prop, f64)> {
        let all = [self.exposure, self.contrast, self.highlights, self.shadows, self.temperature, self.tint, self.saturation];
        Prop::COLOUR.into_iter().zip(all).filter_map(|(p, v)| Some((p, v?))).collect()
    }

    pub fn of(&self, g: Grade) -> Grade {
        Grade {
            exposure: self.exposure.unwrap_or(g.exposure),
            contrast: self.contrast.unwrap_or(g.contrast),
            highlights: self.highlights.unwrap_or(g.highlights),
            shadows: self.shadows.unwrap_or(g.shadows),
            temperature: self.temperature.unwrap_or(g.temperature),
            tint: self.tint.unwrap_or(g.tint),
            saturation: self.saturation.unwrap_or(g.saturation),
            lut: self.lut.clone().unwrap_or(g.lut),
        }
    }
}
