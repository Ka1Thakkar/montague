//! Scenes: animated drawings built from layers of text, shapes and pictures,
//! for what no card fits, such as a diagram or a date counting back. A scene
//! is a clip of its own with no media behind it, like a card.
//!
//! Everything is placed on a canvas whose shorter side is [`SHORT`] units,
//! with 0, 0 in its middle, x going right and y down. So a wide frame of
//! 16:9 goes from about -889 to 889 across and from -500 to 500 down.

use std::collections::{BTreeMap, HashMap, HashSet};

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use vello_cpu::kurbo::{BezPath, Shape};

use super::card::Motion;
use super::keys::Ease;
use super::look::CardLook;
use super::model::MediaId;
use super::title::{Align, Color};

/// The frame's shorter side, in a scene's units.
pub const SHORT: f64 = 1000.0;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scene {
    /// What it is, for the timeline.
    pub name: String,
    /// What covers the whole frame behind it. Without one, it is drawn over
    /// the footage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<Paint>,
    /// How it fades in and out as a whole.
    #[serde(default)]
    pub motion: Motion,
    /// The first is at the back.
    pub layers: Vec<SceneLayer>,
}

/// A colour: one of the project's look, which changes with it, or its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Paint {
    Accent,
    Ink,
    Panel,
    Own(Color),
}

impl From<Paint> for String {
    fn from(p: Paint) -> String {
        match p {
            Paint::Accent => "accent".into(),
            Paint::Ink => "ink".into(),
            Paint::Panel => "panel".into(),
            Paint::Own(c) => c.to_string(),
        }
    }
}

impl TryFrom<String> for Paint {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        match text.as_str() {
            "accent" => Ok(Self::Accent),
            "ink" => Ok(Self::Ink),
            "panel" => Ok(Self::Panel),
            own => own.parse().map(Self::Own).map_err(|e| format!("{e}, or use accent, ink or panel, the colours of the project's look")),
        }
    }
}

impl JsonSchema for Paint {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Paint".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "accent, ink or panel for the colours of the project's look, or a colour of its own as #rrggbb, or #rrggbbaa to be see-through",
        })
    }
}

impl Paint {
    pub fn color(self, look: &CardLook) -> Color {
        match self {
            Self::Accent => look.accent,
            Self::Ink => look.ink,
            Self::Panel => look.panel,
            Self::Own(c) => c,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LayerKind {
    Text,
    Rectangle,
    Ellipse,
    /// Lines and curves.
    Path,
    /// A still image of the project's.
    Picture,
    /// Moves, turns, sizes and fades the layers inside it together.
    Group,
}

/// What of a layer can change as the scene plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LayerProp {
    X,
    Y,
    Scale,
    Rotation,
    Opacity,
    Width,
    Height,
    Drawn,
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerKey {
    /// Seconds from the scene's start.
    pub at: f64,
    pub value: f64,
    /// How it goes on from here to the next.
    #[serde(default)]
    pub ease: Ease,
}

/// One thing drawn in a scene. Units: the frame's shorter side is 1000, and
/// 0, 0 is its middle, x right and y down.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SceneLayer {
    /// What the user sees it called, and how it is referred to. No two the
    /// same.
    pub name: String,
    pub kind: LayerKind,
    /// The group it is in, by name, which has to come before it. Its place
    /// is then from the middle of that group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Where its middle is; for a path, where that's own 0, 0 is. Text
    /// aligned left starts here instead, and aligned right ends here.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub x: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub y: f64,
    /// Times its size.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub scale: f64,
    /// Degrees, clockwise.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f64,
    /// 0 to 1.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub opacity: f64,
    /// For a rectangle, an ellipse or a picture. A picture given only one of
    /// width and height keeps its shape; given both, it fills them and the
    /// rest is cropped. For text, how wide it can get before it wraps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// How round a rectangle's or a picture's corners are.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub corner: f64,
    /// What text says. {n} in it is `number` as a whole number, and {n,} the
    /// same with commas, for one that counts.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// How large its letters are: 40 is about the smallest that reads well,
    /// and 120 is a large heading.
    #[serde(default = "letters", skip_serializing_if = "is_letters")]
    pub size: f64,
    /// 100 to 900.
    #[serde(default = "weight", skip_serializing_if = "is_weight")]
    pub weight: u16,
    #[serde(default, skip_serializing_if = "is_centre")]
    #[schemars(with = "AlignName")]
    pub align: Align,
    /// A path's lines and curves, as in an SVG path's `d`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// An arrowhead where the path ends.
    #[serde(default, skip_serializing_if = "is_false")]
    pub arrow: bool,
    /// A picture's media id: a still image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<u64>")]
    pub media: Option<MediaId>,
    /// The colour inside. Text without one is in the look's ink.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Paint>,
    /// The colour of the line round it, or of a path's line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Paint>,
    /// How thick that line is.
    #[serde(default = "line", skip_serializing_if = "is_line")]
    pub line: f64,
    /// How much of that line there is, from its start: 0 to 1. From 0 to 1,
    /// it draws itself.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub drawn: f64,
    /// What {n} in its text says.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub number: f64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// What changes as the scene plays, each a list of values with their
    /// times, in order: x, y, scale, rotation, opacity, width, height, drawn
    /// or number. It holds the first value before its time and the last one
    /// after, and its own value above counts for nothing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<LayerProp, Vec<LayerKey>>,
}

/// For the schema: [`Align`] as it is written.
#[derive(JsonSchema)]
#[schemars(rename_all = "camelCase")]
#[allow(dead_code)]
enum AlignName {
    Left,
    Center,
    Right,
}

fn one() -> f64 {
    1.0
}
fn letters() -> f64 {
    60.0
}
fn weight() -> u16 {
    600
}
fn line() -> f64 {
    6.0
}
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}
fn is_one(v: &f64) -> bool {
    *v == 1.0
}
fn is_letters(v: &f64) -> bool {
    *v == letters()
}
fn is_weight(v: &u16) -> bool {
    *v == weight()
}
fn is_line(v: &f64) -> bool {
    *v == line()
}
fn is_false(v: &bool) -> bool {
    !v
}
fn is_centre(v: &Align) -> bool {
    *v == Align::Center
}

/// A layer's values at some moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Posed {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub rotation: f64,
    pub opacity: f64,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub drawn: f64,
    pub number: f64,
}

