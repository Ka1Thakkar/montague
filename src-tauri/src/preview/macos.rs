//! A layer-backed `NSView` that sits *below* the transparent WKWebView, so the
//! wgpu surface shows through a transparent "hole" in the HTML while every
//! other part of the UI (including overlays drawn on top of the video) stays
//! in the webview. No frames ever cross the IPC bridge.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::{msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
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
    /// AppKit points on macOS), measured from the top-left corner of the page.
    ///
    /// `page_height` is the height the page is laid out in. The webview can
    /// run up under the title bar while the page starts below it, so the
    /// page's top is that far down from the webview's top.
    pub fn set_rect(&self, x: f64, y: f64, w: f64, h: f64, page_height: Option<f64>) {
        let Some(parent) = (unsafe { self.view.superview() }) else { return };
        let wf = self.webview.frame();
        let inset = page_height.map_or(0.0, |ph| (wf.size.height - ph).max(0.0));
        let flipped = parent.isFlipped();
        let origin_y = if flipped { wf.origin.y + inset + y } else { wf.origin.y + wf.size.height - inset - y - h };
        // Hold the distance from the top, as the page does, when the parent
        // resizes before the page sends a new rect. AppKit's default keeps
        // the distance from the bottom, which in an unflipped parent slides
        // the picture up under the header and leaves a gap below it.
        self.view.setAutoresizingMask(if flipped {
            NSAutoresizingMaskOptions::ViewMaxYMargin
        } else {
            NSAutoresizingMaskOptions::ViewMinYMargin
        });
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
