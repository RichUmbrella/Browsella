// SPDX-License-Identifier: GPL-3.0-or-later
//! X11 composite readback for opaque overlays and main-window shape.
//! The main window stays square. Chromium antialiases the inner cards.

use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_long, c_ulong, c_void};

#[repr(C)]
struct XRectangle {
    x: i16,
    y: i16,
    width: u16,
    height: u16,
}

#[repr(C)]
struct XWindowAttributes {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    depth: c_int,
    visual: *mut c_void,
    root: c_ulong,
    class: c_int,
    bit_gravity: c_int,
    win_gravity: c_int,
    backing_store: c_int,
    backing_planes: c_ulong,
    backing_pixel: c_ulong,
    save_under: c_int,
    colormap: c_ulong,
    map_installed: c_int,
    map_state: c_int,
    all_event_masks: i64,
    your_event_mask: i64,
    do_not_propagate_mask: i64,
    override_redirect: c_int,
    screen: *mut c_void,
}

#[link(name = "X11")]
unsafe extern "C" {
    fn XOpenDisplay(display_name: *const c_char) -> *mut c_void;
    fn XGetWindowAttributes(display: *mut c_void, window: c_ulong, attrs: *mut XWindowAttributes) -> c_int;
    fn XFlush(display: *mut c_void) -> c_int;
    fn XTranslateCoordinates(display: *mut c_void, src: c_ulong, dest: c_ulong, x: c_int, y: c_int, dest_x: *mut c_int, dest_y: *mut c_int, child: *mut c_ulong) -> c_int;
    fn XSetErrorHandler(handler: Option<unsafe extern "C" fn(*mut c_void) -> c_int>) -> Option<unsafe extern "C" fn(*mut c_void) -> c_int>;
    fn XGetImage(display: *mut c_void, window: c_ulong, x: c_int, y: c_int, width: c_int, height: c_int, plane_mask: c_ulong, format: c_int) -> *mut c_void;
    fn XGetPixel(image: *mut c_void, x: c_int, y: c_int) -> c_ulong;
    fn XInternAtom(display: *mut c_void, name: *const c_char, only_if_exists: c_int) -> c_ulong;
    fn XGetWindowProperty(display: *mut c_void, window: c_ulong, property: c_ulong, offset: c_long, length: c_long, delete: c_int, kind: c_ulong,
        actual: *mut c_ulong, format: *mut c_int, items: *mut c_ulong, left: *mut c_ulong, data: *mut *mut u8) -> c_int;
    fn XFree(data: *mut c_void) -> c_int;
    fn XDestroyImage(image: *mut c_void) -> c_int;
}

// Public prefix of Xlib's XImage. Let repr(C) handle long alignment.
#[repr(C)]
struct XImageHeader {
    width: c_int, height: c_int, xoffset: c_int, format: c_int,
    data: *mut c_char,
    byte_order: c_int, bitmap_unit: c_int, bitmap_bit_order: c_int, bitmap_pad: c_int,
    depth: c_int, bytes_per_line: c_int, bits_per_pixel: c_int,
    red_mask: c_ulong, green_mask: c_ulong, blue_mask: c_ulong,
}

fn channel(pixel: c_ulong, mask: c_ulong) -> u8 {
    if mask == 0 { return 0; }
    let shift = mask.trailing_zeros();
    let max = mask >> shift;
    ((((pixel & mask) >> shift) * 255 + max / 2) / max) as u8
}

const Z_PIXMAP: c_int = 2;

/// The window's position and size on the screen in X pixels: (x, y, width, height).
pub fn screen_rect(handle: c_ulong) -> Option<(i32, i32, i32, i32)> {
    if handle == 0 { return None; }
    let display = display_or_none()?;
    let mut attrs: XWindowAttributes = unsafe { std::mem::zeroed() };
    if unsafe { XGetWindowAttributes(display, handle, &mut attrs) } == 0 || attrs.width <= 0 { return None; }
    let (mut x, mut y, mut child) = (0, 0, 0);
    if unsafe { XTranslateCoordinates(display, handle, attrs.root, 0, 0, &mut x, &mut y, &mut child) } == 0 { return None; }
    Some((x, y, attrs.width, attrs.height))
}