impl LayerProp {
    /// The least and most it can be.
    fn range(self) -> (f64, f64) {
        match self {
            Self::X | Self::Y => (-10_000.0, 10_000.0),
            Self::Scale => (0.0, 100.0),
            Self::Rotation => (-36_000.0, 36_000.0),
            Self::Opacity | Self::Drawn => (0.0, 1.0),
            Self::Width | Self::Height => (0.0, 10_000.0),
            Self::Number => (-1e12, 1e12),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Scale => "scale",
            Self::Rotation => "rotation",
            Self::Opacity => "opacity",
            Self::Width => "width",
            Self::Height => "height",
            Self::Drawn => "drawn",
            Self::Number => "number",
        }
    }
}

impl SceneLayer {
    /// Its values `at` seconds after the scene's start.
    pub fn posed(&self, at: f64) -> Posed {
        let value = |prop: LayerProp| {
            let keys = self.keys.get(&prop)?;
            let next = keys.partition_point(|k| k.at <= at);
            let Some(from) = next.checked_sub(1).map(|i| keys[i]) else { return keys.first().map(|k| k.value) };
            let Some(to) = keys.get(next) else { return Some(from.value) };
            Some(from.value + (to.value - from.value) * from.ease.at((at - from.at) / (to.at - from.at)))
        };
        Posed {
            x: value(LayerProp::X).unwrap_or(self.x),
            y: value(LayerProp::Y).unwrap_or(self.y),
            scale: value(LayerProp::Scale).unwrap_or(self.scale),
            rotation: value(LayerProp::Rotation).unwrap_or(self.rotation),
            opacity: value(LayerProp::Opacity).unwrap_or(self.opacity),
            width: value(LayerProp::Width).or(self.width),
            height: value(LayerProp::Height).or(self.height),
            drawn: value(LayerProp::Drawn).unwrap_or(self.drawn),
            number: value(LayerProp::Number).unwrap_or(self.number),
        }
    }

    /// The largest `prop` gets.
    pub fn most(&self, prop: LayerProp, own: f64) -> f64 {
        self.keys.get(&prop).map_or(own, |keys| keys.iter().map(|k| k.value).fold(0.0, f64::max))
    }

