//! Framing that goes with a face. The part of the picture that shows holds
//! still while the face stays near its middle, eases across when it leaves,
//! and jumps where the footage cuts. It is written as ordinary keyframes.

use serde::{Deserialize, Serialize};

use super::framing::{self, Framing};
use super::keys::{Ease, Key, Prop};
use super::model::{Clip, ClipId, Placement, Project};
use super::time::Time;

/// Where the face to follow is in what a clip plays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FacePath {
    pub clip: ClipId,
    /// When, in seconds of the media's own time, and the face's middle then,
    /// from 0 to 1 across and down the picture. In order.
    pub seen: Vec<(f64, f64, f64)>,
    /// Where the footage cuts to another shot, seconds of media time.
    #[serde(default)]
    pub cuts: Vec<f64>,
}

/// How far the face gets from the middle before the framing goes after it,
/// as a part of what shows.
const LOOSE: f64 = 0.15;
/// The farthest it may get while the framing is on its way.
const FARTHEST: f64 = 0.3;
/// The least time to go across, seconds.
const MOVE: f64 = 0.7;
/// Stops shorter than this aren't made on the way, seconds.
const REST: f64 = 0.8;

/// A stretch the framing could hold still for: its first and last frame, and
/// where the framing is.
#[derive(Clone, Copy, Debug)]
struct Hold {
    from: f64,
    to: f64,
    at: f64,
}

/// `clip` filling the frame and going with the face.
pub(super) fn followed(project: &Project, clip: &Clip, path: &FacePath) -> Result<Clip, &'static str> {
    if path.seen.iter().any(|(t, x, y)| ![t, x, y].iter().all(|v| v.is_finite())) || path.cuts.iter().any(|c| !c.is_finite()) {
        return Err("where the face is must be numbers");
    }
    let (picture, frame) = framing::shapes(project, clip, &project.settings);
    let mut new = Framing::CENTRE.of(project, clip, &project.settings);
    let (width, height) = new.placement.size(picture, frame);
    // It only has somewhere to go the way there is more than shows.
    let (prop, size) = if width > height { (Prop::X, width) } else { (Prop::Y, height) };
    if size < 1.001 {
        return Err("all of the picture shows already, so there is nothing to follow with");
    }
    let shown = 1.0 / size;
    let rate = project.settings.rate;
    let frames = clip.duration.frames(rate).max(1);
    // The first frame to show media time `m` or later, or backwards, earlier.
    let first = |m: f64| {
        let slack = rate.frame().as_secs_f64() * 0.01;
        let (mut from, mut to) = (0, frames);
        while from < to {
            let k = (from + to) / 2;
            let t = clip.start + Time::from_frames(k, rate);
            let there = if clip.speed.reversed() { clip.media_at(t + rate.frame()).as_secs_f64() < m - slack } else { clip.media_at(t).as_secs_f64() >= m - slack };
            if there { to = k } else { from = k + 1 }
        }
        from
    };
    // Backwards, the frame before that is the last to show it.
    let showing = |m: f64| if clip.speed.frozen() { 0 } else { first(m) - i64::from(clip.speed.reversed()) };
    let mut seen: Vec<(i64, f64)> = path
        .seen
        .iter()
        .map(|&(t, x, y)| (showing(t), if prop == Prop::X { x } else { y }))
        // No nearer an edge than has the picture's be the frame's.
        .map(|(k, at)| (k, at.clamp(shown / 2.0, 1.0 - shown / 2.0)))
        .filter(|(k, _)| (0..frames).contains(k))
        .collect();
    seen.sort_by_key(|(k, _)| *k);
    seen.dedup_by_key(|(k, _)| *k);
    if seen.is_empty() {
        return Err("there is no face to follow");
    }
    let mut edges: Vec<i64> = if clip.speed.frozen() { Vec::new() } else { path.cuts.iter().map(|&c| first(c)).filter(|k| (1..frames).contains(k)).collect() };
    edges.extend([0, frames]);
    edges.sort_unstable();
    edges.dedup();

    let mut keys: Vec<Key> = Vec::new();
    for shot in edges.windows(2) {
        let looks: Vec<(f64, f64)> = seen.iter().filter(|(k, _)| (shot[0]..shot[1]).contains(k)).map(|&(k, at)| (k as f64, at)).collect();
        let moves = path_through(&looks, shot[0] as f64, (shot[1] - 1) as f64, shown, rate.fps());
        // Where nobody is seen, the middle.
        let moves = if moves.is_empty() { vec![(shot[0], 0.5)] } else { moves };
        let last = moves.len() - 1;
        for (i, (k, at)) in moves.into_iter().enumerate() {
            let most = (size - 1.0) / 2.0;
            let value = prop.fit(((0.5 - at) * size).clamp(-most, most));
            keys.push(Key { at: Time::from_frames(k, rate), value, ease: if i == last { Ease::Hold } else { Ease::Smooth } });
        }
    }
    let start = keys[0].value;
    new.placement = if prop == Prop::X { Placement { x: start, ..new.placement } } else { Placement { y: start, ..new.placement } };
    new.keys.replace(prop, keys);
    Ok(new)
}

