//! A picture's subject without what is behind it: the frame made see-through
//! around it, and under that a line around it when it has one. What the
//! subject is comes from [`crate::index::subject`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::State;

use super::decode::{self, SeekResult};
use super::{Plane, VideoFrame};
use crate::index::subject::{self, Mask};
use crate::project::{Clip, ClipId, Color, CutOut, Project, TrackKind};
use crate::workspace::{ProxyState, Workspace};

/// How wide the picture of the line is at most, pixels.
const LINE_WIDTH: usize = 1280;

/// `frame` cut out, and the line around it.
#[derive(Clone)]
pub struct Cut {
    pub frame: Arc<VideoFrame>,
    pub line: Option<Arc<VideoFrame>>,
}

/// Cuts the subject out of `frame`; `None` when nothing in it stands out.
pub fn of(frame: &VideoFrame, how: &CutOut) -> Result<Option<Cut>, String> {
    let Some(mask) = subject::mask(frame)? else { return Ok(None) };
    let (width, height) = (frame.planes[0].width as usize, frame.planes[0].height as usize);
    let mut solid = resized(&mask, width, height);
    // See-through parts of its own stay so.
    if let Some(own) = &frame.alpha {
        for (row, own) in solid.chunks_mut(width).zip(own.data.chunks(own.stride as usize)) {
            for (v, own) in row.iter_mut().zip(own) {
                *v = (u16::from(*v) * u16::from(*own) / 255) as u8;
            }
        }
    }
    let line = (how.outline > 0.0 && how.color.a > 0).then(|| {
        let w = width.min(LINE_WIDTH);
        let h = (height * w / width).max(1);
        let small = resized(&Mask { width, height, data: solid.clone() }, w, h);
        Arc::new(flat(around(&small, w, how.outline * h as f64, how.color.a), w, how.color, frame))
    });
    let plane = |p: &Plane| Plane { data: p.data.clone(), ..*p };
    let cut = VideoFrame {
        planes: [plane(&frame.planes[0]), plane(&frame.planes[1]), plane(&frame.planes[2])],
        alpha: Some(Plane { data: solid, stride: width as u32, width: width as u32, height: height as u32 }),
        ..*frame
    };
    Ok(Some(Cut { frame: Arc::new(cut), line }))
}

/// `mask` at another size, between its pixels where it grows.
fn resized(mask: &Mask, width: usize, height: usize) -> Vec<u8> {
    if (mask.width, mask.height) == (width, height) {
        return mask.data.clone();
    }
    // The two pixels either side of each place, and how far it is to the
    // second.
    let places = |from: usize, to: usize| -> Vec<(usize, usize, f32)> {
        (0..to)
            .map(|i| {
                let at = ((i as f32 + 0.5) * from as f32 / to as f32 - 0.5).clamp(0.0, (from - 1) as f32);
                let first = at as usize;
                (first, (first + 1).min(from - 1), at - first as f32)
            })
            .collect()
    };
    let (xs, ys) = (places(mask.width, width), places(mask.height, height));
    let mut out = Vec::with_capacity(width * height);
    for (top, bottom, down) in ys {
        let row = |y: usize| &mask.data[y * mask.width..][..mask.width];
        let (top, bottom) = (row(top), row(bottom));
        out.extend(xs.iter().map(|&(a, b, along)| {
            let mix = |row: &[u8]| f32::from(row[a]) * (1.0 - along) + f32::from(row[b]) * along;
            (mix(top) * (1.0 - down) + mix(bottom) * down).round() as u8
        }));
    }
    out
}

/// What is within `reach` pixels of the solid parts of `mask`, in rows
/// `width` long, with a soft edge; `most` where it is all there.
fn around(mask: &[u8], width: usize, reach: f64, most: u8) -> Vec<u8> {
    let height = mask.len() / width;
    let far = ((width + height) * (width + height)) as f32;
    // How far each pixel is from a solid one, squared: down each column
    // first, and then along each row.
    let mut squared: Vec<f32> = mask.iter().map(|v| if *v >= 128 { 0.0 } else { far }).collect();
    let mut line = vec![0.0; width.max(height)];
    for x in 0..width {
        for y in 0..height {
            line[y] = squared[y * width + x];
        }
        for (y, d) in nearest(&line[..height]).into_iter().enumerate() {
            squared[y * width + x] = d;
        }
    }
    for row in squared.chunks_mut(width) {
        let found = nearest(row);
        row.copy_from_slice(&found);
    }
    squared.iter().map(|d| ((reach as f32 + 0.5 - d.sqrt()).clamp(0.0, 1.0) * f32::from(most)).round() as u8).collect()
}