    fn check(&self) -> Result<(), String> {
        use LayerKind::*;
        let own = [
            (LayerProp::X, Some(self.x)),
            (LayerProp::Y, Some(self.y)),
            (LayerProp::Scale, Some(self.scale)),
            (LayerProp::Rotation, Some(self.rotation)),
            (LayerProp::Opacity, Some(self.opacity)),
            (LayerProp::Width, self.width),
            (LayerProp::Height, self.height),
            (LayerProp::Drawn, Some(self.drawn)),
            (LayerProp::Number, Some(self.number)),
        ];
        let within = |prop: LayerProp, v: f64| {
            let (least, most) = prop.range();
            if (least..=most).contains(&v) { Ok(()) } else { Err(format!("its {} has to be from {least} to {most}", prop.name())) }
        };
        for (prop, value) in own {
            value.map_or(Ok(()), |v| within(prop, v))?;
        }
        for (&prop, keys) in &self.keys {
            let name = prop.name();
            if keys.is_empty() || keys.len() > Scene::MOST_KEYS {
                return Err(format!("the keys of its {name} have to be from 1 to {}", Scene::MOST_KEYS));
            }
            if keys.iter().any(|k| !(0.0..=Scene::LONGEST_SECS).contains(&k.at)) || !keys.windows(2).all(|w| w[0].at < w[1].at) {
                return Err(format!("the keys of its {name} have to be in order, each at a later time in seconds from the scene's start"));
            }
            keys.iter().try_for_each(|k| within(prop, k.value))?;
        }
        let sized = |v: Option<f64>, prop: LayerProp| v.is_some() || self.keys.contains_key(&prop);
        let (wide, high) = (sized(self.width, LayerProp::Width), sized(self.height, LayerProp::Height));
        if !(0.0..=10_000.0).contains(&self.corner) || !(0.0..=1000.0).contains(&self.line) {
            return Err("its corner has to be from 0 to 10000 and its line from 0 to 1000".into());
        }
        match self.kind {
            Text => {
                // Empty while the user writes it over.
                if self.text.chars().count() > Scene::LONGEST_TEXT {
                    return Err(format!("its text has to be at most {} characters", Scene::LONGEST_TEXT));
                }
                if !(5.0..=1000.0).contains(&self.size) || !(100..=900).contains(&self.weight) {
                    return Err("its size has to be from 5 to 1000 and its weight from 100 to 900".into());
                }
                if self.keys.contains_key(&LayerProp::Width) || self.width.is_some_and(|w| w < 1.0) {
                    return Err("the width text wraps at has to be 1 or more, and can't change".into());
                }
                if self.keys.contains_key(&LayerProp::Number) && !self.counts() {
                    return Err("its number changes, but its text has no {n} to show it".into());
                }
            }
            Rectangle | Ellipse if !(wide && high) => return Err("it needs a width and a height".into()),
            Picture if !(wide || high) => return Err("it needs a width or a height".into()),
            Picture if self.media.is_none() => return Err("it needs the media id of a still image".into()),
            Path => {
                if self.path.len() > Scene::LONGEST_PATH {
                    return Err(format!("its path has to be at most {} characters", Scene::LONGEST_PATH));
                }
                let path = self.outline().map_err(|e| format!("its path can't be read ({e}); write it like M 0 0 L 100 50"))?;
                let bounds = path.bounding_box();
                if path.segments().next().is_none() || ![bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().all(|v| v.abs() <= 20_000.0) {
                    return Err("its path has to have a line or curve in it, within 20000 of 0, 0".into());
                }
            }
            _ => {}
        }
        if matches!(self.kind, Rectangle | Ellipse | Path) && self.fill.is_none() && self.stroke.is_none() {
            return Err("it needs a fill or a stroke to be seen".into());
        }
        if self.media.is_some() && self.kind != Picture {
            return Err("only a picture has media".into());
        }
        Ok(())
    }

    /// Whether its text has a number in it that can change.
    pub fn counts(&self) -> bool {
        self.text.contains("{n}") || self.text.contains("{n,}")
    }

    /// Its text, with `number` in it.
    pub fn says(&self, number: f64) -> String {
        if !self.counts() {
            return self.text.clone();
        }
        let whole = number.round() as i64;
        let digits = whole.unsigned_abs().to_string();
        let mut commas = String::from(if whole < 0 { "-" } else { "" });
        for (i, d) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                commas.push(',');
            }
            commas.push(d);
        }
        self.text.replace("{n,}", &commas).replace("{n}", &whole.to_string())
    }

    /// A path's lines and curves.
    pub fn outline(&self) -> Result<BezPath, String> {
        BezPath::from_svg(&self.path).map_err(|e| e.to_string())
    }
}

impl Scene {
    pub const MOST_LAYERS: usize = 100;
    pub const MOST_KEYS: usize = 60;
    pub const LONGEST_TEXT: usize = 300;
    pub const LONGEST_PATH: usize = 4000;
    const LONGEST_NAME: usize = 80;
    const LONGEST_SECS: f64 = 3600.0;