/// DIP->px scale for a window (from its X attributes), or 1.0 if unknown.
pub fn scale_for(handle: c_ulong, dip_width: i32) -> f64 {
    if wayland() { return f64::from_bits(DISPLAY_SCALE.load(std::sync::atomic::Ordering::Relaxed)).max(0.5); }
    if handle == 0 || dip_width <= 0 {
        return 1.0;
    }
    let Some(display) = display_or_none() else { return 1.0 };
    let mut attrs: XWindowAttributes = unsafe { std::mem::zeroed() };
    if unsafe { XGetWindowAttributes(display, handle, &mut attrs) } == 0 || attrs.width <= 0 {
        return 1.0;
    }
    attrs.width as f64 / dip_width as f64
}

fn display_or_none() -> Option<*mut c_void> {
    let display = display();
    (!display.is_null()).then_some(display)
}

/// Read a small square from the composite before showing an opaque overlay.
pub fn region_rgba(handle: c_ulong, x_px: i32, y_px: i32, size_px: i32) -> Option<Vec<u8>> {
    rect_rgba(handle, x_px, y_px, size_px, size_px)
}

/// RGBA pixels of a window rectangle as last presented (row-major).
pub fn rect_rgba(handle: c_ulong, x_px: i32, y_px: i32, w_px: i32, h_px: i32) -> Option<Vec<u8>> {
    if handle == 0 || w_px <= 0 || h_px <= 0 {
        return None;
    }
    let display = display_or_none()?;
    let image = unsafe { XGetImage(display, handle, x_px.max(0), y_px.max(0), w_px, h_px, 0xffff_ffff, Z_PIXMAP) };
    if image.is_null() {
        return None;
    }
    let header = unsafe { &*image.cast::<XImageHeader>() };
    let masks = [header.red_mask, header.green_mask, header.blue_mask];
    let mut pixels = Vec::with_capacity((w_px * h_px * 4) as usize);
    for y in 0..h_px {
        for x in 0..w_px {
            let pixel = unsafe { XGetPixel(image, x, y) };
            pixels.extend(masks.map(|mask| channel(pixel, mask)));
            pixels.push(255);
        }
    }
    unsafe { XDestroyImage(image); }
    Some(pixels)
}

/// Did Chromium make this window as a pop-up (`windows.create({type: 'popup'})`), not for tabs?
pub fn is_popup_window(handle: c_ulong) -> bool {
    let Some(display) = display_or_none().filter(|_| handle != 0) else { return false };
    let (mut actual, mut format, mut items, mut left, mut data) = (0, 0, 0, 0, std::ptr::null_mut());
    unsafe {
        let role = XInternAtom(display, c"WM_WINDOW_ROLE".as_ptr(), 1);
        if role == 0 || XGetWindowProperty(display, handle, role, 0, 16, 0, 0, &mut actual, &mut format, &mut items, &mut left, &mut data) != 0 || data.is_null() { return false; }
        let popup = format == 8 && std::slice::from_raw_parts(data, items as usize) == b"pop-up";
        XFree(data.cast());
        popup
    }
}

pub fn average_region(handle: c_ulong, x_px: i32, y_px: i32, size_px: i32) -> Option<(u8, u8, u8)> {
    let pixels = region_rgba(handle, x_px, y_px, size_px)?;
    let n = pixels.len() / 4;
    let avg = |i: usize| (pixels.iter().skip(i).step_by(4).map(|v| *v as usize).sum::<usize>() / n) as u8;
    Some((avg(0), avg(1), avg(2)))
}

/// Swallow X protocol errors: shaping is best-effort (the handle may not be
/// an X window at all under Wayland), and Xlib's default handler exits.
unsafe extern "C" fn on_x_error(_display: *mut c_void) -> c_int {
    0
}

#[link(name = "Xext")]
unsafe extern "C" {
    fn XShapeCombineRectangles(
        display: *mut c_void,
        window: c_ulong,
        destination_kind: c_int,
        x_offset: c_int,
        y_offset: c_int,
        rectangles: *const XRectangle,
        n_rectangles: c_int,
        operation: c_int,
        ordering: c_int,
    );
}

const SHAPE_BOUNDING: c_int = 0;
const SHAPE_SET: c_int = 0;
const SHAPE_Y_SORTED: c_int = 1;

thread_local! {
    static DISPLAY: RefCell<*mut c_void> = const { RefCell::new(std::ptr::null_mut()) };
}

