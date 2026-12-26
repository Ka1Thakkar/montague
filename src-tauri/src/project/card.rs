//! Cards: graphics from a template, such as someone's name or a line of
//! large words, that come on and go off by themselves. A card is a clip of
//! its own with no media behind it, like a title, but what is kept is what
//! it says and which template it is, not how it is drawn.

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::beats::Beat;
use super::look::CardLook;
use super::model::{Clip, MediaId, Track};
use super::time::Time;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Template {
    /// Large words over the whole frame, coming on one after the other.
    #[default]
    Text,
    /// Someone's name and who they are, low on the left.
    Name,
    /// Where to go, such as a web address, with a smaller line above it, low
    /// in the middle.
    Link,
    /// A ring round something in the picture, and what it is.
    Callout,
    /// What someone said, lighting up word by word, and who said it.
    Quote,
    /// Points under a heading, one coming on after the other. Each line of
    /// the text is one.
    List,
    /// A photo over the whole frame, slowly growing, and what it shows.
    Photo,
}

/// How a card comes on and goes off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Motion {
    #[default]
    Calm,
    Snappy,
    /// All at once.
    None,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub template: Template,
    /// What it says: the words, the name, the address, the points or the
    /// caption.
    #[serde(default)]
    pub text: String,
    /// The smaller line with it, for a template that has one. Not drawn when
    /// empty.
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub motion: Motion,
    /// The still image a photo card shows. Without one it is a plain
    /// background. Only a photo card has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<MediaId>,
    /// How it looks, when that isn't as the project's cards do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<Box<CardLook>>,
    /// When each of its [`parts`](Self::parts) comes on, for one timed to
    /// what is said. Those with none are spaced between the others; with
    /// none at all, they follow each other at the card's own pace.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beats: Vec<Option<Beat>>,
}

impl Card {
    /// The most characters each of its texts can have. Longer ones wouldn't
    /// be readable, as they are made to fit.
    pub const LONGEST: usize = 300;

    /// A new one, with words to write over.
    pub fn new(template: Template) -> Self {
        let (text, detail) = match template {
            Template::Text => ("Your words here", ""),
            Template::Name => ("Name", "What they do"),
            Template::Link => ("example.com", "Read more at"),
            Template::Callout => ("What this is", ""),
            Template::Quote => ("What they said, word for word", "Who said it"),
            Template::List => ("First point\nSecond point\nThird point", "Heading"),
            Template::Photo => ("What it shows", ""),
        };
        Self { template, text: text.into(), detail: detail.into(), motion: Motion::default(), picture: None, look: None, beats: Vec::new() }
    }

    /// The nearest card that is allowed.
    pub fn clamped(self) -> Self {
        let short = |s: String| match s.char_indices().nth(Self::LONGEST) {
            Some((end, _)) => s[..end].to_string(),
            None => s,
        };
        let picture = self.picture.filter(|&p| self.template == Template::Photo && p != MediaId::NONE);
        let mut card = Self { text: short(self.text), detail: short(self.detail), picture, ..self };
        let parts = card.parts().len();
        card.beats.truncate(parts);
        if card.beats.iter().all(Option::is_none) {
            card.beats.clear();
        }
        card
    }

    pub(super) fn valid(&self) -> bool {
        [&self.text, &self.detail].iter().all(|s| s.chars().count() <= Self::LONGEST) && (self.picture.is_none() || self.template == Template::Photo) && self.look.as_ref().is_none_or(|l| l.valid())
            && self.beats.len() <= Self::LONGEST && self.beats.iter().flatten().all(|b| b.at >= Time::ZERO)
    }
}

/// Changes to a [`Card`]. What is left out stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CardChange {
    pub text: Option<String>,
    pub detail: Option<String>,
    pub motion: Option<Motion>,
    /// [`MediaId::NONE`] takes it off.
    pub picture: Option<MediaId>,
    /// None at all has its parts follow each other at the card's own pace
    /// again.
    pub beats: Option<Vec<Option<Beat>>>,
}

impl CardChange {
    pub fn of(&self, c: Card) -> Card {
        let mut card = Card {
            text: self.text.clone().unwrap_or_else(|| c.text.clone()),
            detail: self.detail.clone().unwrap_or_else(|| c.detail.clone()),
            motion: self.motion.unwrap_or(c.motion),
            picture: self.picture.or(c.picture),
            beats: Vec::new(),
            ..c.clone()
        };
        card.beats = self.beats.clone().unwrap_or_else(|| c.beats_for(&card));
        card
    }

    /// Whether `other` changes the same things, to whatever values.
    pub fn same_fields(&self, other: &CardChange) -> bool {
        let given = |c: &CardChange| [c.text.is_some(), c.detail.is_some(), c.motion.is_some(), c.picture.is_some(), c.beats.is_some()];
        given(self) == given(other)
    }
}

/// Where a card is in its time on screen at some moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnScreen {
    /// Since it started, and until it ends, seconds.
    pub since: f64,
    pub until: f64,
    /// Whether it comes on and goes off by itself. Where a transition does
    /// that, it doesn't.
    pub comes: bool,
    pub goes: bool,
}

impl Track {
    /// Where the card or scene `clip` of this track is in its time on screen at `t`.
    pub fn on_screen(&self, clip: &Clip, t: Time) -> Option<OnScreen> {
        let (first, last) = self.card_run(clip)?.into_inner();
        let next_comes = self.clips.get(last + 1).filter(|next| next.start == self.clips[last].end()).and_then(|next| next.enter);
        Some(OnScreen {
            since: (t - self.clips[first].start).max(Time::ZERO).as_secs_f64(),
            until: (self.clips[last].end() - t).max(Time::ZERO).as_secs_f64(),
            comes: self.clips[first].enter.is_none(),
            goes: self.clips[last].exit.is_none() && next_comes.is_none(),
        })
    }

    /// Which clips of this track are the card or scene `clip`: those of the same
    /// that follow right on from each other, as after a split, are one.
    pub fn card_run(&self, clip: &Clip) -> Option<RangeInclusive<usize>> {
        if clip.card.is_none() && clip.scene.is_none() {
            return None;
        }
        let at = self.clips.iter().position(|c| c.id == clip.id)?;
        let goes_on = |a: &Clip, b: &Clip| a.end() == b.start && b.enter.is_none() && [a, b].iter().all(|c| c.card == clip.card && c.scene == clip.scene);
        let (mut first, mut last) = (at, at);
        while first > 0 && goes_on(&self.clips[first - 1], &self.clips[first]) {
            first -= 1;
        }
        while self.clips.get(last + 1).is_some_and(|next| goes_on(&self.clips[last], next)) {
            last += 1;
        }
        Some(first..=last)
    }
}