    /// Whether it can be drawn, and if not, what to put right.
    pub fn check(&self) -> Result<(), String> {
        if self.name.chars().count() > Self::LONGEST_NAME {
            return Err(format!("the scene's name has to be at most {} characters", Self::LONGEST_NAME));
        }
        if self.layers.is_empty() || self.layers.len() > Self::MOST_LAYERS {
            return Err(format!("a scene has from 1 to {} layers", Self::MOST_LAYERS));
        }
        let (mut names, mut groups) = (HashSet::new(), HashSet::new());
        for layer in &self.layers {
            let name = &layer.name;
            let wrong = |why: String| format!("layer “{name}”: {why}");
            if name.trim().is_empty() || name.chars().count() > Self::LONGEST_NAME {
                return Err(format!("every layer needs a name, of at most {} characters", Self::LONGEST_NAME));
            }
            if !names.insert(name.as_str()) {
                return Err(wrong("another layer has the same name".into()));
            }
            // Before it, so none is inside itself.
            if let Some(group) = layer.group.as_ref().filter(|g| !groups.contains(g.as_str())) {
                return Err(wrong(format!("there's no group “{group}” before it to be in")));
            }
            if layer.kind == LayerKind::Group {
                groups.insert(name.as_str());
            }
            layer.check().map_err(wrong)?;
        }
        Ok(())
    }

    /// The still images in it.
    pub fn pictures(&self) -> impl Iterator<Item = MediaId> {
        self.layers.iter().filter_map(|l| l.media)
    }
}

/// Changes to a [`Scene`]. What is left out stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SceneChange {
    pub name: Option<String>,
    pub motion: Option<Motion>,
    /// `Some(None)`, or null, takes it off.
    #[serde(deserialize_with = "given", skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<Option<Paint>>,
    /// Taken out, with what is in them when they are groups.
    pub remove: Vec<String>,
    /// Each in place of the one with its name, or on top when there is none.
    pub put: Vec<SceneLayer>,
    /// Small changes to layers.
    pub layers: Vec<LayerChange>,
}

fn given<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<Paint>>, D::Error> {
    Option::deserialize(d).map(Some)
}

/// What the user can change of a layer without drawing it again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LayerChange {
    pub name: String,
    pub text: Option<String>,
    pub fill: Option<Paint>,
    pub stroke: Option<Paint>,
    pub hidden: Option<bool>,
}

impl SceneChange {
    pub fn of(&self, scene: &Scene) -> Result<Scene, String> {
        let mut scene = scene.clone();
        if let Some(name) = &self.name {
            scene.name.clone_from(name);
        }
        scene.motion = self.motion.unwrap_or(scene.motion);
        scene.backdrop = self.backdrop.unwrap_or(scene.backdrop);
        let known = |scene: &Scene, name: &str| scene.layers.iter().position(|l| l.name == name).ok_or_else(|| format!("the scene has no layer “{name}”"));
        let mut gone: HashSet<&str> = HashSet::new();
        for name in &self.remove {
            known(&scene, name)?;
            gone.insert(name);
        }
        // Groups come before what is in them.
        let inside: Vec<(String, Option<String>)> = scene.layers.iter().map(|l| (l.name.clone(), l.group.clone())).collect();
        for (name, group) in &inside {
            if group.as_deref().is_some_and(|g| gone.contains(g)) {
                gone.insert(name);
            }
        }
        scene.layers.retain(|l| !gone.contains(l.name.as_str()));
        let mut places: HashMap<String, usize> = scene.layers.iter().enumerate().map(|(i, l)| (l.name.clone(), i)).collect();
        for layer in &self.put {
            match places.get(&layer.name) {
                Some(&i) => scene.layers[i] = layer.clone(),
                None => {
                    places.insert(layer.name.clone(), scene.layers.len());
                    scene.layers.push(layer.clone());
                }
            }
        }
        for change in &self.layers {
            let i = known(&scene, &change.name)?;
            let layer = &mut scene.layers[i];
            if let Some(text) = &change.text {
                layer.text = text.chars().take(Scene::LONGEST_TEXT).collect();
            }
            layer.fill = change.fill.or(layer.fill);
            layer.stroke = change.stroke.or(layer.stroke);
            layer.hidden = change.hidden.unwrap_or(layer.hidden);
        }
        scene.check()?;
        Ok(scene)
    }

    /// Whether `other` changes the same things, to whatever values.
    pub fn same_fields(&self, other: &Self) -> bool {
        let given = |c: &Self| [c.name.is_some(), c.motion.is_some(), c.backdrop.is_some()];
        let layers = |c: &Self| c.layers.iter().map(|l| (l.name.clone(), l.text.is_some(), l.fill.is_some(), l.stroke.is_some(), l.hidden.is_some())).collect::<Vec<_>>();
        [self, other].iter().all(|c| c.put.is_empty() && c.remove.is_empty()) && given(self) == given(other) && layers(self) == layers(other)
    }
}