/// The window's pixel ratio as its pages report it (f64 bits); scale_for's answer on Wayland, where there are no X attributes.
static DISPLAY_SCALE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x3ff0_0000_0000_0000); // 1.0
pub fn set_display_scale(scale: f64) { DISPLAY_SCALE.store(scale.to_bits(), std::sync::atomic::Ordering::Relaxed); }

/// The last `--key=value` on our command line.
fn arg_value(key: &str) -> Option<String> { std::env::args().skip(1).collect::<Vec<_>>().into_iter().rev().find_map(|a| a.strip_prefix(key).map(str::to_owned)) }

/// The desktop session is Wayland (Browsella then runs through XWayland unless it is told otherwise).
pub fn wayland_session() -> bool { std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) }

/// Settings → "Use native Wayland", a file in the main profile so private and app windows follow it.
static CHOICE_FILE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
static PREFER_WAYLAND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Native Wayland was chosen but could not start: this run is X11.
static WAYLAND_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Marks a run started on X11 because native Wayland failed.
pub const WAYLAND_FAILED_ARG: &str = "--browsella-wayland-failed";

/// Reads the choice before CEF starts. A compositor that takes no connection is a failed start, decided here.
pub fn configure_platform(main_profile: Option<std::path::PathBuf>) {
    let Some(file) = main_profile.map(|p| p.join("native-wayland")) else { return };
    let chosen = file.exists() && wayland_session();
    let _ = CHOICE_FILE.set(file);
    let failed = std::env::args().any(|a| a == WAYLAND_FAILED_ARG) || chosen && arg_value("--ozone-platform=").is_none() && !compositor_answers();
    WAYLAND_FAILED.store(chosen && failed, std::sync::atomic::Ordering::Relaxed);
    PREFER_WAYLAND.store(chosen && !failed, std::sync::atomic::Ordering::Relaxed);
}

