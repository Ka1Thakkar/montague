//! Where the windows go, remembered for each arrangement of displays: the
//! main window, and the preview's and agent panel's own windows when they
//! are open. Plugging a display back in brings back the layout last used
//! with it. A layout made for displays that are gone is fitted onto the ones
//! left, so no window ends up out of reach.
//!
//! Positions and sizes are physical pixels in the desktop's coordinates,
//! which is how displays report themselves too.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A display: its name and where it sits on the desktop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    pub name: String,
    pub rect: Rect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    /// How wide and tall the part of `self` inside `other` is.
    fn overlap(&self, other: &Rect) -> (u32, u32) {
        let span = |a: i32, a_len: u32, b: i32, b_len: u32| {
            let start = i64::from(a.max(b));
            let end = (i64::from(a) + i64::from(a_len)).min(i64::from(b) + i64::from(b_len));
            u32::try_from((end - start).max(0)).unwrap_or(u32::MAX)
        };
        (span(self.x, self.width, other.x, other.width), span(self.y, self.height, other.y, other.height))
    }
}

/// One window's place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// Outer position and inner size, as it was last shown in a window
    /// (not maximised or full screen), so it can go back to that.
    pub rect: Rect,
    #[serde(default)]
    pub maximized: bool,
    /// The display it fills, when full screen.
    #[serde(default)]
    pub fullscreen_on: Option<String>,
}

impl Place {
    /// What a window looks like now, keeping the windowed rect from `before`
    /// while it is maximised or full screen (its rect then is the display's).
    pub fn observed(before: Option<&Place>, rect: Rect, maximized: bool, fullscreen_on: Option<String>) -> Place {
        let rect = match before {
            Some(before) if maximized || fullscreen_on.is_some() => before.rect,
            _ => rect,
        };
        Place { rect, maximized, fullscreen_on }
    }
}

/// Every open window's place, by window label. A window left out is closed.
pub type Layout = BTreeMap<String, Place>;

/// A name for an arrangement of displays: the same displays in the same
/// places, in any order, get the same name.
pub fn arrangement(screens: &[Screen]) -> String {
    let mut parts: Vec<String> = screens
        .iter()
        .map(|s| format!("{} at {},{} {}x{}", s.name, s.rect.x, s.rect.y, s.rect.width, s.rect.height))
        .collect();
    parts.sort();
    parts.join(" + ")
}

/// How much of a window's top edge must be on a display for it to count as
/// within reach: enough to grab its title bar and drag it.
const GRAB_WIDTH: u32 = 96;
const GRAB_HEIGHT: u32 = 24;

/// `place` fitted onto `screens`: a window whose title bar is on no display
/// is centred on `primary` (or the first display) and shrunk to fit it, and
/// full screen on a display that's gone becomes windowed.
pub fn fit(place: &Place, screens: &[Screen], primary: Option<&Screen>) -> Place {
    let mut place = place.clone();
    if place.fullscreen_on.as_ref().is_some_and(|name| !screens.iter().any(|s| &s.name == name)) {
        place.fullscreen_on = None;
    }
    let Some(home) = primary.or(screens.first()) else { return place };
    let r = place.rect;
    let title = Rect { height: GRAB_HEIGHT.min(r.height), ..r };
    let reachable = screens.iter().any(|s| {
        let (w, h) = title.overlap(&s.rect);
        w >= GRAB_WIDTH.min(r.width) && h >= title.height && h > 0
    });
    if !reachable {
        let (width, height) = (r.width.min(home.rect.width), r.height.min(home.rect.height));
        let offset = |outer: u32, inner: u32| i32::try_from((outer - inner) / 2).unwrap_or(0);
        place.rect = Rect {
            x: home.rect.x + offset(home.rect.width, width),
            y: home.rect.y + offset(home.rect.height, height),
            width,
            height,
        };
    }
    place
}

/// The layouts remembered, by arrangement.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Layouts {
    #[serde(default)]
    arrangements: BTreeMap<String, Layout>,
    /// The arrangement last remembered, for displays with no layout yet.
    #[serde(default)]
    last: Option<String>,
}

