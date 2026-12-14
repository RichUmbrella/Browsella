// SPDX-License-Identifier: GPL-3.0-or-later
//! Clears a copied password from the clipboard. The toolbar can't do it alone: a page may read the
//! clipboard only while its window has the keyboard, and after copying a password it usually hasn't.
//! So a thread reads it over its own X11 connection (Browsella always runs on X11 or XWayland).
use cef::*;
use std::{ffi::{c_char, c_int, c_long, c_uchar, c_ulong, c_void}, time::{Duration, Instant}};

#[link(name = "X11")]
unsafe extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut c_void;
    fn XCloseDisplay(display: *mut c_void) -> c_int;
    fn XDefaultRootWindow(display: *mut c_void) -> c_ulong;
    fn XCreateSimpleWindow(display: *mut c_void, parent: c_ulong, x: c_int, y: c_int, width: u32, height: u32, border: u32, border_colour: c_ulong, background: c_ulong) -> c_ulong;
    fn XInternAtom(display: *mut c_void, name: *const c_char, only_if_exists: c_int) -> c_ulong;
    fn XConvertSelection(display: *mut c_void, selection: c_ulong, target: c_ulong, property: c_ulong, requestor: c_ulong, time: c_ulong) -> c_int;
    fn XCheckTypedWindowEvent(display: *mut c_void, window: c_ulong, kind: c_int, event: *mut [c_long; 24]) -> c_int;
    fn XGetWindowProperty(display: *mut c_void, window: c_ulong, property: c_ulong, offset: c_long, length: c_long, delete: c_int, wanted: c_ulong,
        kind: *mut c_ulong, format: *mut c_int, items: *mut c_ulong, left: *mut c_ulong, data: *mut *mut c_uchar) -> c_int;
    fn XFree(data: *mut c_void) -> c_int;
}
const SELECTION_NOTIFY: c_int = 31;

/// The clipboard's text, or `None` when it has none or its owner doesn't answer.
/// Never call it on the UI thread: Browsella itself may be the owner that has to answer.
fn text() -> Option<Vec<u8>> {
    // SAFETY: the connection, its window and the returned property are used and freed only here.
    unsafe {
        let display = XOpenDisplay(std::ptr::null());
        if display.is_null() { return None; }
        let window = XCreateSimpleWindow(display, XDefaultRootWindow(display), 0, 0, 1, 1, 0, 0, 0);
        let atom = |name: &std::ffi::CStr| XInternAtom(display, name.as_ptr(), 0);
        let property = atom(c"BROWSELLA_CLIPBOARD");
        XConvertSelection(display, atom(c"CLIPBOARD"), atom(c"UTF8_STRING"), property, window, 0);
        let until = Instant::now() + Duration::from_secs(2);
        let mut event = [0; 24]; // XEvent is 24 longs
        let mut answered = false;
        while !answered && Instant::now() < until {
            answered = XCheckTypedWindowEvent(display, window, SELECTION_NOTIFY, &mut event) != 0;
            if !answered { std::thread::sleep(Duration::from_millis(20)); }
        }
        let mut found = None;
        if answered {
            let (mut kind, mut format, mut items, mut left, mut data) = (0, 0, 0, 0, std::ptr::null_mut());
            // Passwords are at most 1024 characters; `length` counts 4-byte units.
            if XGetWindowProperty(display, window, property, 0, 2048, 0, 0, &mut kind, &mut format, &mut items, &mut left, &mut data) == 0 && !data.is_null() {
                if format == 8 && left == 0 && items > 0 { found = Some(std::slice::from_raw_parts(data, items as usize).to_vec()); }
                XFree(data.cast());
            }
        }
        XCloseDisplay(display);
        found
    }
}

/// Clears what was just copied in 30 seconds, unless something else was copied since.
pub fn clear_later() {
    std::thread::spawn(|| {
        let Some(copied) = text() else { return };
        std::thread::sleep(Duration::from_secs(30));
        if text().is_some_and(|now| now == copied) { post_task(ThreadId::UI, Some(&mut Clear::new())); }
    });
}

wrap_task! {
    struct Clear;
    impl Task {
        fn execute(&self) {
            // A space, not nothing: clipboard managers such as KDE's put the last copy back when the clipboard is emptied.
            const SCRIPT: &str = "document.addEventListener('copy',e=>{e.preventDefault();e.stopImmediatePropagation();e.clipboardData.setData('text/plain',' ')},{once:true,capture:true});document.execCommand('copy');";
            super::run_in_toolbar(SCRIPT);
        }
    }
}
