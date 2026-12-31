//! What the screen shows and what the computer plays, from macOS's own
//! recorder: the picker for a screen or a window, and the stream of one.

use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::frame;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{AnyThread, ClassType, DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::NSCursor;
use objc2_core_audio_types::AudioBufferList;
use objc2_core_foundation::{CFDictionary, CFString, CGRect};
use objc2_core_graphics::{CGEvent, CGEventSource, CGEventSourceStateID, CGEventType, CGRectMakeWithDictionaryRepresentation, kCGColorSpaceSRGB};
use objc2_core_media::{CMClock, CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSOperatingSystemVersion, NSProcessInfo, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCContentSharingPicker, SCContentSharingPickerConfiguration, SCContentSharingPickerMode, SCContentSharingPickerObserver, SCFrameStatus, SCStream, SCStreamConfiguration,
    SCStreamDelegate, SCStreamOutput, SCStreamOutputType,
};

use super::movie::{FPS, SAMPLE_RATE};
use super::pointer::{Area, Button, Shape};

/// The largest picture the Mac's own H.264 encoder takes.
const WIDEST: f64 = 4096.0;
const TALLEST: f64 = 2304.0;

/// Whether this Mac can: its picker came with macOS 14.
pub fn available() -> bool {
    NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion { majorVersion: 14, minorVersion: 0, patchVersion: 0 })
}

/// A screen or window the user chose.
pub struct Picked(Retained<SCContentFilter>);

// SAFETY: a filter doesn't change once it is made.
unsafe impl Send for Picked {}

impl Picked {
    /// The size to record it at, pixels.
    pub fn size(&self) -> (u32, u32) {
        // SAFETY: plain getters, there since macOS 14.
        let (rect, scale) = unsafe { (self.0.contentRect(), f64::from(self.0.pointPixelScale())) };
        fit(rect.size.width * scale, rect.size.height * scale)
    }

    /// How large a point of the screen is, as a part of its height.
    pub fn point(&self) -> f64 {
        // SAFETY: as above.
        1.0 / unsafe { self.0.contentRect() }.size.height.max(1.0)
    }

    fn area(&self) -> Area {
        // SAFETY: as above.
        let rect = unsafe { self.0.contentRect() };
        Area { screen: sides(rect), picture: [0.0, 0.0, 1.0, 1.0] }
    }
}

/// `width` by `height`, or as near as the encoder takes, in even numbers.
fn fit(width: f64, height: f64) -> (u32, u32) {
    let scale = (WIDEST / width.max(1.0)).min(TALLEST / height.max(1.0)).min(1.0);
    let even = |v: f64| ((v * scale / 2.0).round() as u32 * 2).max(2);
    (even(width), even(height))
}

fn sides(r: CGRect) -> [f64; 4] {
    [r.origin.x, r.origin.y, r.size.width, r.size.height]
}

type Chosen = Box<dyn FnOnce(Result<Option<Picked>, String>) + Send>;

define_class!(
    // SAFETY: NSObject can be subclassed freely, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "MontagueScreenChooser"]
    #[ivars = Mutex<Option<Chosen>>]
    struct Chooser;

    unsafe impl NSObjectProtocol for Chooser {}

    unsafe impl SCContentSharingPickerObserver for Chooser {
        #[unsafe(method(contentSharingPicker:didCancelForStream:))]
        unsafe fn cancelled(&self, _: &SCContentSharingPicker, _: Option<&SCStream>) {
            self.tell(Ok(None));
        }

        #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
        unsafe fn chose(&self, _: &SCContentSharingPicker, filter: &SCContentFilter, _: Option<&SCStream>) {
            // SAFETY: it is retained, as it is used after this returns.
            let filter = unsafe { Retained::retain(std::ptr::from_ref(filter).cast_mut()) };
            self.tell(Ok(filter.map(Picked)));
        }

        #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
        unsafe fn failed(&self, error: &NSError) {
            self.tell(Err(said(error)));
        }
    }
);

impl Chooser {
    fn tell(&self, what: Result<Option<Picked>, String>) {
        if let Some(then) = self.ivars().lock().unwrap_or_else(|e| e.into_inner()).take() {
            then(what);
        }
    }
}

/// The picker that is open, which holds on to whom it tells.
pub struct Picker(Retained<Chooser>);

// SAFETY: it is only used on the main thread, and what it holds is locked.
unsafe impl Send for Picker {}