fn compositor_answers() -> bool {
    let Some(name) = std::env::var_os("WAYLAND_DISPLAY") else { return false };
    let path = std::path::PathBuf::from(&name);
    let path = if path.is_absolute() { path } else { std::env::var_os("XDG_RUNTIME_DIR").map_or(path.clone(), |dir| std::path::PathBuf::from(dir).join(&path)) };
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

pub fn native_wayland_chosen() -> bool { CHOICE_FILE.get().is_some_and(|f| f.exists()) }
pub fn choose_native_wayland(on: bool) -> Option<()> {
    let file = CHOICE_FILE.get()?;
    if on { std::fs::write(file, b"").ok() } else { std::fs::remove_file(file).ok().or_else(|| (!file.exists()).then_some(())) }
}
pub fn wayland_failed() -> bool { WAYLAND_FAILED.load(std::sync::atomic::Ordering::Relaxed) }

/// Chromium runs as a Wayland client: there is no X window to read, shape or query.
/// A command-line `--ozone-platform` wins, then `--ozone-platform-hint`, then the setting.
pub fn wayland() -> bool {
    static WAYLAND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WAYLAND.get_or_init(|| match arg_value("--ozone-platform=") {
        Some(platform) => platform == "wayland",
        None => matches!(arg_value("--ozone-platform-hint=").as_deref(), Some("auto" | "wayland")) && wayland_session()
            || PREFER_WAYLAND.load(std::sync::atomic::Ordering::Relaxed),
    })
}

/// The `--ozone-platform` this process was started with, for the windows it starts: they match it.
/// None lets them follow the setting.
pub fn platform_arg() -> Option<String> { arg_value("--ozone-platform=").map(|p| format!("--ozone-platform={p}")) }

fn display() -> *mut c_void {
    if wayland() { return std::ptr::null_mut(); }
    DISPLAY.with_borrow_mut(|slot| {
        if slot.is_null() {
            *slot = unsafe { XOpenDisplay(std::ptr::null()) };
            if !slot.is_null() {
                unsafe { XSetErrorHandler(Some(on_x_error)); }
            }
        }
        *slot
    })
}

fn corner_inset(row_from_edge: i32, radius: i32) -> i32 {
    if radius <= 0 || row_from_edge >= radius {
        return 0;
    }
    let r = radius as f64;
    let dy = r - (row_from_edge as f64 + 0.5);
    let dx = (r * r - dy * dy).max(0.0).sqrt();
    ((r - dx).ceil() as i32).clamp(0, radius)
}

/// Horizontal bands covering a rounded rectangle of the given size.
/// `top`/`bottom` select which corner pairs are rounded.
fn rounded_rects(width: i32, height: i32, radius: i32, top: bool, bottom: bool) -> Vec<XRectangle> {
    let mut rects: Vec<XRectangle> = Vec::new();
    let mut run: Option<(i32, i32, i32)> = None; // (x, width, y_start)
    let flush = |rects: &mut Vec<XRectangle>, run: &mut Option<(i32, i32, i32)>, y_end: i32| {
        if let Some((x, w, y0)) = run.take() {
            rects.push(XRectangle { x: x as i16, y: y0 as i16, width: w as u16, height: (y_end - y0) as u16 });
        }
    };
    for y in 0..height {
        let from_top = y;
        let from_bottom = height - 1 - y;
        let left = if top && from_top < radius {
            corner_inset(from_top, radius)
        } else if bottom && from_bottom < radius {
            corner_inset(from_bottom, radius)
        } else {
            0
        };
        let right = if top && from_top < radius {
            corner_inset(from_top, radius)
        } else if bottom && from_bottom < radius {
            corner_inset(from_bottom, radius)
        } else {
            0
        };
        let width = (width - left - right).max(1);
        match run {
            Some((x, w, _)) if x == left && w == width => {}
            _ => {
                flush(&mut rects, &mut run, y);
                run = Some((left, width, y));
            }
        }
    }
    flush(&mut rects, &mut run, height);
    rects
}

/// Shape `handle` (an X11 window id) to a rounded rectangle. `dip_width` /
/// `dip_height` are the view bounds in DIP; `radius_dip` is the corner
/// radius in DIP. A radius of 0 (or maximized windows) shapes square.
pub fn shape_rounded(handle: c_ulong, dip_width: i32, dip_height: i32, radius_dip: f64, round_top: bool, round_bottom: bool) {
    shape_rounded_inset(handle, dip_width, dip_height, radius_dip, round_top, round_bottom, 0);
}

/// `shape_rounded`, `inset_px` device pixels inside the window's edge (trims a frame line Chromium draws there).
pub fn shape_rounded_inset(handle: c_ulong, dip_width: i32, dip_height: i32, radius_dip: f64, round_top: bool, round_bottom: bool, inset_px: i32) {
    if handle == 0 {
        return;
    }
    let Some(display) = (display() as usize).checked_sub(0).filter(|p| *p != 0).map(|p| p as *mut c_void) else { return };
    let mut attrs: XWindowAttributes = unsafe { std::mem::zeroed() };
    let ok = unsafe { XGetWindowAttributes(display, handle, &mut attrs) };
    if ok == 0 || attrs.width <= 0 || attrs.height <= 0 {
        return;
    }
    let inset = inset_px.clamp(0, attrs.width.min(attrs.height) / 4);
    let (width_px, height_px) = (attrs.width - 2 * inset, attrs.height - 2 * inset);
    let scale = if dip_width > 0 {
        width_px as f64 / dip_width as f64
    } else if dip_height > 0 {
        height_px as f64 / dip_height as f64
    } else {
        1.0
    };
    let radius_px = ((radius_dip * scale).round() as i32).clamp(0, width_px.min(height_px) / 2);
    // No caching: CEF's window host reapplies a full-rectangle shape during
    // its own resize/layout handling, overwriting ours. Reapplying on every
    // layout pass (cheap: a few dozen rectangles) keeps the rounded shape.
    let rects = if radius_px > 0 && (round_top || round_bottom) {
        rounded_rects(width_px, height_px, radius_px, round_top, round_bottom)
    } else {
        vec![XRectangle { x: 0, y: 0, width: width_px as u16, height: height_px as u16 }]
    };
    let rects: Vec<XRectangle> = rects.into_iter().map(|r| XRectangle { x: r.x + inset as i16, y: r.y + inset as i16, ..r }).collect();
    if rects.is_empty() {
        return;
    }
    unsafe {
        XShapeCombineRectangles(
            display,
            handle,
            SHAPE_BOUNDING,
            0,
            0,
            rects.as_ptr(),
            rects.len() as c_int,
            SHAPE_SET,
            SHAPE_Y_SORTED,
        )
    }
    unsafe { XFlush(display); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ximage_masks_match_xlib_and_preserve_colour() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::offset_of!(XImageHeader, red_mask), 56);
        assert_eq!([0xff0000, 0xff00, 0xff].map(|m| channel(0x536575, m)), [83, 101, 117]);
        assert_eq!(channel(0x3ff, 0x3ff), 255);
    }
}