/// Where the framing is during a shot, frames `start` to `end`: (frame,
/// position), with an ease from each to the next. `looks` are where the face
/// is, `shown` how much of the picture the frame has.
fn path_through(looks: &[(f64, f64)], start: f64, end: f64, shown: f64, fps: f64) -> Vec<(i64, f64)> {
    let holds = holds(looks, start, end, LOOSE * shown);
    if holds.is_empty() {
        return Vec::new();
    }
    let mut stops: Vec<bool> = holds.iter().enumerate().map(|(i, h)| i == 0 || i == holds.len() - 1 || h.to - h.from >= REST * fps).collect();
    loop {
        let path = eased(&holds, &stops, fps);
        // Someone who doesn't cross at an even pace is caught up with on
        // the way.
        let mut more = false;
        for (hold, stop) in holds.iter().zip(&mut stops).filter(|(_, stop)| !**stop) {
            let lost = |&&(k, at): &&(f64, f64)| (hold.from..=hold.to).contains(&k) && (value(&path, k) - at).abs() > FARTHEST * shown;
            if looks.iter().find(lost).is_some() {
                (*stop, more) = (true, true);
            }
        }
        if !more {
            return path;
        }
    }
}

/// The longest stretches in which the face stays within `loose` of one place.
fn holds(looks: &[(f64, f64)], start: f64, end: f64, loose: f64) -> Vec<Hold> {
    // One look that is off from those around it is a mistake.
    let steady = |i: usize| {
        let mut near = [looks[i.saturating_sub(1)].1, looks[i].1, looks[(i + 1).min(looks.len() - 1)].1];
        near.sort_by(f64::total_cmp);
        if i == 0 || i == looks.len() - 1 { looks[i].1 } else { near[1] }
    };
    let looks: Vec<(f64, f64)> = (0..looks.len()).map(|i| (looks[i].0, steady(i))).collect();
    let mut holds: Vec<Hold> = Vec::new();
    let mut i = 0;
    while i < looks.len() {
        let (mut least, mut most) = (looks[i].1, looks[i].1);
        let mut n = i + 1;
        while n < looks.len() && looks[n].1.max(most) - looks[n].1.min(least) <= 2.0 * loose {
            (least, most) = (least.min(looks[n].1), most.max(looks[n].1));
            n += 1;
        }
        let mean = looks[i..n].iter().map(|l| l.1).sum::<f64>() / (n - i) as f64;
        holds.push(Hold { from: looks[i].0, to: looks[n - 1].0, at: mean.clamp(most - loose, (least + loose).max(most - loose)) });
        i = n;
    }
    if let Some(h) = holds.first_mut() {
        h.from = start;
    }
    if let Some(h) = holds.last_mut() {
        h.to = end;
    }
    holds
}

/// The path that rests at the `stops` among `holds`, and eases between them.
fn eased(holds: &[Hold], stops: &[bool], fps: f64) -> Vec<(i64, f64)> {
    let length = MOVE * fps;
    let middle = |h: &Hold| (h.from + h.to) / 2.0;
    let mut path = vec![(holds[0].from.round() as i64, holds[0].at)];
    let mut push = |k: f64, at: f64| match path.last_mut() {
        Some(last) if k.round() as i64 <= last.0 => last.1 = at,
        _ => path.push((k.round() as i64, at)),
    };
    let resting: Vec<usize> = (0..holds.len()).filter(|&i| stops[i]).collect();
    for pair in resting.windows(2) {
        let (a, b) = (&holds[pair[0]], &holds[pair[1]]);
        // Out of sight for long, it is waited for where it was.
        let (mut from, mut to) = (a.to.max(holds[pair[0] + 1].from - length), b.from);
        if pair[1] - pair[0] > 1 {
            // Setting off a little before someone who walks across and
            // arriving a little after, it keeps up with them on the way.
            (from, to) = (from - length / 2.0, to + length / 2.0);
        } else if to - from < length {
            let half = (from + to) / 2.0;
            (from, to) = (half - length / 2.0, half + length / 2.0);
        }
        push(from.max(middle(a)), a.at);
        push(to.min(middle(b)), b.at);
    }
    path
}

/// Where `path` is at frame `k`.
fn value(path: &[(i64, f64)], k: f64) -> f64 {
    let next = path.partition_point(|p| p.0 as f64 <= k);
    let Some(from) = next.checked_sub(1).map(|i| path[i]) else { return path[0].1 };
    let Some(to) = path.get(next) else { return from.1 };
    from.1 + (to.1 - from.1) * Ease::Smooth.at((k - from.0 as f64) / (to.0 - from.0) as f64)
}