impl Picker {
    /// Opens the system's picker. `then` is told what was chosen, or `None`
    /// when it was closed. On the main thread.
    pub fn open(then: impl FnOnce(Result<Option<Picked>, String>) + Send + 'static) -> Picker {
        let this = Chooser::alloc().set_ivars(Mutex::new(Some(Box::new(then) as Chosen)));
        // SAFETY: NSObject's init, and the picker is asked on the main thread
        // on a macOS that has it (see `available`).
        unsafe {
            let chooser: Retained<Chooser> = msg_send![super(this), init];
            let picker = SCContentSharingPicker::sharedPicker();
            let settings = SCContentSharingPickerConfiguration::new();
            settings.setAllowedPickerModes(SCContentSharingPickerMode::SingleWindow | SCContentSharingPickerMode::SingleDisplay);
            settings.setAllowsChangingSelectedContent(false);
            picker.setDefaultConfiguration(&settings);
            picker.addObserver(ProtocolObject::from_ref(&*chooser));
            picker.setActive(true);
            picker.present();
            Picker(chooser)
        }
    }

    /// Puts it away. On the main thread, once the recording is over: until
    /// then macOS shows what is recorded with it.
    pub fn close(self) {
        // SAFETY: as in `open`.
        unsafe {
            let picker = SCContentSharingPicker::sharedPicker();
            picker.removeObserver(ProtocolObject::from_ref(&*self.0));
            picker.setActive(false);
        }
    }
}

/// What comes in while recording.
pub enum Event {
    /// What the screen shows from then on, and where that is.
    Picture(Instant, frame::Video, Area),
    /// Left and right in turn, and when the first of it was heard.
    Sound(Instant, Vec<f32>),
    /// The system or the user ended it, such as by closing the window.
    Ended(String),
}

struct Hears {
    /// The size of its pictures, pixels.
    size: (u32, u32),
    /// Until the frames say where the window is.
    area: Area,
    /// Whether there is room for another picture.
    room: Box<dyn Fn() -> bool + Send + Sync>,
    tell: Box<dyn Fn(Event) + Send + Sync>,
}

define_class!(
    // SAFETY: NSObject can be subclassed freely, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "MontagueScreenListener"]
    #[ivars = Hears]
    struct Listener;

    unsafe impl NSObjectProtocol for Listener {}

    unsafe impl SCStreamOutput for Listener {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn got(&self, _: &SCStream, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
            let hears = self.ivars();
            let event = match kind {
                SCStreamOutputType::Screen if (hears.room)() => picture(buffer, hears),
                SCStreamOutputType::Audio => sound(buffer),
                _ => None,
            };
            if let Some(event) = event {
                (hears.tell)(event);
            }
        }
    }

    unsafe impl SCStreamDelegate for Listener {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn stopped(&self, _: &SCStream, error: &NSError) {
            (self.ivars().tell)(Event::Ended(said(error)));
        }
    }
);

/// A screen or window being recorded.
pub struct Capture {
    stream: Retained<SCStream>,
    _listener: Retained<Listener>,
}

// SAFETY: a stream can be used from any thread.
unsafe impl Send for Capture {}

impl Capture {
    /// Starts one, at this size. `room` says whether to take another picture,
    /// and `tell` gets what comes in, on threads of the system's.
    pub fn start(picked: &Picked, size: (u32, u32), sound: bool, room: impl Fn() -> bool + Send + Sync + 'static, tell: impl Fn(Event) + Send + Sync + 'static) -> Result<Capture, String> {
        let hears = Hears { size, area: picked.area(), room: Box::new(room), tell: Box::new(tell) };
        // SAFETY: the settings are of the kinds the system documents, and all
        // there since macOS 14 or before.
        unsafe {
            let listener: Retained<Listener> = msg_send![super(Listener::alloc().set_ivars(hears)), init];
            let settings = SCStreamConfiguration::new();
            settings.setWidth(size.0 as usize);
            settings.setHeight(size.1 as usize);
            settings.setMinimumFrameInterval(CMTime::new(1, FPS));
            settings.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            settings.setColorMatrix(&CFString::from_static_str("ITU_R_709_2"));
            settings.setColorSpaceName(kCGColorSpaceSRGB);
            settings.setScalesToFit(true);
            // It is drawn from the pointer file (see pointer.rs).
            settings.setShowsCursor(false);
            settings.setIgnoreShadowsSingleWindow(true);
            settings.setShouldBeOpaque(true);
            settings.setQueueDepth(8);
            settings.setCapturesAudio(sound);
            settings.setExcludesCurrentProcessAudio(true);
            settings.setSampleRate(SAMPLE_RATE as isize);
            settings.setChannelCount(2);

            let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &picked.0, &settings, Some(ProtocolObject::from_ref(&*listener)));
            let add = |kind, name| {
                let queue = DispatchQueue::new(name, None);
                stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*listener), kind, Some(&queue)).map_err(|e| said(&e))
            };
            add(SCStreamOutputType::Screen, "dev.montague.screen")?;
            if sound {
                add(SCStreamOutputType::Audio, "dev.montague.sound")?;
            }
            wait(|done| stream.startCaptureWithCompletionHandler(Some(done)))?;
            Ok(Capture { stream, _listener: listener })
        }
    }

    /// Stops it. Nothing more comes in after this.
    pub fn stop(self) {
        // SAFETY: stopping one that has stopped is an error, and no more.
        let _ = wait(|done| unsafe { self.stream.stopCaptureWithCompletionHandler(Some(done)) });
    }
}

