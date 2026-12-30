//! Where to zoom in on a recording of the screen: on what is clicked.

use tauri::{AppHandle, State};

use super::pointer::{self, Moment};
use crate::project::session::Edit;
use crate::project::{ClipId, MediaId, Project, Time, Zoom};
use crate::workspace::Workspace;

/// Clicks further apart than this don't share a zoom, seconds.
const APART: f64 = 5.0;
/// The most of the picture, across or down, that clicks sharing one are
/// spread over.
const SPREAD: f64 = 0.53;
/// How long before the first click it sets off, so it is there in time, and
/// how long after the last it is back out, seconds.
const BEFORE: f64 = 1.0;
const AFTER: f64 = 1.5;
/// The least it can be shortened to after the last click.
const LEAST_AFTER: f64 = 1.2;
/// How much of the picture's shown part clicks are to be spread over.
const FILL: f64 = 0.8;
const LEAST: f64 = 1.5;
const MOST: f64 = 2.0;
/// This many clicks one after another, each far from the last, are somebody
/// going all over the screen: zooming on each would make one queasy.
const SCATTERED: usize = 3;

/// Clicks that share a zoom, and the box around them.
#[derive(Clone, Debug)]
struct Group {
    from: f64,
    to: f64,
    clicks: usize,
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Group {
    fn of(m: &Moment) -> Group {
        Group { from: m.t, to: m.t, clicks: 1, left: m.x, top: m.y, right: m.x, bottom: m.y }
    }

    fn with(&self, m: &Moment) -> Group {
        Group { to: m.t, clicks: self.clicks + 1, left: self.left.min(m.x), top: self.top.min(m.y), right: self.right.max(m.x), bottom: self.bottom.max(m.y), ..*self }
    }

    fn spread(&self) -> f64 {
        (self.right - self.left).max(self.bottom - self.top)
    }
}

/// The zooms for a recording of `length` seconds that has these `moments`.
pub fn zooms(moments: &[Moment], length: f64) -> Vec<Zoom> {
    let inside = |v: f64| (0.0..=1.0).contains(&v);
    let clicks = moments.iter().filter(|m| m.click.is_some() && inside(m.x) && inside(m.y) && (0.0..length).contains(&m.t));
    let mut groups: Vec<Group> = Vec::new();
    for m in clicks {
        match groups.last_mut() {
            Some(last) if m.t - last.to <= APART && last.with(m).spread() <= SPREAD => *last = last.with(m),
            _ => groups.push(Group::of(m)),
        }
    }
    // Runs of single clicks soon after each other, all in different places.
    let mut kept: Vec<Group> = Vec::new();
    for run in groups.chunk_by(|a, b| a.clicks == 1 && b.clicks == 1 && b.from - a.to <= APART) {
        if run.len() < SCATTERED {
            kept.extend_from_slice(run);
        }
    }
    // Of two there isn't time for, the one with more to see.
    let mut chosen: Vec<Group> = Vec::new();
    for g in kept {
        let room = chosen.last().is_none_or(|last| g.from - BEFORE >= last.to + LEAST_AFTER);
        if room {
            chosen.push(g);
        } else if chosen.last().is_some_and(|last| g.clicks > last.clicks) {
            chosen.pop();
            // With that one gone there is all its room.
            chosen.push(g);
        }
    }
    let starts: Vec<f64> = chosen.iter().skip(1).map(|g| g.from - BEFORE).chain([length]).collect();
    let made = chosen.iter().zip(starts).map(|(g, next)| Zoom {
        from: Time::from_secs_f64((g.from - BEFORE).max(0.0)),
        to: Time::from_secs_f64((g.to + AFTER).min(next)),
        by: (FILL / g.spread().max(1e-6)).clamp(LEAST, MOST),
        x: (g.left + g.right) / 2.0,
        y: (g.top + g.bottom) / 2.0,
        follow: false,
    });
    made.filter(|z| z.from < z.to).collect()
}

/// A click in a recording, for the UI.
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Click {
    /// Seconds into it.
    t: f64,
    x: f64,
    y: f64,
}

/// What is known of a recording's pointer, for the UI.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Pointed {
    clicks: Vec<Click>,
    /// The pointer isn't in its picture, so it is drawn.
    drawn: bool,
}

/// The clicks in the recording `media`; `None` for a file that isn't one, or
/// whose pointer file is gone.
#[tauri::command]
pub async fn screen_clicks(workspace: State<'_, Workspace>, media: MediaId) -> Result<Option<Pointed>, String> {
    let path = workspace.lock().session.project().media.get(&media).map(|m| m.path.clone());
    let Some(path) = path else { return Ok(None) };
    let Ok(moments) = pointer::read(&pointer::beside(&path)) else { return Ok(None) };
    let clicks = moments.iter().filter(|m| m.click.is_some()).map(|m| Click { t: m.t, x: m.x, y: m.y }).collect();
    Ok(Some(Pointed { clicks, drawn: pointer::left_out(&path) }))
}

