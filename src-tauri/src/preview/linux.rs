//! The preview on Linux: a `GtkDrawingArea` under the transparent WebKitGTK
//! webview, in a `GtkOverlay` that takes the webview's place in its window.
//! The renderer draws offscreen with wgpu and hands each picture here; the
//! drawing area paints it, with Cairo, into the rect the UI keeps clear for it.
//!
//! Being an ordinary GTK widget, it needs no X11 child window or Wayland
//! subsurface, so it works the same under either.
//!
//! GTK is single-threaded: everything but [`show`] runs on the main thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;

use gtk::prelude::*;
use gtk::{cairo, glib};

use super::renderer::Image;

#[derive(Default)]
struct Views {
    /// The drawing area under each window's webview, by window label.
    areas: HashMap<String, gtk::DrawingArea>,
    /// The window the picture is in.
    host: String,
    /// Where the picture goes, in the webview's CSS pixels (which are GTK's
    /// logical pixels).
    rect: (f64, f64, f64, f64),
    picture: Option<cairo::ImageSurface>,
}

thread_local! {
    static VIEWS: RefCell<Views> = RefCell::new(Views { host: "main".into(), ..Default::default() });
}

/// The latest picture from the render thread, waiting for the main thread.
/// A newer picture replaces one not yet picked up.
static PENDING: Mutex<Option<Image>> = Mutex::new(None);

/// Puts a drawing area under `webview`, the webview of window `label`, by
/// moving the webview into an overlay over the area. Does nothing if it's
/// already there.
pub fn install(webview: gtk::Widget, label: &str) -> Result<(), String> {
    if VIEWS.with(|v| v.borrow().areas.contains_key(label)) {
        return Ok(());
    }
    let parent = webview
        .parent()
        .and_then(|p| p.downcast::<gtk::Container>().ok())
        .ok_or("the webview has no container")?;

    let overlay = gtk::Overlay::new();
    let area = gtk::DrawingArea::new();
    let name = label.to_string();
    area.connect_draw(move |_, cr| {
        // `try_with` and `try_borrow`: a draw during teardown finds nothing.
        let _ = VIEWS.try_with(|v| {
            if let Ok(v) = v.try_borrow() {
                if v.host == name {
                    paint(cr, v.rect, v.picture.as_ref());
                }
            }
        });
        glib::Propagation::Proceed
    });
    overlay.add(&area);

    // The webview stays alive while out of any container: `webview` holds it.
    parent.remove(&webview);
    overlay.add_overlay(&webview);
    match parent.downcast_ref::<gtk::Box>() {
        Some(b) => b.pack_start(&overlay, true, true, 0),
        None => parent.add(&overlay),
    }
    overlay.show_all();

    let name = label.to_string();
    area.connect_destroy(move |_| {
        let _ = VIEWS.try_with(|v| {
            if let Ok(mut v) = v.try_borrow_mut() {
                v.areas.remove(&name);
            }
        });
    });
    VIEWS.with(|v| v.borrow_mut().areas.insert(label.to_string(), area));
    Ok(())
}

/// Paints `picture` stretched over `rect` (the renderer drew it at the
/// rect's size, letterboxed, so the stretch only undoes the scale factor).
fn paint(cr: &cairo::Context, rect: (f64, f64, f64, f64), picture: Option<&cairo::ImageSurface>) {
    let (x, y, w, h) = rect;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    cr.rectangle(x, y, w, h);
    cr.clip();
    match picture {
        Some(p) if p.width() > 0 && p.height() > 0 => {
            cr.translate(x, y);
            cr.scale(w / p.width() as f64, h / p.height() as f64);
            if cr.set_source_surface(p, 0.0, 0.0).is_err() {
                return;
            }
        }
        _ => cr.set_source_rgb(0.0, 0.0, 0.0),
    }
    let _ = cr.paint();
}

/// Moves the picture into window `label`.
pub fn host(label: &str) {
    VIEWS.with(|v| {
        let mut v = v.borrow_mut();
        let old = std::mem::replace(&mut v.host, label.to_string());
        for name in [old.as_str(), label] {
            if let Some(area) = v.areas.get(name) {
                area.queue_draw();
            }
        }
    });
}

/// Places the picture over a rect of the host webview, in CSS pixels.
pub fn set_rect(x: f64, y: f64, width: f64, height: f64) {
    VIEWS.with(|v| {
        let mut v = v.borrow_mut();
        v.rect = (x, y, width, height);
        if let Some(area) = v.areas.get(&v.host) {
            area.queue_draw();
        }
    });
}

/// Hands a picture from the render thread to the main thread, which paints
/// it. Callable from any thread.
pub fn show(image: Image) {
    *PENDING.lock().unwrap() = Some(image);
    glib::MainContext::default().invoke(take_pending);
}

/// Paints the waiting picture, if there is one. Runs on the main thread.
fn take_pending() {
    let Some(image) = PENDING.lock().unwrap().take() else { return };
    let (width, height) = (image.width as i32, image.height as i32);
    let surface = match cairo::ImageSurface::create_for_data(image.data, cairo::Format::ARgb32, width, height, width * 4) {
        Ok(s) => s,
        Err(e) => return eprintln!("[preview] couldn't wrap the picture: {e}"),
    };
    VIEWS.with(|v| {
        let mut v = v.borrow_mut();
        v.picture = Some(surface);
        if let Some(area) = v.areas.get(&v.host) {
            area.queue_draw();
        }
    });
}