/// Asks for something that says later whether it worked, and waits for that.
fn wait(ask: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let done = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: null, or an error that lives as long as the call.
        let _ = tx.send(unsafe { error.as_ref() }.map_or(Ok(()), |e| Err(said(e))));
    });
    ask(&done);
    rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| Err("macOS didn't answer".into()))
}

fn said(error: &NSError) -> String {
    error.localizedDescription().to_string()
}

/// When something the system says happened at `time` did.
fn moment(time: CMTime) -> Instant {
    // SAFETY: reads a clock. Its times are of the clock that `Instant` reads.
    let ago = unsafe { CMClock::host_time_clock().time().seconds() - time.seconds() };
    let now = Instant::now();
    match Duration::try_from_secs_f64(ago.abs()) {
        Ok(by) if ago >= 0.0 => now.checked_sub(by).unwrap_or(now),
        Ok(by) => now + by,
        Err(_) => now,
    }
}

/// The picture in `buffer`, unless nothing changed.
fn picture(buffer: &CMSampleBuffer, hears: &Hears) -> Option<Event> {
    // SAFETY: getters on a buffer the system gave.
    let (about, image, time) = unsafe { (buffer.sample_attachments_array(false)?, buffer.image_buffer(), buffer.presentation_time_stamp()) };
    // SAFETY: the two are the same thing under two names, and Apple documents
    // what is in it: a dictionary for each sample, with these keys.
    let about = unsafe { &*std::ptr::from_ref(&*about).cast::<NSArray<NSDictionary<NSString, AnyObject>>>() }.firstObject()?;
    let number = |key: &str| about.objectForKey(&NSString::from_str(key)).and_then(|v| v.downcast::<NSNumber>().ok());
    // Written out, as the names for them would keep Montague from opening on
    // a macOS without them.
    if number("SCStreamUpdateFrameStatus")?.integerValue() != SCFrameStatus::Complete.0 {
        return None;
    }
    let rect = |key: &str| {
        let value = about.objectForKey(&NSString::from_str(key))?;
        let mut rect = CGRect::default();
        // SAFETY: Apple documents both as rectangles written as dictionaries.
        let read = unsafe { CGRectMakeWithDictionaryRepresentation(Some(&*Retained::as_ptr(&value).cast::<CFDictionary>()), &mut rect) };
        read.then_some(rect)
    };
    let mut area = hears.area;
    if let Some(on_screen) = rect("SCStreamUpdateFrameScreenRect").filter(|r| r.size.width > 0.0 && r.size.height > 0.0) {
        area.screen = sides(on_screen);
    }
    if let (Some(within), Some(scale)) = (rect("SCStreamUpdateFrameContentRect"), number("SCStreamUpdateFrameDisplayResolution")) {
        let scale = scale.doubleValue();
        let (w, h) = (f64::from(hears.size.0), f64::from(hears.size.1));
        let [x, y, width, height] = sides(within);
        let parts = [x * scale / w, y * scale / h, width * scale / w, height * scale / h];
        if parts[2] > 0.0 && parts[3] > 0.0 && parts[0] + parts[2] < 1.01 && parts[1] + parts[3] < 1.01 {
            area.picture = parts;
        }
    }
    Some(Event::Picture(moment(time), copy(&*image?, hears.size)?, area))
}