/// For each place in `heights`, the least of the others' heights plus how far
/// off they are, squared (Felzenszwalb and Huttenlocher's distance
/// transform).
fn nearest(heights: &[f32]) -> Vec<f32> {
    let n = heights.len();
    // The places whose parabolas are lowest somewhere, and from where.
    let (mut lowest, mut from): (Vec<usize>, Vec<f32>) = (vec![0], vec![f32::NEG_INFINITY]);
    let bend = |i: usize| heights[i] + (i * i) as f32;
    for q in 1..n {
        loop {
            let p = *lowest.last().expect("the first is never left out");
            let meet = (bend(q) - bend(p)) / (2 * (q - p)) as f32;
            if meet > from[lowest.len() - 1] {
                lowest.push(q);
                from.push(meet);
                break;
            }
            lowest.pop();
            from.pop();
        }
    }
    let mut k = 0;
    (0..n)
        .map(|i| {
            while k + 1 < lowest.len() && from[k + 1] < i as f32 {
                k += 1;
            }
            let off = i as f32 - lowest[k] as f32;
            off * off + heights[lowest[k]]
        })
        .collect()
}

/// One colour, as solid as `alpha` has it, in the shape of `like`.
fn flat(alpha: Vec<u8>, width: usize, color: Color, like: &VideoFrame) -> VideoFrame {
    let [r, g, b] = [color.r, color.g, color.b].map(f64::from);
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let plane = |value: f64, width: usize, height: usize| Plane { data: vec![value.round().clamp(0.0, 255.0) as u8; width * height], stride: width as u32, width: width as u32, height: height as u32 };
    let height = alpha.len() / width;
    VideoFrame {
        planes: [plane(luma, width, height), plane((b - luma) / 1.8556 + 127.5, 2, 2), plane((r - luma) / 1.5748 + 127.5, 2, 2)],
        pts: like.pts,
        display_aspect: like.display_aspect,
        matrix: 0,
        full_range: true,
        alpha: Some(Plane { data: alpha, stride: width as u32, width: width as u32, height: height as u32 }),
    }
}

/// Whether what is cut out in `project` can be here. The preview does without
/// where it can't, which a finished file mustn't.
pub fn check(project: &Project) -> Result<(), String> {
    let mut seen = project.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.hidden).flat_map(|t| &t.clips);
    if !subject::AVAILABLE && seen.any(|c| project.cut_out(c).is_some()) { Err(subject::ONLY_ON_A_MAC.into()) } else { Ok(()) }
}

/// Whether the picture `clip` holds has a subject to cut out. `file` picks
/// the file to look at for one of the project's, such as its proxy.
pub fn finds(project: &Project, clip: &Clip, file: &dyn Fn(&Path) -> PathBuf) -> Result<bool, String> {
    if !project.can_cut_out(clip) {
        return Err("only an image or a held frame can be cut out".into());
    }
    let media = &project.media[&clip.media];
    let path = file(&media.path);
    let said = |e: decode::Error| e.to_string();
    let frame = if media.still {
        decode::still(&path).map_err(said)?
    } else {
        let (mut media, _) = decode::Media::open(&path).map_err(said)?;
        match media.seek(clip.source_in.as_secs_f64()).map_err(said)? {
            SeekResult::Exact(d) | SeekResult::Approximate(d) => decode::Converter::default().convert(&d).map_err(said)?,
            SeekResult::Nothing => return Ok(false),
        }
    };
    Ok(subject::mask(&frame)?.is_some())
}

/// Whether there is a subject to cut out of the picture `clip` holds. Looking
/// readies it for the preview, too.
#[tauri::command]
pub async fn cut_out_finds(workspace: State<'_, Workspace>, proxies: State<'_, ProxyState>, clip: ClipId) -> Result<bool, String> {
    let project = workspace.lock().session.project().clone();
    let (_, clip) = project.clip(clip).ok_or("that clip is gone")?;
    let clip = clip.clone();
    let proxy = project.media.get(&clip.media).and_then(|m| proxies.lookup(&m.path));
    let looked = tauri::async_runtime::spawn_blocking(move || finds(&project, &clip, &|path| proxy.clone().unwrap_or_else(|| path.into())));
    looked.await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_is_as_wide_all_round() {
        // One solid pixel, in the middle of 41 by 31.
        let mut mask = vec![0; 41 * 31];
        mask[15 * 41 + 20] = 255;
        let line = around(&mask, 41, 10.0, 200);
        for (i, v) in line.iter().enumerate() {
            let far = ((i % 41) as f64 - 20.0).hypot((i / 41) as f64 - 15.0);
            let want = ((10.5 - far).clamp(0.0, 1.0) * 200.0).round();
            assert!((f64::from(*v) - want).abs() <= 1.0, "{far} away: {v}, not {want}");
        }
        assert!(around(&[0; 64], 8, 3.0, 255).iter().all(|v| *v == 0), "nothing has no line");
    }

    #[test]
    fn a_mask_is_resized_in_place() {
        let half = Mask { width: 4, height: 2, data: vec![0, 0, 255, 255, 0, 0, 255, 255] };
        let big = resized(&half, 40, 20);
        assert!(big.chunks(40).all(|row| row[..15].iter().all(|v| *v == 0) && row[25..].iter().all(|v| *v == 255) && row.windows(2).all(|w| w[0] <= w[1])));
        // But for the slope it was given between them.
        let back = resized(&Mask { width: 40, height: 20, data: big }, 4, 2);
        assert!(back.iter().zip(&half.data).all(|(a, b)| a.abs_diff(*b) < 10), "{back:?}");
    }
}
