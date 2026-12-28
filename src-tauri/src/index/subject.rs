//! What a picture is of, such as the person in it, found with the system's
//! own finder to cut it out of what is behind it (see
//! [`crate::preview::cutout`]).

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use super::stills;
use crate::preview::VideoFrame;

/// Whether subjects can be found on this system.
pub const AVAILABLE: bool = cfg!(target_os = "macos");

/// Why not, where they can't be.
pub const ONLY_ON_A_MAC: &str = "cutting out the subject only works on a Mac so far";

/// How wide the picture looked at is at most, pixels.
const WIDTH: u32 = 1920;
/// How much of the picture the subject has to be for there to be one.
const LEAST: f64 = 0.002;
/// Masks kept, two megabytes or so each. The same frame is drawn at several
/// sizes, and again for every change to what is around it.
const KEPT: usize = 24;

/// How much of each part of a picture is its subject, 0 to 255, in rows from
/// the top. It covers the whole picture, at a size of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

/// The pictures looked at last, by what they hash to; `None` for one with no
/// subject.
static SEEN: Mutex<VecDeque<(u64, Option<Arc<Mask>>)>> = Mutex::new(VecDeque::new());

/// The subject of `picture`, or `None` when nothing in it stands out. The
/// first look since the app started takes seconds, and others a moment.
pub fn mask(picture: &VideoFrame) -> Result<Option<Arc<Mask>>, String> {
    if !AVAILABLE {
        return Err(ONLY_ON_A_MAC.into());
    }
    let jpeg = stills::jpeg(picture, WIDTH).map_err(|e| e.to_string())?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    jpeg.hash(&mut hasher);
    let key = hasher.finish();
    // Held while looking, so a picture wanted twice at once is looked at once.
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = seen.iter().position(|(k, _)| *k == key) {
        let known = seen.remove(i).expect("it was just found");
        seen.push_back(known.clone());
        return Ok(known.1);
    }
    let enough = |m: &Mask| m.data.iter().map(|v| f64::from(*v)).sum::<f64>() >= LEAST * 255.0 * m.data.len() as f64;
    let found = find(&jpeg)?.filter(enough).map(Arc::new);
    if seen.len() >= KEPT {
        seen.pop_front();
    }
    seen.push_back((key, found.clone()));
    Ok(found)
}

#[cfg(target_os = "macos")]
fn find(jpeg: &[u8]) -> Result<Option<Mask>, String> {
    use objc2::AnyThread;
    use objc2::runtime::AnyClass;
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSError};
    use objc2_vision::{VNGenerateForegroundInstanceMaskRequest, VNGeneratePersonSegmentationRequest, VNImageRequestHandler, VNRequest};

    let said = |e: objc2::rc::Retained<NSError>| e.localizedDescription().to_string();
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: no options are given, and the requests are used by this
        // thread only, which waits for them.
        unsafe {
            let handler = VNImageRequestHandler::initWithData_options(VNImageRequestHandler::alloc(), &NSData::with_bytes(jpeg), &NSDictionary::new());
            let ask = |request: &VNRequest| handler.performRequests_error(&NSArray::from_slice(&[request])).map_err(said);
            // Whatever the picture is of, with what a person holds: from
            // macOS 14.
            if AnyClass::get(c"VNGenerateForegroundInstanceMaskRequest").is_some() {
                let request = VNGenerateForegroundInstanceMaskRequest::new();
                ask(&request)?;
                let Some(found) = request.results().and_then(|r| r.firstObject()) else { return Ok(None) };
                let mask = found.generateScaledMaskForImageForInstances_fromRequestHandler_error(&found.allInstances(), &handler).map_err(said)?;
                return read(&mask).map(Some);
            }
            // People only.
            let request = VNGeneratePersonSegmentationRequest::new();
            ask(&request)?;
            request.results().and_then(|r| r.firstObject()).map(|found| read(&found.pixelBuffer())).transpose()
        }
    })
}

/// The values in `buffer`, a byte or a float from 0 to 1 for each pixel.
#[cfg(target_os = "macos")]
fn read(buffer: &objc2_core_video::CVPixelBuffer) -> Result<Mask, String> {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
        CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_OneComponent8, kCVPixelFormatType_OneComponent32Float,
    };
    let unread = || "the subject that was found couldn't be read".to_string();
    let (width, height, stride) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer), CVPixelBufferGetBytesPerRow(buffer));
    let format = CVPixelBufferGetPixelFormatType(buffer);
    let float = format == kCVPixelFormatType_OneComponent32Float;
    if width == 0 || height == 0 || !(float || format == kCVPixelFormatType_OneComponent8) {
        return Err(unread());
    }
    // SAFETY: it is locked while it is read, and only its own rows are, as
    // the kind of number it says they hold.
    unsafe {
        if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return Err(unread());
        }
        let base = CVPixelBufferGetBaseAddress(buffer).cast::<u8>().cast_const();
        let mut data = Vec::with_capacity(width * height);
        if !base.is_null() {
            for y in 0..height {
                let row = base.add(y * stride);
                if float {
                    data.extend(std::slice::from_raw_parts(row.cast::<f32>(), width).iter().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8));
                } else {
                    data.extend_from_slice(std::slice::from_raw_parts(row, width));
                }
            }
        }
        CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        if data.is_empty() { Err(unread()) } else { Ok(Mask { width, height, data }) }
    }
}

#[cfg(not(target_os = "macos"))]
fn find(_: &[u8]) -> Result<Option<Mask>, String> {
    Err(ONLY_ON_A_MAC.into())
}
