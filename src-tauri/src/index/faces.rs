//! Where the speaker's face is, found with the system's own face finder. The
//! footage is looked at a few times a second, and only the parts asked for.

use std::ops::Range;
use std::path::Path;

use super::shots::Cuts;
use super::stills;
use crate::preview::VideoFrame;
use crate::preview::decode::{self, Converter, SeekResult};

/// Whether faces can be found on this system.
pub const AVAILABLE: bool = cfg!(target_os = "macos");

/// Seconds between looks.
const EVERY: f64 = 0.2;
/// How wide the picture looked at is, pixels.
const WIDTH: u32 = 960;
/// How sure the finder must be, from 0 to 1.
const SURE: f32 = 0.5;
/// How far a face gets from one look to the next, in pictures, besides its
/// own width.
const REACH: f64 = 0.1;
/// How long a face can be away and still be waited for, seconds.
const WAIT: f64 = 1.0;
/// How long before a part the picture is watched, to know a cut at its start.
const LEAD: f64 = 0.6;

/// A face's middle and size, as parts of the picture, from its top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The faces seen at a moment, seconds of media time.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub at: f64,
    pub faces: Vec<Face>,
}

/// What was seen in a part of a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watched {
    pub looks: Vec<Look>,
    /// Where the picture cuts to something else, seconds of media time.
    pub cuts: Vec<f64>,
}

/// Looks for faces in `part` of `path`'s picture, seconds of media time; one
/// with no length is a single frame. `progress` gets the media time reached
/// and returns false to stop (giving `None`).
pub fn watch(path: &Path, part: Range<f64>, progress: &mut dyn FnMut(f64) -> bool) -> Result<Option<Watched>, String> {
    if !AVAILABLE {
        return Err("finding faces only works on a Mac so far".into());
    }
    let said = |e: decode::Error| e.to_string();
    decode::init().map_err(said)?;
    let (mut media, _) = decode::Media::open(path).map_err(said)?;
    let mut watched = Watched::default();
    if media.is_still() {
        let faces = find(&decode::still(path).map_err(said)?)?;
        return Ok(Some(Watched { looks: vec![Look { at: part.start, faces }], ..watched }));
    }
    let single = part.end <= part.start;
    let from = if single { part.start } else { (part.start - LEAD).max(0.0) };
    let mut next = match media.seek(from).map_err(said)? {
        SeekResult::Exact(d) | SeekResult::Approximate(d) => Some(d),
        SeekResult::Nothing => None,
    };
    let (mut cuts, mut converter) = (Cuts::default(), Converter::default());
    let slack = media.frame_duration() / 2.0;
    let mut due = part.start;
    while let Some(decoded) = next {
        let at = decoded.time;
        if !single && at >= part.end {
            break;
        }
        let cut = !single && cuts.is_at(&decoded).map_err(said)?;
        if cut && at > part.start {
            watched.cuts.push(at);
        }
        // Each shot is looked at from its first frame.
        if cut || at + slack >= due || single {
            let faces = find(&converter.convert(&decoded).map_err(said)?)?;
            watched.looks.push(Look { at: at.max(part.start), faces });
            due = at.max(part.start) + EVERY;
        }
        if single {
            break;
        }
        if !progress(at) {
            return Ok(None);
        }
        next = media.next_frame().map_err(said)?;
    }
    Ok(Some(watched))
}

impl Watched {
    /// Where the one to follow is, (when, x, y): the largest face, and then
    /// the same one for as long as it is there.
    pub fn speaker(&self) -> Vec<(f64, f64, f64)> {
        let mut seen: Vec<(f64, f64, f64)> = Vec::new();
        let mut last: Option<(f64, Face)> = None;
        let mut cuts = self.cuts.iter().peekable();
        for look in &self.looks {
            while cuts.next_if(|c| **c <= look.at).is_some() {
                last = None;
            }
            let largest = || look.faces.iter().copied().max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)));
            let face = match last {
                Some((at, before)) if look.at - at <= WAIT => {
                    let far = |f: &Face| (f.x - before.x).hypot(f.y - before.y);
                    look.faces.iter().copied().min_by(|a, b| far(a).total_cmp(&far(b))).filter(|f| far(f) <= REACH + before.width)
                }
                _ => largest(),
            };
            if let Some(face) = face {
                seen.push((look.at, face.x, face.y));
                last = Some((look.at, face));
            }
        }
        seen
    }
}

/// The faces in `picture`.
#[cfg(target_os = "macos")]
fn find(picture: &VideoFrame) -> Result<Vec<Face>, String> {
    use objc2::AnyThread;
    use objc2_foundation::{NSArray, NSData, NSDictionary};
    use objc2_vision::{VNDetectFaceRectanglesRequest, VNImageRequestHandler, VNRequest};

    let jpeg = stills::jpeg(picture, WIDTH).map_err(|e| e.to_string())?;
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: no options are given, and the request is used by this
        // thread only, which waits for it.
        unsafe {
            let request = VNDetectFaceRectanglesRequest::new();
            let handler = VNImageRequestHandler::initWithData_options(VNImageRequestHandler::alloc(), &NSData::with_bytes(&jpeg), &NSDictionary::new());
            let asked: &VNRequest = &request;
            handler.performRequests_error(&NSArray::from_slice(&[asked])).map_err(|e| e.localizedDescription().to_string())?;
            let found = request.results().map(|r| r.to_vec()).unwrap_or_default();
            Ok(found
                .iter()
                .filter(|f| f.confidence() >= SURE)
                .map(|f| {
                    // Measured from the bottom left.
                    let (at, size) = (f.boundingBox().origin, f.boundingBox().size);
                    Face { x: at.x + size.width / 2.0, y: 1.0 - at.y - size.height / 2.0, width: size.width, height: size.height }
                })
                .collect())
        }
    })
}

#[cfg(not(target_os = "macos"))]
fn find(_: &VideoFrame) -> Result<Vec<Face>, String> {
    let _ = (WIDTH, SURE, stills::jpeg);
    Err("finding faces only works on a Mac so far".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(x: f64, width: f64) -> Face {
        Face { x, y: 0.4, width, height: width }
    }

    fn across(looks: Vec<Vec<Face>>, cuts: Vec<f64>) -> Vec<f64> {
        let looks = looks.into_iter().enumerate().map(|(i, faces)| Look { at: i as f64 * EVERY, faces }).collect();
        Watched { looks, cuts }.speaker().iter().map(|s| s.1).collect()
    }

    #[test]
    fn the_same_face_is_followed_past_others() {
        let (a, b) = (face(0.3, 0.2), face(0.8, 0.1));
        // Someone comes closer to the camera, and the first is still the one.
        assert_eq!(across(vec![vec![b, a], vec![face(0.8, 0.3), face(0.33, 0.2)], vec![face(0.8, 0.3)], vec![face(0.8, 0.3), face(0.35, 0.2)]], vec![]), [0.3, 0.33, 0.35]);
        // Gone for longer, it is the other's turn.
        let looks = std::iter::once(vec![b, a]).chain((0..8).map(|_| vec![b])).collect();
        assert_eq!(across(looks, vec![]), [0.3, 0.8, 0.8, 0.8]);
        // After a cut it starts again.
        assert_eq!(across(vec![vec![b, a], vec![face(0.7, 0.3), a]], vec![0.2]), [0.3, 0.7]);
    }
}
