//! Still pictures for agents: a frame as a small JPEG, so an agent can look
//! at the footage. Montague has no vision model of its own.

use std::path::Path;
use std::sync::Arc;

use ffmpeg::format::Pixel;
use ffmpeg::software::scaling;
use ffmpeg::{Rational, codec, encoder, frame};
use ffmpeg_next as ffmpeg;

use crate::preview::decode::{self, Converter, Error, SeekResult};
use crate::preview::timeline_video::TimelineVideo;
use crate::preview::renderer::Compositor;
use crate::preview::{Picture, VideoFrame};
use crate::project::Project;

/// JPEG quality scale: 2 is best, 31 worst.
const QUALITY: usize = 4;

/// What one lambda unit is in FFmpeg's quality scale (`FF_QP2LAMBDA`).
const QP2LAMBDA: usize = 118;

/// The frame on screen at media time `t` (seconds) of the file at `path`.
pub fn media_frame(path: &Path, t: f64) -> Result<VideoFrame, Error> {
    decode::init()?;
    let (mut media, _) = decode::Media::open(path)?;
    if media.is_still() {
        return decode::still(path);
    }
    let decoded = match media.seek(t.clamp(0.0, media.duration.max(0.0)))? {
        SeekResult::Exact(d) | SeekResult::Approximate(d) => d,
        SeekResult::Nothing => return Err(Error::StreamNotFound),
    };
    Converter::default().convert(&decoded)
}

/// The timeline's picture at each of `times` (seconds), as the preview shows
/// it from the original files.
pub fn timeline_pictures(project: Arc<Project>, times: &[f64]) -> Result<Vec<Arc<Picture>>, Error> {
    decode::init()?;
    let mut video = TimelineVideo::new(project);
    times
        .iter()
        .map(|&t| {
            Ok(video.seek(t, &|| false)?.ok_or(Error::StreamNotFound)?.picture)
        })
        .collect()
}

/// `pictures`, all of one timeline, as JPEGs at most `max_width` pixels wide.
pub fn picture_jpegs(pictures: &[Arc<Picture>], max_width: u32) -> Result<Vec<Vec<u8>>, String> {
    let mut compositor: Option<Compositor> = None;
    pictures
        .iter()
        .map(|picture| {
            // Only a frame of the timeline's own shape is the whole picture.
            let whole = picture.plain().filter(|f| (f.display_aspect / picture.aspect - 1.0).abs() < 0.01);
            if let Some(frame) = whole {
                return jpeg(frame, max_width).map_err(|e| e.to_string());
            }
            if picture.layers.is_empty() {
                return jpeg(&VideoFrame::black(picture.aspect), max_width).map_err(|e| e.to_string());
            }
            let width = even(f64::from(max_width.max(16)));
            let height = even(f64::from(width) / picture.aspect);
            if compositor.is_none() {
                compositor = Some(Compositor::new(width, height)?);
            }
            let drawn = drawn(compositor.as_mut().expect("made above"), picture.clone(), width, height)?;
            image(&drawn, ImageKind::Jpeg { quality: QUALITY }).map_err(|e| e.to_string())
        })
        .collect()
}

/// `picture` drawn `width` by `height` pixels, as BGRA.
pub fn draw(picture: Arc<Picture>, width: u32, height: u32) -> Result<frame::Video, String> {
    drawn(&mut Compositor::new(width, height)?, picture, width, height)
}

fn drawn(compositor: &mut Compositor, picture: Arc<Picture>, width: u32, height: u32) -> Result<frame::Video, String> {
    let image = compositor.draw(picture)?;
    let mut drawn = frame::Video::new(Pixel::BGRA, width, height);
    image.copy_into(&mut drawn);
    Ok(drawn)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    /// 2 is the best quality, 31 the worst.
    Jpeg { quality: usize },
    Png,
}

