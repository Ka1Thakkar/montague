//! A layer-backed `NSView` that sits *below* the transparent WKWebView, so the
//! wgpu surface shows through a transparent "hole" in the HTML while every
//! other part of the UI (including overlays drawn on top of the video) stays
//! in the webview. No frames ever cross the IPC bridge.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::{msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::NSView;
use objc2_foundation::{NSPoint, NSRect, NSSize};

/// `NSWindowOrderingMode::NSWindowBelow`.
const NS_WINDOW_BELOW: isize = -1;

pub struct NativeView {
    view: Retained<NSView>,
    webview: Retained<NSView>,
}

thread_local! {
    /// AppKit objects are main-thread-only, so the view lives in a main-thread
    /// thread-local and is reached through `run_on_main_thread`.
    static VIEW: RefCell<Option<NativeView>> = const { RefCell::new(None) };
}

impl NativeView {
    /// Creates the preview view and inserts it directly beneath the webview.
    ///
    /// # Safety
    /// `webview` must be a valid `WKWebView` pointer, and this must run on the
    /// main thread.
    pub unsafe fn insert_below(webview: *mut c_void, mtm: MainThreadMarker) -> Result<Self, String> {
        let webview: Retained<NSView> = unsafe { Retained::retain(webview.cast()) }
            .ok_or("null webview pointer")?;
        let parent = unsafe { webview.superview() }.ok_or("webview has no superview")?;

        let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        view.setWantsLayer(true);
        let _: () = unsafe {
            msg_send![&parent, addSubview: &*view, positioned: NS_WINDOW_BELOW, relativeTo: &*webview]
        };
        Ok(Self { view, webview })
    }

    /// Moves the view beneath another webview, such as one in a window of
    /// its own. Its layer (and the wgpu surface drawing into it) comes along.
    ///
    /// # Safety
    /// `webview` must be a valid `WKWebView` pointer, and this must run on the
    /// main thread.
    pub unsafe fn move_below(&mut self, webview: *mut c_void) -> Result<(), String> {
        let webview: Retained<NSView> = unsafe { Retained::retain(webview.cast()) }.ok_or("null webview pointer")?;
        let parent = unsafe { webview.superview() }.ok_or("webview has no superview")?;
        // Kept alive by `self.view` while it is out of any superview.
        self.view.removeFromSuperview();
        let _: () = unsafe { msg_send![&parent, addSubview: &*self.view, positioned: NS_WINDOW_BELOW, relativeTo: &*webview] };
        self.webview = webview;
        Ok(())
    }

    pub fn ns_view_ptr(&self) -> NonNull<c_void> {
        NonNull::from(&*self.view).cast()
    }

    /// Positions the view over a rect given in webview CSS pixels (which are
    /// AppKit points on macOS), measured from the webview's top-left corner.
    pub fn set_rect(&self, x: f64, y: f64, w: f64, h: f64) {
        let Some(parent) = (unsafe { self.view.superview() }) else { return };
        let wf = self.webview.frame();
        let origin_y = if parent.isFlipped() {
            wf.origin.y + y
        } else {
            wf.origin.y + wf.size.height - y - h
        };
        self.view.setFrame(NSRect::new(
            NSPoint::new(wf.origin.x + x, origin_y),
            NSSize::new(w.max(0.0), h.max(0.0)),
        ));
    }

    pub fn install(self) {
        VIEW.with(|v| *v.borrow_mut() = Some(self));
    }

    /// Runs `f` against the installed view. Must be called on the main thread.
    pub fn with<R>(f: impl FnOnce(&NativeView) -> R) -> Option<R> {
        VIEW.with(|v| v.borrow().as_ref().map(f))
    }

    /// As [`NativeView::with`], able to change it.
    pub fn with_mut<R>(f: impl FnOnce(&mut NativeView) -> R) -> Option<R> {
        VIEW.with(|v| v.borrow_mut().as_mut().map(f))
    }
}