impl Layouts {
    /// The layouts in a saved file; none when it can't be read, since
    /// forgetting where windows were is better than not starting.
    pub fn parse(json: &str) -> Layouts {
        serde_json::from_str(json).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn get(&self, arrangement: &str) -> Option<&Layout> {
        self.arrangements.get(arrangement)
    }

    /// Remembers `layout` as the one for `arrangement`.
    pub fn remember(&mut self, arrangement: String, layout: Layout) {
        self.last = Some(arrangement.clone());
        self.arrangements.insert(arrangement, layout);
    }

    /// The layout for `screens`: the one remembered for them, or else the
    /// last one used, fitted onto them. `None` before anything is remembered.
    pub fn recall(&self, screens: &[Screen], primary: Option<&Screen>) -> Option<Layout> {
        let layout = self
            .arrangements
            .get(&arrangement(screens))
            .or_else(|| self.last.as_ref().and_then(|k| self.arrangements.get(k)))?;
        Some(layout.iter().map(|(label, place)| (label.clone(), fit(place, screens, primary))).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str, x: i32, y: i32, width: u32, height: u32) -> Screen {
        Screen { name: name.into(), rect: Rect { x, y, width, height } }
    }

    fn place(x: i32, y: i32, width: u32, height: u32) -> Place {
        Place { rect: Rect { x, y, width, height }, maximized: false, fullscreen_on: None }
    }

    fn laptop() -> Screen {
        screen("Built-in", 0, 0, 3024, 1964)
    }

    fn monitor() -> Screen {
        screen("DELL U2723QE", 3024, -400, 3840, 2160)
    }

    #[test]
    fn arrangement_ignores_order_and_tells_places_apart() {
        assert_eq!(arrangement(&[laptop(), monitor()]), arrangement(&[monitor(), laptop()]));
        let moved = screen("DELL U2723QE", -3840, 0, 3840, 2160);
        assert_ne!(arrangement(&[laptop(), monitor()]), arrangement(&[laptop(), moved]));
        assert_ne!(arrangement(&[laptop(), monitor()]), arrangement(&[laptop()]));
    }

    #[test]
    fn a_window_within_reach_stays_put() {
        let screens = [laptop(), monitor()];
        for p in [place(100, 100, 1280, 800), place(4000, 0, 1920, 1080), place(-1000, 50, 1280, 800)] {
            assert_eq!(fit(&p, &screens, None), p);
        }
        // Spanning both displays, with only its right end's title bar on one.
        let p = place(2900, -300, 800, 600);
        assert_eq!(fit(&p, &screens, None), p);
    }

    #[test]
    fn a_window_on_a_display_thats_gone_comes_to_the_primary_one() {
        let screens = [laptop()];
        let fitted = fit(&place(4000, 0, 1920, 1080), &screens, Some(&laptop()));
        assert_eq!(fitted.rect, Rect { x: 552, y: 442, width: 1920, height: 1080 });

        // Bigger than the display: shrunk to it.
        let fitted = fit(&place(4000, 0, 3840, 2160), &screens, None);
        assert_eq!(fitted.rect, Rect { x: 0, y: 0, width: 3024, height: 1964 });
    }

    #[test]
    fn a_title_bar_above_or_barely_on_a_display_is_out_of_reach() {
        let screens = [laptop()];
        // Its body is on the display but its title bar is above it.
        assert_ne!(fit(&place(100, -30, 1280, 800), &screens, None).rect.y, -30);
        // Only a sliver of the title bar is on the display.
        assert_ne!(fit(&place(3000, 100, 1280, 800), &screens, None).rect.x, 3000);
    }

    #[test]
    fn full_screen_on_a_display_thats_gone_becomes_windowed() {
        let mut p = place(4000, 0, 1920, 1080);
        p.fullscreen_on = Some(monitor().name);
        assert_eq!(fit(&p, &[laptop(), monitor()], None).fullscreen_on, Some(monitor().name));
        assert_eq!(fit(&p, &[laptop()], None).fullscreen_on, None);
    }

    #[test]
    fn maximised_or_full_screen_keeps_the_windowed_rect() {
        let before = place(100, 100, 1280, 800);
        let filled = Rect { x: 0, y: 0, width: 3024, height: 1964 };
        assert_eq!(Place::observed(Some(&before), filled, true, None).rect, before.rect);
        assert_eq!(Place::observed(Some(&before), filled, false, Some("Built-in".into())).rect, before.rect);
        // Nothing to keep: the rect seen is the best there is.
        assert_eq!(Place::observed(None, filled, true, None).rect, filled);
        // Back in a window: the new rect counts.
        let moved = Rect { x: 200, ..before.rect };
        assert_eq!(Place::observed(Some(&before), moved, false, None).rect, moved);
    }

    #[test]
    fn each_arrangement_gets_its_own_layout_back() {
        let both = [laptop(), monitor()];
        let alone = [laptop()];
        let mut docked = Layout::new();
        docked.insert("main".into(), place(100, 100, 1280, 800));
        docked.insert("preview".into(), Place { fullscreen_on: Some(monitor().name), ..place(4000, 0, 1920, 1080) });
        let mut undocked = Layout::new();
        undocked.insert("main".into(), place(0, 0, 3024, 1964));

        let mut layouts = Layouts::default();
        layouts.remember(arrangement(&both), docked.clone());
        layouts.remember(arrangement(&alone), undocked.clone());
        let layouts = Layouts::parse(&layouts.to_json());

        assert_eq!(layouts.recall(&both, None), Some(docked));
        assert_eq!(layouts.recall(&alone, None), Some(undocked));
    }

    #[test]
    fn new_displays_get_the_last_layout_fitted_onto_them() {
        let mut docked = Layout::new();
        docked.insert("main".into(), place(100, 100, 1280, 800));
        docked.insert("agent".into(), place(4000, 0, 420, 720));
        let mut layouts = Layouts::default();
        assert_eq!(layouts.recall(&[laptop()], None), None);
        layouts.remember(arrangement(&[laptop(), monitor()]), docked);

        let projector = screen("Projector", 0, 0, 1920, 1080);
        let recalled = layouts.recall(&[projector], None).unwrap();
        assert_eq!(recalled["main"].rect, Rect { x: 100, y: 100, width: 1280, height: 800 });
        // The agent window was on the monitor; it is still open, on the projector.
        assert_eq!(recalled["agent"].rect, Rect { x: 750, y: 180, width: 420, height: 720 });
    }

    #[test]
    fn an_unreadable_file_means_no_layouts() {
        assert_eq!(Layouts::parse("{ not json"), Layouts::default());
        assert_eq!(Layouts::parse(""), Layouts::default());
    }
}