/// A drawn picture (see [`draw`]) as an image file's bytes.
pub fn image(drawn: &frame::Video, kind: ImageKind) -> Result<Vec<u8>, Error> {
    let (width, height) = (drawn.width(), drawn.height());
    match kind {
        ImageKind::Jpeg { quality } => {
            let mut out = frame::Video::empty();
            crate::export::rgb_scaler((width, height), Pixel::YUVJ420P, (width, height), false, true)?.run(drawn, &mut out)?;
            encode(out, codec::Id::MJPEG, quality)
        }
        ImageKind::Png => {
            let mut out = frame::Video::new(Pixel::RGB24, width, height);
            let (from, to) = (drawn.stride(0), out.stride(0));
            for (to, from) in out.data_mut(0).chunks_mut(to).zip(drawn.data(0).chunks(from)) {
                for (to, from) in to.as_chunks_mut::<3>().0.iter_mut().zip(from.as_chunks::<4>().0).take(width as usize) {
                    *to = [from[2], from[1], from[0]];
                }
            }
            encode(out, codec::Id::PNG, 0)
        }
    }
}

fn even(x: f64) -> u32 {
    ((x / 2.0).round() as u32).max(1) * 2
}

/// `picture` as a JPEG at most `max_width` pixels wide, in its display
/// shape (non-square pixels made square).
pub fn jpeg(picture: &VideoFrame, max_width: u32) -> Result<Vec<u8>, Error> {
    let (w, h) = (picture.planes[0].width, picture.planes[0].height);
    let aspect = if picture.display_aspect > 0.0 { picture.display_aspect } else { f64::from(w) / f64::from(h) };
    let out_w = even((f64::from(h) * aspect).min(f64::from(max_width.max(16))));
    let out_h = even(f64::from(out_w) / aspect);

    let format = if picture.full_range { Pixel::YUVJ420P } else { Pixel::YUV420P };
    let mut src = frame::Video::new(format, w, h);
    for (i, plane) in picture.planes.iter().enumerate() {
        let dst_stride = src.stride(i);
        let row = plane.width as usize;
        let data = src.data_mut(i);
        for y in 0..plane.height as usize {
            let from = &plane.data[y * plane.stride as usize..][..row];
            data[y * dst_stride..][..row].copy_from_slice(from);
        }
    }
    let mut scaler = scaling::Context::get(format, w, h, Pixel::YUVJ420P, out_w, out_h, scaling::Flags::BICUBIC)?;
    // JPEG is BT.601; HD footage is BT.709. Tell the scaler both, so the
    // colours come through.
    // SAFETY: the context is valid for the call, and the coefficient tables
    // are FFmpeg's own statics.
    unsafe {
        use ffmpeg::ffi::{SWS_CS_ITU601, SWS_CS_ITU709, sws_getCoefficients, sws_setColorspaceDetails};
        let from = sws_getCoefficients(if picture.matrix == 0 { SWS_CS_ITU709 } else { SWS_CS_ITU601 });
        let to = sws_getCoefficients(SWS_CS_ITU601);
        sws_setColorspaceDetails(scaler.as_mut_ptr(), from, i32::from(picture.full_range), to, 1, 0, 1 << 16, 1 << 16);
    }
    let mut out = frame::Video::empty();
    scaler.run(&src, &mut out)?;
    encode(out, codec::Id::MJPEG, QUALITY)
}

/// A picture as an image file: full-range BT.601 as a JPEG of some quality, or
/// RGB as a PNG.
fn encode(mut out: frame::Video, id: codec::Id, quality: usize) -> Result<Vec<u8>, Error> {
    let codec = encoder::find(id).ok_or(Error::EncoderNotFound)?;
    let mut video = codec::context::Context::new_with_codec(codec).encoder().video()?;
    video.set_width(out.width());
    video.set_height(out.height());
    video.set_format(out.format());
    video.set_time_base(Rational(1, 1));
    video.set_flags(codec::Flags::QSCALE);
    video.set_global_quality((quality * QP2LAMBDA) as i32);
    let mut video = video.open()?;
    out.set_quality(quality * QP2LAMBDA);
    out.set_pts(Some(0));
    video.send_frame(&out)?;
    video.send_eof()?;
    let mut packet = ffmpeg::Packet::empty();
    let mut bytes = Vec::new();
    while video.receive_packet(&mut packet).is_ok() {
        bytes.extend_from_slice(packet.data().unwrap_or_default());
    }
    if bytes.is_empty() {
        return Err(Error::Bug);
    }
    Ok(bytes)
}

/// Standard base64, for sending pictures over MCP.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }
}