/// A copy of the pixels in `image`, so the system has its buffer back.
fn copy(image: &CVPixelBuffer, (width, height): (u32, u32)) -> Option<frame::Video> {
    if CVPixelBufferGetPixelFormatType(image) != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange {
        return None;
    }
    let mut out = frame::Video::new(Pixel::NV12, width, height);
    out.set_color_space(ffmpeg_next::color::Space::BT709);
    out.set_color_range(ffmpeg_next::color::Range::MPEG);
    // SAFETY: it is locked while it is read, and only rows it says it has
    // are, as far as it says they go.
    unsafe {
        if CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let mut whole = true;
        for plane in 0..2 {
            let base = CVPixelBufferGetBaseAddressOfPlane(image, plane).cast::<u8>().cast_const();
            let (from, rows) = (CVPixelBufferGetBytesPerRowOfPlane(image, plane), CVPixelBufferGetHeightOfPlane(image, plane));
            // The second has colour, two bytes for every two pixels.
            let (length, wanted) = (width as usize, height as usize >> plane);
            if base.is_null() || from < length || rows < wanted {
                whole = false;
                break;
            }
            let to = out.stride(plane);
            for (y, row) in out.data_mut(plane).chunks_mut(to).take(wanted).enumerate() {
                row[..length].copy_from_slice(std::slice::from_raw_parts(base.add(y * from), length));
            }
        }
        CVPixelBufferUnlockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly);
        whole.then_some(out)
    }
}

/// The sound in `buffer`.
fn sound(buffer: &CMSampleBuffer) -> Option<Event> {
    // SAFETY: the list is as large as the system asks for, and what its
    // buffers point to is kept by `block`, which is let go after the copy.
    // They hold floating point samples, as the stream always gives.
    unsafe {
        let mut size = 0;
        buffer.audio_buffer_list_with_retained_block_buffer(&mut size, std::ptr::null_mut(), 0, None, None, 0, std::ptr::null_mut());
        if size < size_of::<AudioBufferList>() {
            return None;
        }
        let mut room = vec![0u64; size.div_ceil(8)];
        let list = room.as_mut_ptr().cast::<AudioBufferList>();
        let mut block = std::ptr::null_mut();
        let status = buffer.audio_buffer_list_with_retained_block_buffer(std::ptr::null_mut(), list, size, None, None, 0, &mut block);
        let _block = NonNull::new(block).map(|b| objc2_core_foundation::CFRetained::from_raw(b));
        if status != 0 {
            return None;
        }
        let buffers = std::slice::from_raw_parts((&raw const (*list).mBuffers).cast::<objc2_core_audio_types::AudioBuffer>(), (*list).mNumberBuffers as usize);
        let samples = |b: &objc2_core_audio_types::AudioBuffer| {
            if b.mData.is_null() { &[][..] } else { std::slice::from_raw_parts(b.mData.cast::<f32>().cast_const(), b.mDataByteSize as usize / 4) }
        };
        let both = match buffers {
            [one] if one.mNumberChannels == 2 => samples(one).to_vec(),
            [one] => samples(one).iter().flat_map(|s| [*s, *s]).collect(),
            [left, right, ..] => samples(left).iter().zip(samples(right)).flat_map(|(l, r)| [*l, *r]).collect(),
            [] => return None,
        };
        Some(Event::Sound(moment(buffer.presentation_time_stamp()), both))
    }
}

/// Where the pointer is on the screen, in points. Needs no permission.
pub fn pointer() -> (f64, f64) {
    let at = CGEvent::location(CGEvent::new(None).as_deref());
    (at.x, at.y)
}

/// What the pointer looks like now; `None` when macOS doesn't tell, as Apple
/// says a later one won't.
pub fn shape() -> Option<Shape> {
    // Threads that aren't the system's have no pool of their own.
    autoreleasepool(|_| {
        #[allow(deprecated)]
        let now = NSCursor::currentSystemCursor()?;
        let look = look(&now);
        if look.0 <= 1.0 {
            return Some(Shape::Hidden);
        }
        // An app gives its own copy, so by size and by the place that points,
        // which are different for each of these.
        static KNOWN: OnceLock<Vec<(Shape, Look)>> = OnceLock::new();
        let known = KNOWN.get_or_init(|| {
            // Asked for so that one macOS doesn't have is none, not a panic,
            // which would end the pointer's file there.
            let named = |shape: Shape, name: Sel| {
                // SAFETY: they are all getters of the class, or missing.
                let there: bool = unsafe { msg_send![NSCursor::class(), respondsToSelector: name] };
                // SAFETY: as above, and they give a cursor or null.
                let cursor: Option<Retained<NSCursor>> = if there { unsafe { msg_send![NSCursor::class(), performSelector: name] } } else { None };
                cursor.map(|c| (shape, self::look(&c)))
            };
            [
                named(Shape::Text, sel!(IBeamCursor)),
                named(Shape::Hand, sel!(pointingHandCursor)),
                named(Shape::Grab, sel!(closedHandCursor)),
                named(Shape::Grab, sel!(openHandCursor)),
                named(Shape::Cross, sel!(crosshairCursor)),
                named(Shape::Across, sel!(resizeLeftRightCursor)),
                named(Shape::Down, sel!(resizeUpDownCursor)),
            ]
            .into_iter()
            .flatten()
            .collect()
        });
        Some(known.iter().find(|(_, l)| *l == look).map_or(Shape::Arrow, |(shape, _)| *shape))
    })
}

