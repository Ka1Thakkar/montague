//! Shot boundaries: where the picture cuts to something else. Every frame is
//! shrunk to a small grey thumbnail and compared with the one before, by its
//! pixels and by its brightness histogram. A cut is a change much larger than
//! the frames before it showed, so camera moves and motion in shot don't
//! count, while a cut between similar shots still does.

use std::collections::VecDeque;
use std::path::Path;

use ffmpeg::format::Pixel;
use ffmpeg::software::scaling;
use ffmpeg::frame;
use ffmpeg_next as ffmpeg;

use crate::preview::decode::{self, Error};

const THUMB_W: u32 = 64;
const THUMB_H: u32 = 36;
const BINS: usize = 32;

/// A change at least this large (0 to 1) can be a cut...
const MIN_SCORE: f32 = 0.12;
/// ...if it is this many times the recent typical change...
const OVER_RECENT: f32 = 3.0;
/// ...measured over this many frames before it.
const RECENT: usize = 12;
/// Shots shorter than this are taken as flashes, not cuts, seconds.
const MIN_SHOT: f64 = 0.4;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Shots {
    /// Media time of the first frame of each shot after the first, seconds.
    pub cuts: Vec<f64>,
    /// Media time of the end of the last frame, seconds.
    pub duration: f64,
}

impl Shots {
    /// Each shot as (start, end), seconds of media time.
    pub fn spans(&self) -> Vec<(f64, f64)> {
        let mut edges = vec![0.0];
        edges.extend(&self.cuts);
        edges.push(self.duration);
        edges.windows(2).map(|w| (w[0], w[1])).collect()
    }
}

/// Tells where the picture cuts, given its frames in order.
#[derive(Default)]
pub struct Cuts {
    scaler: Option<(Pixel, u32, u32, scaling::Context)>,
    previous: Option<(Vec<u8>, [u32; BINS])>,
    recent: VecDeque<f32>,
    /// When the shot going on began.
    began: Option<f64>,
}

impl Cuts {
    /// Whether a new shot starts with this frame. The first given doesn't.
    pub fn is_at(&mut self, decoded: &decode::Decoded) -> Result<bool, Error> {
        let f = &decoded.frame;
        let (format, w, h) = (f.format(), f.width(), f.height());
        if !matches!(&self.scaler, Some((sf, sw, sh, _)) if *sf == format && *sw == w && *sh == h) {
            let ctx = scaling::Context::get(format, w, h, Pixel::GRAY8, THUMB_W, THUMB_H, scaling::Flags::AREA)?;
            self.scaler = Some((format, w, h, ctx));
        }
        let mut thumb = frame::Video::empty();
        self.scaler.as_mut().expect("set above").3.run(f, &mut thumb)?;
        let stride = thumb.stride(0);
        let data = thumb.data(0);
        let pixels: Vec<u8> = (0..THUMB_H as usize).flat_map(|y| data[y * stride..][..THUMB_W as usize].iter().copied()).collect();
        let mut histogram = [0u32; BINS];
        for &p in &pixels {
            histogram[usize::from(p) * BINS / 256] += 1;
        }
        let began = *self.began.get_or_insert(decoded.time);
        let mut cut = false;
        if let Some((before, before_hist)) = &self.previous {
            let n = pixels.len() as f32;
            let pixel = pixels.iter().zip(before).map(|(a, b)| f32::from(a.abs_diff(*b))).sum::<f32>() / (n * 255.0);
            let hist = histogram.iter().zip(before_hist).map(|(a, b)| a.abs_diff(*b) as f32).sum::<f32>() / (2.0 * n);
            let score = (pixel + hist) / 2.0;
            let typical = if self.recent.is_empty() { 0.0 } else { self.recent.iter().sum::<f32>() / self.recent.len() as f32 };
            cut = score >= MIN_SCORE && score >= OVER_RECENT * typical && decoded.time - began >= MIN_SHOT;
            if cut {
                self.began = Some(decoded.time);
                // The new shot sets its own baseline.
                self.recent.clear();
            } else {
                if self.recent.len() == RECENT {
                    self.recent.pop_front();
                }
                self.recent.push_back(score);
            }
        }
        self.previous = Some((pixels, histogram));
        Ok(cut)
    }
}

/// Finds the cuts in `path`'s picture. `None` when it has none. `progress`
/// gets the media time reached and returns false to stop (giving `None`).
pub fn detect(path: &Path, progress: &mut dyn FnMut(f64) -> bool) -> Result<Option<Shots>, Error> {
    decode::init()?;
    let mut media = match decode::Media::open(path) {
        Ok((media, _)) => media,
        Err(Error::StreamNotFound) => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut comparing = Cuts::default();
    let mut cuts: Vec<f64> = Vec::new();
    let mut end = 0.0;
    while let Some(decoded) = media.next_frame()? {
        if comparing.is_at(&decoded)? {
            cuts.push(decoded.time);
        }
        end = decoded.time + media.frame_duration();
        if !progress(decoded.time) {
            return Ok(None);
        }
    }
    if comparing.previous.is_none() {
        return Ok(None);
    }
    // A cut in the last moments is a flash, as at the start.
    if cuts.last().is_some_and(|&c| end - c < MIN_SHOT) {
        cuts.pop();
    }
    Ok(Some(Shots { cuts, duration: end }))
}