/// The edits that have those of `clips` that are recordings zoom in on what
/// is clicked, in place of the zooms they have.
pub fn on_clicks(project: &Project, clips: &[ClipId]) -> Result<Vec<Edit>, &'static str> {
    let mut files: Vec<(MediaId, Vec<ClipId>, Time)> = Vec::new();
    for (_, c) in clips.iter().filter_map(|&id| project.clip(id)).filter(|(_, c)| project.can_mount(c)) {
        match files.iter_mut().find(|(media, ..)| *media == c.media) {
            Some((_, clips, end)) => {
                clips.push(c.id);
                *end = (*end).max(c.source_out());
            }
            None => files.push((c.media, vec![c.id], c.source_out())),
        }
    }
    let read = files.into_iter().filter_map(|(media, clips, end)| Some((pointer::read(&pointer::beside(&project.media.get(&media)?.path)).ok()?, clips, end)));
    let found: Vec<Edit> = read.map(|(moments, clips, end)| Edit::SetZooms { clips, zooms: zooms(&moments, end.as_secs_f64()) }).collect();
    if found.is_empty() {
        return Err("only what was recorded here says where the clicks are, and its pointer file has to be beside it");
    }
    if found.iter().all(|e| matches!(e, Edit::SetZooms { zooms, .. } if zooms.is_empty())) {
        return Err("there is nothing to zoom in on: no clicks, or clicks all over the screen");
    }
    Ok(found)
}

#[tauri::command]
pub fn zoom_on_clicks(app: AppHandle, workspace: State<'_, Workspace>, clips: Vec<ClipId>) -> Result<(), String> {
    let mut inner = workspace.lock();
    let edits = on_clicks(inner.session.project(), &clips)?;
    for edit in edits {
        inner.session.edit(&edit).map_err(|e| e.to_string())?;
    }
    inner.publish(&app, true)
}

#[cfg(test)]
mod tests {
    use super::super::pointer::Button;
    use super::*;

    fn clicks(at: &[(f64, f64, f64)]) -> Vec<Moment> {
        let mut out = Vec::new();
        for &(t, x, y) in at {
            out.push(Moment { t: t - 0.1, x, y, ..Moment::default() });
            out.push(Moment { t, x, y, click: Some(Button::Left), shape: None });
        }
        out
    }

    fn found(at: &[(f64, f64, f64)]) -> Vec<(f64, f64, f64)> {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        zooms(&clicks(at), 60.0).iter().map(|z| (round(z.from.as_secs_f64()), round(z.to.as_secs_f64()), round(z.by))).collect()
    }

    #[test]
    fn clicks_near_each_other_share_one() {
        assert_eq!(found(&[]), []);
        assert_eq!(found(&[(10.0, 0.2, 0.2)]), [(9.0, 11.5, 2.0)]);
        let near = [(10.0, 0.2, 0.2), (13.0, 0.4, 0.3), (17.0, 0.7, 0.3)];
        assert_eq!(found(&near), [(9.0, 18.5, 1.6)]);
        let made = zooms(&clicks(&near), 60.0)[0];
        assert!((made.x - 0.45).abs() < 1e-9 && (made.y - 0.25).abs() < 1e-9 && !made.follow);
        assert_eq!(found(&[(10.0, 0.2, 0.2), (30.0, 0.2, 0.2)]).len(), 2, "but not when long apart");
    }

    #[test]
    fn there_are_none_where_it_goes_all_over() {
        assert_eq!(found(&[(10.0, 0.1, 0.1), (13.0, 0.9, 0.9), (16.0, 0.1, 0.9)]), []);
        assert_eq!(found(&[(10.0, 0.1, 0.1), (13.0, 0.9, 0.9)]).len(), 2);
    }

    #[test]
    fn of_two_too_close_the_one_with_more_clicks_stays() {
        let made = found(&[(10.0, 0.1, 0.1), (11.0, 0.9, 0.9), (12.0, 0.9, 0.8)]);
        assert_eq!(made, [(10.0, 13.5, 2.0)]);
        assert_eq!(found(&[(10.0, 0.1, 0.1), (11.0, 0.9, 0.9)]), [(9.0, 11.5, 2.0)], "the earlier of two alike");
        // Just enough room: the first is cut short.
        assert_eq!(found(&[(10.0, 0.1, 0.1), (12.3, 0.9, 0.9)]), [(9.0, 11.3, 2.0), (11.3, 13.8, 2.0)]);
    }

    #[test]
    fn they_stay_inside_the_recording() {
        assert_eq!(found(&[(0.4, 0.5, 0.5), (59.5, 0.5, 0.5)]), [(0.0, 1.9, 2.0), (58.5, 60.0, 2.0)]);
        assert_eq!(found(&[(10.0, 1.4, 0.5)]), [], "nor for clicks outside the picture");
    }
}