/// A cursor's width and height, and the place in it that points.
type Look = (f64, f64, f64, f64);

fn look(c: &NSCursor) -> Look {
    let (size, hot) = (c.image().size(), c.hotSpot());
    (size.width, size.height, hot.x, hot.y)
}

/// Counts presses of the mouse's buttons. Only how many there were is asked
/// for, which needs no permission, and none are missed between looks.
pub struct Presses([u32; 2]);

impl Presses {
    pub fn new() -> Presses {
        Presses(Self::counts())
    }

    fn counts() -> [u32; 2] {
        [CGEventType::LeftMouseDown, CGEventType::RightMouseDown].map(|kind| CGEventSource::counter_for_event_type(CGEventSourceStateID::CombinedSessionState, kind))
    }

    /// Those since the last look.
    pub fn since(&mut self) -> Vec<Button> {
        let now = Self::counts();
        let before = std::mem::replace(&mut self.0, now);
        let new = |i: usize| now[i].wrapping_sub(before[i]).min(4) as usize;
        std::iter::repeat_n(Button::Left, new(0)).chain(std::iter::repeat_n(Button::Right, new(1))).collect()
    }
}

/// Keeps the Mac awake, and Montague at full speed while it is hidden.
pub struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: it is only a token, given back once.
unsafe impl Send for Awake {}

impl Awake {
    pub fn new() -> Awake {
        use objc2_foundation::NSActivityOptions as Options;
        let options = Options::UserInitiated | Options::LatencyCritical | Options::IdleDisplaySleepDisabled;
        Awake(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &NSString::from_str("Recording the screen")))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: it is the one `new` was given.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_screens_are_made_to_fit_the_encoder() {
        assert_eq!(fit(3024.0, 1964.0), (3024, 1964));
        assert_eq!(fit(1201.0, 799.0), (1202, 800));
        // 5K and 6K, in the same shape.
        assert_eq!(fit(5120.0, 2880.0), (4096, 2304));
        let (w, h) = fit(6016.0, 3384.0);
        assert!(w <= 4096 && h <= 2304 && (f64::from(w) / f64::from(h) - 6016.0 / 3384.0).abs() < 0.002);
    }

    #[test]
    fn the_names_written_out_are_the_systems() {
        use objc2_screen_capture_kit::{SCStreamFrameInfoContentRect, SCStreamFrameInfoScaleFactor, SCStreamFrameInfoScreenRect, SCStreamFrameInfoStatus};
        // SAFETY: strings that are always there on the macOS the tests run on.
        let names = unsafe { [SCStreamFrameInfoStatus, SCStreamFrameInfoScreenRect, SCStreamFrameInfoContentRect, SCStreamFrameInfoScaleFactor].map(|n| n.to_string()) };
        assert_eq!(names, ["SCStreamUpdateFrameStatus", "SCStreamUpdateFrameScreenRect", "SCStreamUpdateFrameContentRect", "SCStreamUpdateFrameDisplayResolution"]);
    }

    #[test]
    fn the_pointer_can_be_asked_for() {
        let (x, y) = pointer();
        assert!(x.is_finite() && y.is_finite());
        assert!(Presses::new().since().len() < 5);
    }

    #[test]
    #[ignore = "needs a screen, and somebody to move the pointer about"]
    fn what_the_pointer_looks_like() {
        // SAFETY: the getter of the app there is in every process with windows,
        // without which macOS has no text pointer to compare with.
        let _: Retained<AnyObject> = unsafe { msg_send![objc2::class!(NSApplication), sharedApplication] };
        for _ in 0..20 {
            let from = Instant::now();
            println!("{:?} in {:?}", shape(), from.elapsed());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
