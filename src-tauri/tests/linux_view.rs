//! The Linux preview's drawing area, in a real GTK window: it goes in under
//! the webview and paints the picture in the rect, in the host window only.
//! A transparent label stands in for the webview. Needs a display (CI runs it
//! under Xvfb); without one it is skipped, except on CI where it fails.
#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use gtk::prelude::*;
use montague_lib::preview::linux;
use montague_lib::preview::renderer::Image;

/// Runs the main loop until it is idle and has been for a moment, so draws
/// queued by the code under test have happened.
fn settle() {
    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        while gtk::events_pending() {
            gtk::main_iteration();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The pixel at (x, y) of the window's contents, as (red, green, blue).
fn pixel(window: &gtk::OffscreenWindow, x: i32, y: i32) -> (u8, u8, u8) {
    let pixbuf = window.pixbuf().expect("the window's contents");
    let bytes = pixbuf.read_pixel_bytes();
    let i = (y * pixbuf.rowstride() + x * pixbuf.n_channels()) as usize;
    (bytes[i], bytes[i + 1], bytes[i + 2])
}

const RED: (u8, u8, u8) = (255, 0, 0);

#[test]
fn the_picture_shows_through_under_the_webview_in_its_rect() {
    if gtk::init().is_err() {
        assert!(std::env::var_os("CI").is_none(), "no display to run GTK on");
        eprintln!("skipped: no display");
        return;
    }
    let window = gtk::OffscreenWindow::new();
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let webview = gtk::Label::new(None);
    vbox.pack_start(&webview, true, true, 0);
    window.add(&vbox);
    window.set_size_request(200, 100);
    window.show_all();

    linux::install(webview.clone().upcast(), "main").unwrap();
    let overlay = webview.parent().expect("the webview's new parent");
    assert!(overlay.is::<gtk::Overlay>(), "the webview is in an overlay");
    assert_eq!(overlay.parent().as_ref(), Some(vbox.upcast_ref()), "where the webview was");
    linux::install(webview.clone().upcast(), "main").unwrap();
    assert_eq!(webview.parent(), Some(overlay), "installing twice changes nothing");

    linux::set_rect(50.0, 20.0, 100.0, 50.0);
    // Drawn at twice the rect's size, as on a 2× display.
    let (w, h) = (200u32, 100u32);
    let data = [0u8, 0, 255, 255].repeat((w * h) as usize);
    linux::show(Image { width: w, height: h, data });
    settle();
    assert_eq!(pixel(&window, 55, 25), RED, "inside the rect, near its corner");
    assert_eq!(pixel(&window, 145, 65), RED, "inside the rect, near the far corner");
    assert_ne!(pixel(&window, 45, 25), RED, "left of the rect");
    assert_ne!(pixel(&window, 155, 65), RED, "right of the rect");
    assert_ne!(pixel(&window, 100, 80), RED, "below the rect");

    // Moved to another window, the picture leaves this one.
    linux::host("preview");
    settle();
    assert_ne!(pixel(&window, 100, 40), RED, "after the picture moved away");
    linux::host("main");
    settle();
    assert_eq!(pixel(&window, 100, 40), RED, "after the picture came back");
}
