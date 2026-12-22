// SPDX-License-Identifier: GPL-3.0-or-later
//! The menu layer: cards, suggestions and extension pop-ups.
use super::*;

/// Largest DIP length whose device size, round(dip * scale) as CEF sizes
/// views, does not pass `px` device pixels.
pub(super) fn popover_dip(px: i32, scale: f64) -> i32 {
    let mut dip = (px as f64 / scale).ceil() as i32;
    while dip > 1 && ((dip as f64) * scale).round() as i32 > px { dip -= 1; }
    dip.max(1)
}

pub(super) fn popup_width(preferred: i32, window: i32) -> i32 {
    preferred.clamp(25, 800).min((window - 16).max(1))
}

/// The average colour of RGBA pixels.
fn average(pixels: &[u8]) -> [u8; 3] {
    let sum = pixels.chunks_exact(4).fold([0u64; 3], |sum, p| [sum[0] + u64::from(p[0]), sum[1] + u64::from(p[1]), sum[2] + u64::from(p[2])]);
    sum.map(|v| (v / (pixels.len() as u64 / 4).max(1)) as u8)
}

#[test]
fn the_average_colour_ignores_alpha() {
    assert_eq!(average(&[0, 10, 200, 255, 100, 30, 100, 0]), [50, 20, 150]);
    assert_eq!(average(&[]), [0; 3]);
}

/// The card's backdrop: the pixels behind it (`pw` x `ph`, shown at `w` x `h` DIP from `at` in a backdrop of
/// `full` DIP), and as its first colour its glass over the average of the top `rows` (the card itself).
fn under_photo_script(pixels: &[u8], pw: i32, ph: i32, rows: i32, (w, h): (f64, f64), at: (f64, f64), full: (f64, f64)) -> String {
    // A card just shown is one flat colour, its page's background, for a few frames. Make that
    // the colour the card is about to have: its glass over the average of the page behind it.
    let behind = average(&pixels[..(pw * rows.clamp(1, ph) * 4) as usize]);
    let blend = format!("const t=document.createElement('canvas').getContext('2d'),c=document.querySelector('.chrome-popover');\
        t.fillStyle='rgb({})';t.fillRect(0,0,1,1);if(c){{t.fillStyle=getComputedStyle(c).backgroundColor;t.fillRect(0,0,1,1);}}\
        r.style.setProperty('--under','rgb('+t.getImageData(0,0,1,1).data.slice(0,3)+')');", behind.map(|v| v.to_string()).join(","));
    // JPEG at full quality: PNG cost ~10-130 ms per card (on the UI thread on X11), for a picture seen through frosted glass.
    match bitmap_data(pixels, pw, ph, true) {
        Some(jpeg) => format!("{{const r=document.documentElement;r.style.setProperty('--under-photo','url(data:image/jpeg;base64,{jpeg})');\
            r.style.setProperty('--under-pw','{w}px');r.style.setProperty('--under-ph','{h}px');r.style.setProperty('--under-x','{}px');r.style.setProperty('--under-y','{}px');\
            r.style.setProperty('--under-w','{}px');r.style.setProperty('--under-h','{}px');r.setAttribute('data-under-photo','');{blend}}}", at.0, at.1, full.0, full.1), // braces: a second top-level const would throw
        None => "document.documentElement.removeAttribute('data-under-photo');".to_owned(),
    }
}

/// A Wayland card backdrop to crop: the opening it is for, the card's rect key, its area in the tab (DIP), the tab's width,
/// where that area sits in the backdrop and the backdrop's size (DIP).
#[derive(Clone)]
struct UnderCapture { open: u64, card: i64, x: f64, y: f64, w: f64, h: f64, card_h: f64, tab_w: i32, at: (f64, f64), full: (f64, f64) }

/// Where the popover's overlay goes: the card without the spare rows below it. Until it has drawn it waits past
/// the window's last pixel (a view with nothing on screen draws no frames), whole: Chromium sizes the page of a
/// view that is cropped to what is on screen, here one pixel, and enlarging it again shows a blank box.
fn overlay_rect((x, y, w, h): (i32, i32, i32, i32), clip: Option<i32>, painted: bool, window: (i32, i32)) -> (i32, i32, i32, i32) {
    if painted { (x, y, w, clip.map_or(h, |clip| clip.clamp(1, h))) } else { (window.0 - 1, window.1 - 1, w, h) }
}

#[test]
fn only_the_drawn_card_is_shown() {
    let window = (1100, 800);
    assert_eq!(overlay_rect((190, 87, 590, 306), Some(121), true, window), (190, 87, 590, 121));
    assert_eq!(overlay_rect((190, 87, 590, 306), Some(400), true, window), (190, 87, 590, 306));
    assert_eq!(overlay_rect((190, 87, 350, 320), None, true, window), (190, 87, 350, 320));
    assert_eq!(overlay_rect((190, 87, 590, 306), Some(121), false, window), (1099, 799, 590, 306));
}

thread_local! {
    /// Counts card openings; a capture belongs to one (the card's generation also moves on resizes).
    static UNDER_OPEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Capture requests in flight: DevTools message id -> (opening, tab, its rect key, window size).
    static UNDERS: RefCell<BTreeMap<i32, (u64, i32, i64, (i32, i32))>> = const { RefCell::new(BTreeMap::new()) };
    /// The last tab photo: (tab, its rect key, window size, when, JPEG). A card opening over the same tab shows on it
    /// at once and takes the new photo when it comes (an unchanged page looks the same; a changed one, only blurred).
    static UNDER_LAST: RefCell<Option<(i32, i64, (i32, i32), std::time::Instant, Arc<String>)>> = const { RefCell::new(None) };
    /// The last toolbar photo, for the same: (window size, card rect key, JPEG of the whole window).
    static BASE_LAST: RefCell<Option<((i32, i32), i64, String)>> = const { RefCell::new(None) };
    static UNDER_OBSERVERS: RefCell<BTreeMap<i32, Registration>> = const { RefCell::new(BTreeMap::new()) };
    /// The opening's capture, kept for the card's later sizes.
    static UNDER_DATA: RefCell<Option<(u64, Arc<String>)>> = const { RefCell::new(None) };
    /// A card that knows where it sits, waiting for its capture.
    static UNDER_WANT: RefCell<Option<UnderCapture>> = const { RefCell::new(None) };
    /// The opening and card rect whose backdrop is on the card.
    static UNDER_DONE: std::cell::Cell<(u64, i64)> = const { std::cell::Cell::new((0, -1)) };
    /// The opening and card rect a backdrop is being made for.
    static UNDER_CARD: std::cell::Cell<(u64, i64)> = const { std::cell::Cell::new((0, -1)) };
    /// Photos it still waits for (TAB_PART, BASE_PART): the tab's part and the toolbar's (the parts of the card over the toolbar, tab strip or sidebar).
    static UNDER_PARTS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    /// Toolbar photos in flight: DevTools message id -> (opening, card rect key, backdrop size, window size).
    static BASES: RefCell<BTreeMap<i32, (u64, i64, [f64; 4], (i32, i32))>> = const { RefCell::new(BTreeMap::new()) };
    static BASE_OBSERVER: RefCell<Option<(i32, Registration)>> = const { RefCell::new(None) };
    /// Wayland extension pop-up corners: photos of the tab and the toolbar for one area.
    static EXT_SHOTS: RefCell<ExtShots> = RefCell::new(ExtShots::default());
}

/// The photos behind a Wayland extension pop-up's corners: `area` is the window size then x, y, w, h (DIP);
/// an `*_ask` is the DevTools message still out (0 once in); `tab` holds its tab's rect.
#[derive(Default)]
struct ExtShots { area: [i32; 6], asked_at: Option<std::time::Instant>, tab_ask: i32, base_ask: i32, tab: Option<(String, (i32, i32, i32, i32))>, base: Option<String> }

/// A `Page.captureScreenshot` result's base64 image, checked to be only base64 (it goes into scripts).
fn shot_data(success: i32, result: Option<&[u8]>) -> Option<String> {
    (success != 0).then(|| result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())
        .and_then(|v| v.get("data").and_then(|d| d.as_str()).filter(|d| d.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))).map(str::to_owned))).flatten()
}

/// Takes in an extension pop-up photo (`tab`: the page's, else the toolbar's); false if `message_id` is not one.
/// With both in, the open pop-up gets them.
fn ext_shot_in(message_id: i32, tab: bool, data: Option<String>) -> bool {
    let done = EXT_SHOTS.with_borrow_mut(|shots| {
        if message_id == 0 || message_id != if tab { shots.tab_ask } else { shots.base_ask } { return None; }
        if tab { shots.tab_ask = 0; shots.tab = shots.tab.take().and_then(|(_, rect)| Some((data?, rect))); } else { shots.base_ask = 0; shots.base = data; }
        Some(shots.tab_ask == 0 && shots.base_ask == 0)
    });
    if done == Some(true) {
        SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() { if let Some(shell) = slot.as_ref() { shell.sample_ext_photo(); } });
    }
    done.is_some()
}

/// Asks `host` for a JPEG photo of its whole page; the message id, or 0. Never with a `clip`: in a
/// headful view that emulates a viewport for the shot, so the live view draws a frame or two at 800x600
/// (seen on Wayland as the toolbar flashing a slice of wallpaper). Callers crop in CSS instead.
fn ask_photo(host: &BrowserHost, quality: i32) -> i32 {
    let Some(mut params) = dictionary_value_create() else { return 0 };
    params.set_string(Some(&"format".into()), Some(&"jpeg".into()));
    params.set_int(Some(&"quality".into()), quality);
    host.execute_dev_tools_method(0, Some(&"Page.captureScreenshot".into()), Some(&mut params))
}

/// Tab photos are blurred under cards: a quarter of q95's bytes, same look.
const TAB_QUALITY: i32 = 60;
/// The toolbar photo has no alpha anyway; q90 keeps its edges crisp at the same ~185 ms as q60 (a whole-window PNG took ~600 ms).
const BASE_QUALITY: i32 = 90;

const TAB_PART: u8 = 1;
const BASE_PART: u8 = 2;

/// Photo `part` of `card` is on it: once all are, the card waiting for its backdrop (show_when_backed) shows.
fn under_part_done(shell: &Shell, open: u64, card: i64, part: u8) {
    if UNDER_CARD.get() != (open, card) { return; }
    UNDER_PARTS.set(UNDER_PARTS.get() & !part);
    if UNDER_PARTS.get() > 0 { return; }
    UNDER_DONE.set((open, card));
    if !shell.popover_shown.get() && shell.popover_ready.get() && shell.popover_kind.is_some() { shell.show_popover(); }
}

wrap_dev_tools_message_observer! {
    // The toolbar view's whole photo (opaque), cropped to a card's area in CSS under the tab's photo.
    struct BaseObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, _browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let data = shot_data(success, result);
            if ext_shot_in(message_id, false, data.clone()) { return; }
            let Some((open, card, area, window)) = BASES.with_borrow_mut(|m| m.remove(&message_id)) else { return };
            if let Some(data) = &data { BASE_LAST.set(Some((window, card, data.clone()))); }
            SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() {
                let Some(shell) = slot.as_ref() else { return };
                if UNDER_OPEN.get() != open || shell.popover_rect.get() != card { return; }
                if let Some(data) = data { shell.paint_base(&data, area, window); }
                under_part_done(shell, open, card, BASE_PART);
            });
        }
    }
}

wrap_dev_tools_message_observer! {
    struct UnderObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, _browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let data = shot_data(success, result);
            if ext_shot_in(message_id, true, data.clone()) { return; }
            let Some((open, tab, rect, window)) = UNDERS.with_borrow_mut(|m| m.remove(&message_id)) else { return };
            let Some(data) = data else { return };
            let data = Arc::new(data);
            UNDER_DATA.set(Some((open, data.clone())));
            UNDER_LAST.set(Some((tab, rect, window, std::time::Instant::now(), data.clone())));
            if let Some(job) = UNDER_WANT.with_borrow_mut(|want| want.take_if(|job| job.open == open)) {
                post_task(ThreadId::FILE_USER_BLOCKING, Some(&mut DecodeUnder::new(job, data)));
            }
        }
    }
}

/// Changes one corner pixel of the toolbar by an invisible amount for a frame.
const NUDGE_FRAME: &str = "(()=>{const d=document.createElement('i');d.style.cssText='position:fixed;left:0;top:0;width:1px;height:1px;background:#000;opacity:.004;pointer-events:none';document.documentElement.append(d);requestAnimationFrame(()=>requestAnimationFrame(()=>d.remove()))})()";

/// Crops the card's area out of a whole-tab JPEG capture, at the capture's own pixel scale.
fn under_from_capture(job: &UnderCapture, data: &str) -> Option<String> {
    let jpeg = base64_decode(Some(&data.into()))?;
    let mut bytes = vec![0; jpeg.size()];
    if jpeg.data(Some(&mut bytes), 0) != bytes.len() { return None; }
    let image = image_create()?;
    if image.add_jpeg(1.0, Some(&bytes)) == 0 { return None; }
    let (mut width, mut height) = (0, 0);
    let bitmap = image.as_bitmap(1.0, ColorType::RGBA_8888, AlphaType::OPAQUE, Some(&mut width), Some(&mut height))?;
    if width <= 0 || height <= 0 || job.tab_w <= 0 { return None; }
    let scale = f64::from(width) / f64::from(job.tab_w);
    let (left, top) = ((job.x * scale).round() as i32, (job.y * scale).round() as i32);
    let pw = ((job.w * scale).ceil() as i32).min(width - left);
    let ph = ((job.h * scale).ceil() as i32).min(height - top);
    if left < 0 || top < 0 || pw <= 0 || ph <= 0 { return None; }
    let mut pixels = vec![0; (pw * ph * 4) as usize];
    let mut buffer = vec![0; pw as usize * 4];
    for (row, line) in pixels.chunks_exact_mut(pw as usize * 4).enumerate() {
        let offset = ((top as usize + row) * width as usize + left as usize) * 4;
        if bitmap.data(Some(&mut buffer), offset) != line.len() { return None; }
        line.copy_from_slice(&buffer);
    }
    let rows = (job.card_h * scale).round() as i32;
    Some(under_photo_script(&pixels, pw, ph, rows, (f64::from(pw) / scale, f64::from(ph) / scale), job.at, job.full))
}

wrap_task! {
    struct DecodeUnder { job: UnderCapture, data: Arc<String> }
    impl Task {
        fn execute(&self) {
            let Some(script) = under_from_capture(&self.job, &self.data) else { return };
            post_task(ThreadId::UI, Some(&mut PaintUnder::new(self.job.open, self.job.card, script)));
        }
    }
}

wrap_task! {
    struct PaintUnder { open: u64, card: i64, script: String }
    impl Task {
        fn execute(&self) {
            SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() {
                let Some(shell) = slot.as_ref() else { return };
                // Only onto the card it was taken for, still in the same place.
                if UNDER_OPEN.get() != self.open || shell.popover_rect.get() != self.card { return; }
                let Some(frame) = shell.popover_frame() else { return };
                frame.execute_java_script(Some(&self.script.as_str().into()), None, 0);
                // The card waited for its backdrop (show_when_backed): shown once every part is on it.
                under_part_done(shell, self.open, self.card, TAB_PART);
            });
        }
    }
}

/// Reports the shown card once its backdrop is decoded and drawn: before that the view is one flat colour.
const PAINTED: &str = "(async()=>{const s=document.documentElement.style;\
for(const name of ['--under-photo','--under-base']){const url=/^url\\((.*)\\)$/.exec(s.getPropertyValue(name));if(url){const i=new Image();i.src=url[1].replace(/^\"|\"$/g,'');try{await i.decode()}catch{}}}\
for(let n=0;n<3;n++)await new Promise(requestAnimationFrame);\
cefQuery({request:JSON.stringify({type:'popoverPainted'}),onSuccess(){},onFailure(){}})})()";

// In case the card never reports its frames.
wrap_task! {
    struct UncoverPopover { generation: u64 }
    impl Task {
        fn execute(&self) {
            SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() {
                let Some(shell) = slot.as_ref() else { return };
                if shell.popover_gen.get() == self.generation && shell.popover_shown.get() { shell.uncover_popover(); }
            });
        }
    }
}

// Shows a card whose backdrop is late anyway, so it never waits long.
wrap_task! {
    pub(super) struct ShowPopover { generation: u64 }
    impl Task {
        fn execute(&self) {
            SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() {
                let Some(shell) = slot.as_ref() else { return };
                if shell.popover_gen.get() == self.generation && !shell.popover_shown.get() && shell.popover_ready.get() && shell.popover_kind.is_some() { shell.show_popover(); }
            });
        }
    }
}

/// True when card `kind` is a menu or dialog of the open extension pop-up.
fn ext_asks(kind: &Option<String>) -> bool {
    let ext = asks::EXT_POPUP.load(Ordering::Relaxed);
    ext != -1 && kind.is_some() && asks::kind() == *kind && asks::tab() == Some(ext)
}

impl Shell {
    pub(super) fn popover_frame(&self) -> Option<Frame> {
        self.popover.as_ref()?.browser()?.main_frame()
    }

    /// Cards are Glisse glass, but live in their own overlay view and cannot
    /// see the page. Give them the real pixels behind them (taken while hidden)
    /// as a marked backdrop to frost and bend. Taller than the card so added
    /// rows stay covered, and sharp: around the card it stands in for the page.
    /// shortcut: a still picture, so a video behind an open card looks paused; needs a live layer from CEF.
    pub(super) fn sample_under_photo(&self, frame: &Frame, x: i32, y: i32, w: i32) {
        let clear = "document.documentElement.removeAttribute('data-under-photo');";
        let handle = self.window.window_handle();
        let scale = window_shape::scale_for(handle, self.window.size().width);
        // Suggestions open at their full height; other cards can still grow.
        let room = if self.popover_kind.as_deref() == Some("suggestions") { unpack_rect(self.popover_rect.get()).3 } else { 640 };
        let h = (self.window.size().height - y).clamp(1, room.max(1));
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        // At fractional scales the view covers one more pixel than its DIP
        // size says. A photo without it left a line of bare background under
        // the suggestions: take one extra and show every pixel at its own size.
        let window = self.window.size();
        let cover = |from: i32, len: i32, all: i32| ((f64::from(len) * scale).ceil() as i32 + 1).min(px(all) - px(from)).max(1);
        let (pw, ph) = (cover(x, w, window.width), cover(y, h, window.height));
        let (w, h) = (f64::from(pw) / scale, f64::from(ph) / scale);
        let rows = px(unpack_rect(self.popover_rect.get()).3).clamp(1, ph);
        if window_shape::wayland() { return self.capture_under(x, y, w, h, rows as f64 / scale); }
        let pixels = window_shape::rect_rgba(handle, px(x), px(y), pw, ph);
        let script = pixels.map_or_else(|| clear.to_owned(), |pixels| under_photo_script(&pixels, pw, ph, rows, (w, h), (0.0, 0.0), (w, h)));
        frame.execute_java_script(Some(&script.as_str().into()), None, 0);
    }

    /// Wayland has no screen reads: photograph the active tab through DevTools (started at the click by
    /// start_under_capture) and crop the card's area off the UI thread.
    fn capture_under(&self, x: i32, y: i32, w: f64, h: f64, card_h: f64) {
        let open = UNDER_OPEN.get();
        let card = self.popover_rect.get();
        let (x0, y0) = (f64::from(x), f64::from(y));
        // The part over the tab comes from the tab's photo; the rest (toolbar, tab strip, sidebar) from the toolbar view's.
        let tab = self.tab_rects.get(self.active).map(|c| c.get()).filter(|k| *k >= 0).map(unpack_rect);
        let inside = tab.map(|(tx, ty, tw, th)| (f64::from(tx), f64::from(ty), f64::from(tx + tw), f64::from(ty + th)))
            .map(|(tx0, ty0, tx1, ty1)| (x0.max(tx0), y0.max(ty0), (x0 + w).min(tx1), (y0 + h).min(ty1)))
            .filter(|(ix0, iy0, ix1, iy1)| ix1 > ix0 && iy1 > iy0);
        let all_inside = inside == Some((x0, y0, x0 + w, y0 + h));
        UNDER_CARD.set((open, card));
        UNDER_PARTS.set(if inside.is_some() { TAB_PART } else { 0 } | if all_inside { 0 } else { BASE_PART });
        let window = self.window.size();
        let window = (window.width, window.height);
        if !all_inside {
            // The last photo of this same area, while the new one is taken.
            if let Some(data) = BASE_LAST.with_borrow(|last| last.as_ref().filter(|(at, rect, _)| (*at, *rect) == (window, card)).map(|(.., d)| d.clone())) {
                self.paint_base(&data, [x0, y0, w, h], window);
                under_part_done(self, open, card, BASE_PART);
            }
            self.request_base_capture(open, card, x0, y0, w, h);
        }
        let (Some((ix0, iy0, ix1, iy1)), Some((tx, ty, tw, _))) = (inside, tab) else { return };
        let job = UnderCapture { open, card, x: ix0 - f64::from(tx), y: iy0 - f64::from(ty), w: ix1 - ix0, h: iy1 - iy0,
            card_h: (y0 + card_h).min(iy1) - iy0, tab_w: tw, at: (ix0 - x0, iy0 - y0), full: (w, h) };
        match UNDER_DATA.with_borrow(|data| data.as_ref().filter(|(o, _)| *o == open).map(|(_, d)| d.clone())) {
            Some(data) => { post_task(ThreadId::FILE_USER_BLOCKING, Some(&mut DecodeUnder::new(job, data))); }
            None => {
                let asked = UNDERS.with_borrow(|m| m.values().any(|(o, ..)| *o == open));
                UNDER_WANT.set(Some(job.clone()));
                if !asked { self.request_under_capture(); }
                // Meanwhile the last photo of this tab, where it still fits and is recent. Not under suggestions:
                // below the card it is all there is of the page, and the page may have scrolled or changed since.
                if self.popover_kind.as_deref() == Some("suggestions") { return; }
                let id = self.tabs.get(self.active).and_then(|t| t.browser()).map(|b| b.identifier());
                let rect = self.tab_rects.get(self.active).map(|c| c.get());
                let last = UNDER_LAST.with_borrow(|last| last.as_ref()
                    .filter(|(tab, key, at, when, _)| (Some(*tab), Some(*key), *at) == (id, rect, window) && when.elapsed().as_secs() < 30)
                    .map(|(.., data)| data.clone()));
                if let Some(data) = last { post_task(ThreadId::FILE_USER_BLOCKING, Some(&mut DecodeUnder::new(job, data))); }
            }
        }
    }

    /// Wayland: a card is opening; photograph the active tab now, as early as possible (~60 ms in Chromium).
    pub(super) fn start_under_capture(&self) {
        if !window_shape::wayland() { return; }
        UNDER_OPEN.set(UNDER_OPEN.get() + 1);
        UNDER_DATA.set(None);
        UNDER_WANT.set(None);
        // The last card's photos must not show at this one's place.
        if let Some(frame) = self.popover_frame() {
            frame.execute_java_script(Some(&"{const r=document.documentElement.style;r.setProperty('--under-base','none');r.setProperty('--under-photo','none');document.documentElement.removeAttribute('data-under-late');}".into()), None, 0);
        }
        self.request_under_capture();
    }

    /// Wayland: the toolbar view's pixels in the card's area (window DIP; the view covers the window and is clear over pages).
    fn request_base_capture(&self, open: u64, card: i64, x: f64, y: f64, w: f64, h: f64) {
        let Some(host) = self.toolbar_host() else { return };
        let message = ask_photo(&host, BASE_QUALITY);
        let window = self.window.size();
        if message != 0 { BASES.with_borrow_mut(|m| m.insert(message, (open, card, [x, y, w, h], (window.width, window.height)))); }
        self.nudge_toolbar();
    }

    /// Puts the toolbar's photo of `window` (DIP) under the card, cropped to the card's `area` (x, y, w, h DIP).
    fn paint_base(&self, data: &str, [x, y, w, h]: [f64; 4], (win_w, win_h): (i32, i32)) {
        let Some(frame) = self.popover_frame() else { return };
        let script = format!("{{const r=document.documentElement;r.style.setProperty('--under-base','url(data:image/jpeg;base64,{data})');\
            r.style.setProperty('--under-bx','{}px');r.style.setProperty('--under-by','{}px');r.style.setProperty('--under-bw','{win_w}px');r.style.setProperty('--under-bh','{win_h}px');\
            r.style.setProperty('--under-w','{w}px');r.style.setProperty('--under-h','{h}px');r.setAttribute('data-under-photo','');}}", -x, -y);
        frame.execute_java_script(Some(&script.as_str().into()), None, 0);
    }

    fn request_under_capture(&self) {
        let open = UNDER_OPEN.get();
        let Some(host) = self.active_tab_host() else { return };
        let message = ask_photo(&host, TAB_QUALITY);
        if message != 0 {
            let id = host.browser().map_or(-1, |b| b.identifier());
            let rect = self.tab_rects.get(self.active).map_or(-1, |c| c.get());
            let window = self.window.size();
            UNDERS.with_borrow_mut(|m| m.insert(message, (open, id, rect, (window.width, window.height))));
            self.nudge_toolbar();
        }
    }

    /// The toolbar view's host, BaseObserver on it.
    fn toolbar_host(&self) -> Option<BrowserHost> {
        let browser = self.chrome.browser()?;
        let host = browser.host()?;
        BASE_OBSERVER.with_borrow_mut(|slot| if slot.as_ref().is_none_or(|(id, _)| *id != browser.identifier()) {
            *slot = host.add_dev_tools_message_observer(Some(&mut BaseObserver::new())).map(|registration| (browser.identifier(), registration));
        });
        Some(host)
    }

    /// The active tab's host, UnderObserver on it.
    fn active_tab_host(&self) -> Option<BrowserHost> {
        let browser = self.tabs.get(self.active).and_then(|t| t.browser())?;
        let host = browser.host()?;
        let id = browser.identifier();
        UNDER_OBSERVERS.with_borrow_mut(|observers| {
            observers.retain(|tab, _| browser_host_get_browser_by_identifier(*tab).is_some());
            if !observers.contains_key(&id) {
                if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut UnderObserver::new())) { observers.insert(id, registration); }
            }
        });
        Some(host)
    }

    /// A photo waits for the window's next frame, which a still window never draws (seen
    /// ~220 ms, until the card itself showed): one invisible pixel in our own toolbar draws it.
    fn nudge_toolbar(&self) {
        if let Some(frame) = self.chrome.browser().and_then(|b| b.main_frame()) { frame.execute_java_script(Some(&NUDGE_FRAME.into()), None, 0); }
    }

    /// Wayland has no screen reads: the extension pop-up's corner layer comes from DevTools photos of the tab
    /// and of the toolbar in `area` (asked for here). None while they are on their way, then plain after 300 ms.
    fn ext_shots_layer(&self, area: [i32; 6]) -> Option<String> {
        use std::fmt::Write;
        let [win_w, win_h, x, y, ..] = area;
        if EXT_SHOTS.with_borrow(|shots| shots.area != area) {
            let tab = self.tab_rects.get(self.active).map(|c| c.get()).filter(|k| *k >= 0).map(unpack_rect);
            // shortcut: only the active tab's photo, so in split view the other pane's part shows the toolbar's; fine until pop-ups reach it.
            let tab_ask = tab.and_then(|_| self.active_tab_host()).map_or(0, |host| ask_photo(&host, TAB_QUALITY));
            let base_ask = self.toolbar_host().map_or(0, |host| ask_photo(&host, BASE_QUALITY));
            self.nudge_toolbar();
            EXT_SHOTS.set(ExtShots { area, asked_at: Some(std::time::Instant::now()), tab_ask, base_ask,
                tab: tab.filter(|_| tab_ask != 0).map(|rect| (String::new(), rect)), base: None });
        }
        EXT_SHOTS.with_borrow(|shots| {
            if shots.tab_ask != 0 || shots.base_ask != 0 {
                return shots.asked_at.is_some_and(|t| t.elapsed().as_millis() > 300).then(String::new);
            }
            let mut layer = String::new();
            if let Some((data, (tx, ty, tw, th))) = &shots.tab {
                let _ = write!(layer, "url(data:image/jpeg;base64,{data}) calc(var(--browsella-x, 0px) + {}px) {}px / {tw}px {th}px no-repeat fixed, ", tx - x, ty - y);
            }
            if let Some(data) = &shots.base {
                let _ = write!(layer, "url(data:image/jpeg;base64,{data}) calc(var(--browsella-x, 0px) - {x}px) {}px / {win_w}px {win_h}px no-repeat fixed, ", -y);
            }
            Some(layer)
        })
    }

    /// Sizes the overlay to the card. The view inside keeps its full size: resizing it shows a cleared
    /// frame, and any part of it beyond the card is opaque and would hide the page.
    pub(super) fn place_popover(&self) {
        let Some(overlay) = &self.popover_overlay else { return };
        if self.popover_rect.get() < 0 { return; }
        let (x, y, w, h) = unpack_rect(self.popover_rect.get());
        let window = self.window.client_area_bounds_in_screen();
        let (x, y, width, height) = overlay_rect((x, y, w, h), self.popover_clip_h.get(), self.popover_painted.get(), (window.width, window.height));
        let (x, y, width, height) = self.under_tab().unwrap_or((x, y, width, height));
        let bounds = Rect { x, y, width, height };
        let now = overlay.bounds();
        if (now.x, now.y, now.width, now.height) != (x, y, width, height) { overlay.set_bounds(Some(&bounds)); }
        // Set by hand: the toolkit's layouts squeeze a child into its panel.
        if let Some(view) = &self.popover {
            let size = view.size();
            if (size.width, size.height) != (w, h) { view.set_bounds(Some(&Rect { x: 0, y: 0, width: w, height: h })); }
        }
    }

    /// The card has drawn: show all of it.
    pub(super) fn uncover_popover(&self) {
        if self.popover_painted.replace(true) { return; }
        let low = self.popover_low.replace(false);
        self.place_popover();
        if low {
            if let Some(overlay) = &self.popover_overlay { overlay.set_visible(1); }
            if self.popover_kind.as_deref() == Some("suggestions") && self.chrome_focus { self.focus_chrome(); }
        }
    }

    /// The popover's page and overlay, hidden. `name`: the card it opens on, or none yet.
    fn create_popover(&mut self, name: &str, passive: bool) -> Option<()> {
        let url = format!("{POPOVER}#{name}");
        let router = BrowserSideRouter::new(MessageRouterConfig::default());
        router.add_handler(Arc::new(Queries), false);
        let view = chrome_view(&url, PopoverClient::new(router));
        view.set_visible(0);
        // While showing the omnibox suggestions the popover view
        // must never take keyboard focus: showing a focusable
        // BrowserView steals it from the omnibox and the first
        // keystrokes land in the popover view instead.
        View::from(&view).set_focusable(if passive { 0 } else { 1 });
        // Suggestions must never activate (can_activate=0): an
        // activatable overlay steals host focus when shown,
        // stopping omnibox typing after the first character.
        // Other popovers keep activation for their inputs.
        let activatable = !passive;
        let panel = Self::clip_panel(&view)?;
        let overlay = self.window.add_overlay_view(Some(&mut View::from(&panel)), DockingMode::CUSTOM,
            if activatable { 1 } else { 0 })?;
        self.popover_clip = Some(panel);
        let (width, height) = self.popover_size;
        overlay.set_bounds(Some(&Rect { x: 0, y: 0, width, height }));
        overlay.set_visible(0);
        self.popover_rect.set(-1); self.popover_activatable = activatable;
        self.popover_room.set(0);
        self.popover = Some(view);
        self.popover_overlay = Some(overlay);
        Some(())
    }

    /// Wayland, just before the tabs are first shown over it: parks the card below them, so the first one can draw
    /// at full size unseen (`under_tab`). Only at launch: raising the tabs later takes the keyboard mid-word.
    pub(super) fn park_popover(&mut self) {
        if !window_shape::wayland() || APP_IDENTITY.get().is_some() || self.popover.is_some() || self.presented.get() { return; }
        if self.create_popover("", true).is_none() { return; }
        let window = self.window.client_area_bounds_in_screen();
        if let Some(overlay) = &self.popover_overlay {
            overlay.set_bounds(Some(&Rect { x: window.width / 2, y: window.height / 2, width: 1, height: 1 }));
            overlay.set_visible(1);
            self.popover_low.set(true);
        }
    }

    /// Where a card parked below the active tab draws at full size, if it fits there.
    fn under_tab(&self) -> Option<(i32, i32, i32, i32)> {
        let (tab, card) = (self.tab_rects.get(self.active).map_or(-1, |c| c.get()), self.popover_rect.get());
        if !self.popover_low.get() || tab < 0 || card < 0 { return None; }
        let ((tx, ty, tw, th), (_, _, w, h)) = (unpack_rect(tab), unpack_rect(card));
        (w <= tw && h <= th).then(|| (tx + (tw - w) / 2, ty + (th - h) / 2, w, h))
    }

    /// Hides the overlay; shown again, it is above the tabs.
    pub(super) fn hide_popover_overlay(&self) {
        self.popover_low.set(false);
        if let Some(overlay) = &self.popover_overlay { overlay.set_visible(0); }
    }

    /// The popover view in a panel that clips it.
    fn clip_panel(view: &BrowserView) -> Option<Panel> {
        let panel = panel_create(None)?;
        panel.set_background_color(0);
        panel.add_child_view(Some(&mut View::from(view)));
        view.set_bounds(Some(&Rect { x: 0, y: 0, width: 350, height: 320 }));
        Some(panel)
    }

    /// Puts the measured card on screen and gives it the keyboard as its kind needs.
    pub(super) fn show_popover(&self) {
        let (was_active, in_page) = (self.window.is_active() != 0, self.tab_focused());
        // Its backdrop is late: the card keeps its plain look, instead of turning to glass while it is read.
        if window_shape::wayland() && UNDER_DONE.get() != (UNDER_OPEN.get(), self.popover_rect.get()) {
            if let Some(frame) = self.popover_frame() { frame.execute_java_script(Some(&"document.documentElement.setAttribute('data-under-late','')".into()), None, 0); }
        }
        // Covered until it has drawn: a view just shown is a blank square for a frame or more.
        self.popover_painted.set(false);
        self.place_popover();
        if let Some(view) = &self.popover { view.set_visible(1); }
        // Parked below the tab it is visible already; showing it again would raise it before it has drawn.
        if let Some(overlay) = self.popover_overlay.as_ref().filter(|_| !self.popover_low.get()) { overlay.set_visible(1); }
        if let Some(frame) = self.popover_frame() { frame.execute_java_script(Some(&PAINTED.into()), None, 0); }
        post_delayed_task(ThreadId::UI, Some(&mut UncoverPopover::new(self.popover_gen.get())), 300);
        self.popover_shown.set(true);
        self.popover_up.set(true);
        self.popover_shown_at.set(Some(std::time::Instant::now()));
        if self.popover_kind.as_deref() == Some("suggestions") && self.chrome_focus {
            self.focus_chrome();
        } else if self.popover_quiet.get() {
            // Showing the card took the keyboard: hand it back, unless
            // another program has it.
            if was_active {
                self.give_keyboard(!in_page);
            }
        } else if let Some(view) = &self.popover {
            // Menus and dialogs take keyboard focus so arrows and Escape work.
            if let Some(window) = view.window() { window.activate(); }
            view.request_focus();
            if let Some(host) = view.browser().and_then(|b| b.host()) { host.set_focus(1); }
        }
    }

    /// Wayland: hold a new card back until its backdrop is on it, so it opens with its final look
    /// instead of a flat tint that changes ~120 ms later. Suggestions too: their view is taller than the
    /// card, and below it the backdrop stands in for the page, so a late or old one showed as a flash.
    pub(super) fn show_when_backed(&self) -> bool {
        if !window_shape::wayland() { return false; }
        // Only while a backdrop is on its way.
        let card = (UNDER_OPEN.get(), self.popover_rect.get());
        if UNDER_CARD.get() != card || UNDER_DONE.get() == card { return false; }
        post_delayed_task(ThreadId::UI, Some(&mut ShowPopover::new(self.popover_gen.get())), 160);
        true
    }

    /// Remember the card's on-screen pixels before it is hidden, if it is
    /// (or, closing, may still be) visible.
    pub(super) fn capture_popover_ghost(&self) {
        // Once hidden, keep the earlier capture: the screen may already show
        // the page there, and a page "ghost" would hold every reopen back.
        let key = self.popover_rect.get();
        if !self.popover_up.get() || key < 0 { return; }
        let (x, y, w, h) = unpack_rect(key);
        let handle = self.window.window_handle();
        let scale = window_shape::scale_for(handle, self.window.size().width);
        let px = |v: i32| (v as f64 * scale).round() as i32;
        let (gx, gy, gw, gh) = (px(x), px(y), px(w), px(h));
        if let Some(pixels) = window_shape::rect_rgba(handle, gx, gy, gw, gh) {
            self.popover_ghost.replace(Some((gx, gy, gw, gh, pixels, std::time::Instant::now())));
        }
    }

    /// Nothing drawn yet where the card goes (a tab restored straight into a login): Chromium's dark window, not the white blank page.
    pub(super) fn composite_unpainted(&self) -> bool {
        let key = self.popover_rect.get();
        let blank = browser_host_get_browser_by_identifier(asks::ACTIVE_TAB.load(Ordering::Relaxed)).and_then(|browser| browser.main_frame())
            .is_some_and(|frame| CefString::from(&frame.url()).to_string().is_empty());
        if key < 0 || !blank { return false; } // a loaded page has its own colours
        let (x, y, w, h) = unpack_rect(key);
        self.corner_colors_at([(x, y), (x + w, y), (x, y + h), (x + w, y + h)]).iter().any(|colour| colour != "#ffffff")
    }

    /// True while a corner square of the new card still reads exactly the
    /// old card's pixels: the composite has not presented the hide yet.
    pub(super) fn composite_shows_ghost(&self) -> bool {
        let ghost = self.popover_ghost.borrow();
        let Some((gx, gy, gw, gh, pixels, at)) = ghost.as_ref() else { return false };
        let key = self.popover_rect.get();
        if at.elapsed() > std::time::Duration::from_secs(1) || key < 0 { return false; }
        let (x, y, w, h) = unpack_rect(key);
        let handle = self.window.window_handle();
        let scale = window_shape::scale_for(handle, self.window.size().width);
        let r = 34.min(w).min(h);
        let size = (r as f64 * scale).round().max(1.0) as i32;
        for (dx, dy) in [(0, 0), (w - r, 0), (0, h - r), (w - r, h - r)] {
            let cx = ((x + dx) as f64 * scale).round() as i32;
            let cy = ((y + dy) as f64 * scale).round() as i32;
            let (ix, iy) = (cx.max(*gx), cy.max(*gy));
            let (iw, ih) = ((cx + size).min(gx + gw) - ix, (cy + size).min(gy + gh) - iy);
            if iw <= 0 || ih <= 0 || iw * ih * 4 < size * size { continue; }
            let Some(now) = window_shape::rect_rgba(handle, ix, iy, iw, ih) else { continue };
            let same = (0..ih).all(|row| (0..iw).all(|col| {
                let a = ((row * iw + col) * 4) as usize;
                let b = (((iy - gy + row) * gw + (ix - gx + col)) * 4) as usize;
                (0..3).all(|c| now[a + c].abs_diff(pixels[b + c]) <= 2)
            }));
            if same { return true; }
        }
        false
    }

    pub(super) fn settle_ext(&self, delay: i64) {
        self.ext_gen.set(self.ext_gen.get() + 1);
        post_delayed_task(ThreadId::UI, Some(&mut SettleExt::new(self.ext_gen.get())), delay);
    }

    /// Gives the extension pop-up the size its page last asked for.
    pub(super) fn size_ext_popup(&mut self) {
        let Some((width, height)) = self.ext_reported.get() else { return };
        // Store the preferred size. Only layout clamps it to the current
        // window so widening the window restores the full popup.
        let (width, height) = (width.clamp(25, 800), height.clamp(25, 600));
        self.ext_sizes.insert(self.ext_size_key.clone(), (width, height));
        // Content measurement feeds the view size and vice versa: ignore
        // sub-pixel jitter so the popup cannot creep or oscillate.
        if width.abs_diff(self.ext_popup_width) <= 2 && height.abs_diff(self.ext_popup_height) <= 2 { return; }
        self.ext_popup_width = width;
        self.ext_popup_height = height;
        self.layout_views();
    }

    pub(super) fn ext_photo_current(&self) -> bool {
        let size = self.window.size();
        self.ext_photo.get().is_some_and(|(_, w, h)| (w, h) == (size.width, size.height))
    }

    /// The page pixels anywhere the popup can reach, for outside its rounded
    /// corners at any size: (x, window size, CSS layer). Not while a closing card is still on screen.
    fn ext_photo_layer(&self) -> Option<(i32, i32, i32, String)> {
        let waited = self.ext_opened_at.get().is_some_and(|t| t.elapsed().as_millis() > 500);
        let closing = self.ext_closed_at.get().is_some_and(|t| t.elapsed().as_millis() < 60);
        if !waited && (closing || self.popover_up.get() || self.composite_shows_ghost()) { return None; }
        let size = self.window.size();
        let y = self.ext_popup_y.unwrap_or(TOOLBAR_BOTTOM.load(Ordering::Relaxed)).clamp(1, (size.height - 1).max(1));
        let w = 800.min(size.width);
        let h = 600.min(size.height - y).max(1);
        let center = self.ext_anchor_right.get().map_or(self.ext_popup_x, |off| size.width - off);
        let x = (center - w / 2).clamp(0, size.width - w);
        if window_shape::wayland() { return self.ext_shots_layer([size.width, size.height, x, y, w, h]).map(|layer| (x, size.width, size.height, layer)); }
        let handle = self.window.window_handle();
        let scale = window_shape::scale_for(handle, size.width);
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        let photo = window_shape::rect_rgba(handle, px(x), px(y), px(w), px(h)).and_then(|pixels| bitmap_data(&pixels, px(w), px(h), true));
        let layer = photo.map_or(String::new(), |jpeg| format!("url(data:image/jpeg;base64,{jpeg}) var(--browsella-x, 0px) 0 / {}px {}px no-repeat fixed, ", f64::from(px(w)) / scale, f64::from(px(h)) / scale));
        Some((x, size.width, size.height, layer))
    }

    /// The page behind the pop-up may have changed: its corner photo must be taken again.
    pub(super) fn forget_ext_photo(&self) {
        self.ext_photo.set(None);
        EXT_SHOTS.set(ExtShots::default());
    }

    pub(super) fn sample_ext_photo(&self) {
        let Some(frame) = self.ext_popup.as_ref().and_then(|v| v.browser()).and_then(|b| b.main_frame()) else { return };
        let size = self.window.size();
        let early = self.ext_early_photo.take().filter(|(_, w, h, _)| (*w, *h) == (size.width, size.height));
        let Some((x, width, height, layer)) = early.or_else(|| self.ext_photo_layer()) else { return };
        let flat = format!("#{:06x}", window_bg_color() & 0xffffff);
        let script = format!("{{const s=document.documentElement.style;s.setProperty('--browsella-under','{flat}');s.setProperty('--browsella-x','{}px');s.setProperty('background','{layer}color-mix(in srgb, var(--accent, transparent) 30%, {flat})','important');}}", x - unpack_rect(self.ext_bounds_key.get().max(0)).0);
        frame.execute_java_script(Some(&script.as_str().into()), None, 0);
        self.ext_photo.set(Some((x, width, height)));
    }

    pub(super) fn close_ext_popup(&mut self) {
        self.window.remove_accelerator(4);
        // Hide and force-close the browser now, but destroy the overlay/view
        // only once the browser has closed (destroy_closed_ext_popup, fed by
        // on_before_close): destroying the view while the browser is still
        // tearing down aborts CEF (CHECK) for slower popups (Dark Reader).
        if let Some(overlay) = &self.ext_popup_overlay {
            overlay.set_visible(0);
        }
        if self.ext_shown.get() { self.ext_closed_at.set(Some(std::time::Instant::now())); }
        self.ext_early_photo.set(None);
        let view = self.ext_popup.take();
        let overlay = self.ext_popup_overlay.take();
        self.ext_popup_dir = None;
        self.ext_popup_y = None;
        self.forget_ext_photo();
        self.ext_bounds_key.set(-1);
        self.ext_anchor_right.set(None);
        self.ext_opened_at.set(None);
        self.ext_shown.set(false);
        self.ext_gen.set(self.ext_gen.get() + 1);
        if let (Some(view), Some(overlay)) = (view, overlay) {
            let id = view.browser().map(|b| b.identifier()).unwrap_or(-1);
            if let Some(host) = view.browser().and_then(|b| b.host()) {
                host.close_browser(1);
            }
            self.retired_ext_popups.push((id, overlay, view));
            // Its menu or dialog goes with it.
            if asks::EXT_POPUP.swap(-1, Ordering::Relaxed) != -1 && asks::tab() == Some(id) { let _ = self.set_popover(None); }
        }
    }

    /// Destroy overlay/view for a popup browser that has now closed.
    pub(super) fn destroy_closed_ext_popup(&mut self, browser_id: i32) {
        // Closed by its own page: the view has no browser any more.
        if self.ext_popup.as_ref().is_some_and(|view| view.browser().is_none_or(|b| b.identifier() == browser_id)) {
            if let Some(overlay) = self.ext_popup_overlay.take() {
                overlay.set_visible(0);
                overlay.destroy();
            }
            self.ext_popup.take();
            self.ext_popup_dir = None;
            asks::EXT_POPUP.store(-1, Ordering::Relaxed);
            if asks::tab() == Some(browser_id) { let _ = self.set_popover(None); }
            self.window.remove_accelerator(4);
            self.ext_popup_y = None;
            self.forget_ext_photo();
            self.ext_bounds_key.set(-1);
            self.ext_anchor_right.set(None);
            self.ext_opened_at.set(None);
            self.ext_shown.set(false);
        }
        let mut keep = Vec::new();
        for (id, overlay, view) in std::mem::take(&mut self.retired_ext_popups) {
            if id == browser_id || id == -1 {
                overlay.destroy();
                drop(view);
            } else {
                keep.push((id, overlay, view));
            }
        }
        self.retired_ext_popups = keep;
    }

    fn ext_usable(&self, dir: &str) -> bool {
        self.loaded_extensions.contains(dir) && !self.disabled_extensions.iter().chain(&self.unapproved_extensions).any(|d| d == dir)
    }

    pub(super) fn warm_ext_popup(&mut self, dir: &str) -> Option<()> {
        if !self.ext_usable(dir) || self.ext_popup_dir.as_deref() == Some(dir) { return Some(()); }
        if self.ext_warm.as_ref().is_none_or(|(warm, ..)| warm != dir) {
            self.cool_ext_popup();
            let view = chrome_view(&format!("chrome-extension://{}{EXT_WARM_PAGE}", extensions::read_extension_meta(dir).id), ExtensionPopupClient::new());
            view.set_visible(0);
            let overlay = self.window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 1)?;
            overlay.set_visible(0);
            self.ext_warm = Some((dir.to_owned(), overlay, view));
        }
        self.ext_warm_gen += 1;
        post_delayed_task(ThreadId::UI, Some(&mut CoolExtPopup::new(self.ext_warm_gen)), 10_000);
        Some(())
    }

    pub(super) fn cool_ext_popup(&mut self) {
        let Some((_, overlay, view)) = self.ext_warm.take() else { return };
        let browser = view.browser();
        if let Some(host) = browser.as_ref().and_then(|b| b.host()) { host.close_browser(1); }
        // Destroyed once its browser has closed, as in close_ext_popup.
        self.retired_ext_popups.push((browser.map_or(-1, |b| b.identifier()), overlay, view));
    }

    pub(super) fn open_ext_popup(&mut self, dir: &str, x: Option<i32>, y: Option<i32>) -> Option<()> {
        if self.page_fullscreen.get().is_some() { return None; }
        // A popup whose browser already went away must not eat the next click
        // as a toggle: clean it up and open a fresh one instead.
        let alive = self.ext_popup.as_ref().is_some_and(|view| view.browser().is_some());
        if self.ext_popup_dir.as_deref() == Some(dir) && alive {
            self.close_ext_popup();
            return Some(());
        }
        if !self.ext_usable(dir) { return None; }
        // Pressing its button moves focus, which can close the popup before the
        // click arrives: that click meant close, not open again.
        if self.ext_unfocused.take().is_some_and(|(last, at)| last == dir && at.elapsed().as_millis() < 400) { return Some(()); }
        if self.ext_popup.is_some() { self.close_ext_popup(); }
        let meta = extensions::read_extension_meta(dir);
        let popup = meta.popup?;
        self.open_ext_page(dir, &format!("chrome-extension://{}/{}", meta.id, popup), x, y)
    }

    /// An extension's page as a card under the toolbar: its button's pop-up, or a pop-up window it asked for.
    pub(super) fn open_ext_page(&mut self, dir: &str, url: &str, x: Option<i32>, y: Option<i32>) -> Option<()> {
        self.close_ext_popup();
        let _ = self.set_popover(None);
        // Transparent-background view (like the popover) so extension pages
        // with rounded/transparent edges composite over the page instead of
        // painting an opaque square behind them.
        let warm = self.ext_warm.take_if(|(warm, _, view)| warm == dir && view.browser().is_some());
        let (view, overlay) = match warm {
            Some((_, overlay, view)) => {
                if let Some(frame) = view.browser().and_then(|b| b.main_frame()) { frame.load_url(Some(&url.into())); }
                (view, overlay)
            }
            None => {
                let view = chrome_view(url, ExtensionPopupClient::new());
                view.set_visible(0);
                let overlay = self.window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 1)?;
                (view, overlay)
            }
        };
        self.ext_popup_x = x.unwrap_or(self.window.size().width - 120);
        self.ext_anchor_right.set(x.map(|cx| self.window.size().width - cx));
        self.ext_opened_at.set(Some(std::time::Instant::now()));
        self.ext_had_focus.set(false);
        self.ext_shown.set(false);
        self.ext_gen.set(self.ext_gen.get() + 1);
        self.ext_popup_y = y;
        self.ext_size_key = url.split(['?', '#']).next().unwrap_or(url).to_owned();
        let known = self.ext_sizes.get(&self.ext_size_key).copied();
        self.ext_size_known.set(known.is_some());
        self.ext_loading.set(known.is_some());
        self.ext_reported.set(None);
        (self.ext_popup_width, self.ext_popup_height) = known.unwrap_or((EXT_POPUP_WIDTH, EXT_POPUP_HEIGHT));
        self.ext_popup = Some(view);
        self.ext_popup_overlay = Some(overlay);
        self.ext_popup_dir = Some(dir.to_owned());
        // Photographed before it is on screen: an undrawn page would show it through.
        self.forget_ext_photo();
        let photo = self.ext_photo_layer();
        self.ext_early_photo.set(photo);
        // Underneath the page until SettleExt raises it.
        self.layout_views();
        if let (Some(view), Some(overlay)) = (&self.ext_popup, &self.ext_popup_overlay) {
            view.set_visible(1);
            overlay.set_visible(1);
        }
        self.raise_tabs();
        if let Some(v) = &self.ext_popup { v.request_focus(); }
        // The popup page must receive keys (typing, Escape handling
        // in-page) while it is open. Positive set only — see ChromeFocus.
        if let Some(view) = &self.ext_popup {
            if let Some(host) = view.browser().and_then(|b| b.host()) { host.set_focus(1); }
        }
        // Escape closes the popup even while its page owns the keyboard.
        self.window.set_accelerator(4, 0x1B, 0, 0, 0, 1);
        Some(())
    }

    /// Puts the open extension pop-up's own menu or dialog above it again; false when it has none.
    pub(super) fn raise_ext_card(&self) -> bool {
        if !ext_asks(&self.popover_kind) { return false; }
        if self.popover_shown.get() && !self.popover_low.get() { if let Some(card) = &self.popover_overlay { card.set_visible(1); } }
        true
    }

    /// Open (or switch) the popover view, or hide it when `kind` is `None`.
    /// The main chrome view renders no popovers in native mode; it only sends
    /// the kind and mirrors the pressed state we echo back.
    pub(super) fn set_popover(&mut self, kind: Option<String>) -> Option<()> {
        // Nothing opens over a fullscreen video.
        if kind.is_some() && self.page_fullscreen.get().is_some() { return None; }
        if kind.as_ref().is_some_and(|name| !POPOVER_KINDS.contains(&name.as_str()) && tab_menu_anchor(name).is_none()
            && asks::kind().as_ref() != Some(name)) { return None; }
        // Never had the keyboard (the fill offer): the page may be typed in right now.
        let quiet = self.popover_quiet.get() && self.tab_focused();
        let was_ask = self.popover_kind.as_ref().is_some_and(|name| name.starts_with("ask:"));
        if asks::kind() != kind { asks::cancel(); }
        if self.popover_kind.as_deref() != kind.as_deref() {
            self.capture_popover_ghost();
            self.popover_gen.set(self.popover_gen.get() + 1);
            self.popover_sample_pending.set(false);
            self.popover_shown.set(false);
            self.popover_ready.set(false);
            self.popover_quiet.set(false);
            if kind.is_some() { self.start_under_capture(); }
        }
        // An extension pop-up stays under its own menu or dialog.
        if kind.is_some() && !ext_asks(&kind) { self.close_ext_popup(); }
        match &kind {
            None => {
                // Closing a focused popover (Escape, a menu item) hands focus back to the chrome.
                if let Some(ext) = self.ext_popup.as_ref().filter(|_| was_ask) { ext.request_focus(); }
                // The page that asked gets it, unless a click on a page closed the card.
                else if let Some(page) = asks::other_page().filter(|_| was_ask) { if !self.tab_focused() { page.request_focus(); } }
                else if was_ask { if !quiet { self.refocus(); } }
                else if self.popover.as_ref().is_some_and(|view| View::from(view).has_focus() != 0) {
                    self.chrome.request_focus();
                }
                if let Some(frame) = self.popover_frame() {
                    let _ = frame.execute_java_script(Some(&"location.hash = '';".into()), None, 0);
                }
                // The surface retracts the overlay via PopoverGone when its
                // card unmounts; this delayed hide is only a backstop.
                if self.popover.is_some() {
                    post_delayed_task(ThreadId::UI, Some(&mut HidePopover::new()), 400);
                }
            }
            Some(name) => {
                if self.popover.is_none() {
                    self.create_popover(name, passive_popover(name))?;
                } else if self.popover_kind.as_deref() != Some(name.as_str()) {
                    // Hide until the new card's size arrives and its corners
                    // have been sampled from the page pixels beneath.
                    if !self.popover_low.get() { self.hide_popover_overlay(); }
                    self.popover_up.set(false);
                    // Activation must match the new kind (see creation): a
                    // reused activatable overlay steals omnibox host focus
                    // when switching to suggestions, so destroy+re-add the
                    // overlay controller with the right can_activate flag.
                    let needed = !passive_popover(name);
                    if needed != self.popover_activatable {
                        if let (Some(view), Some(panel)) = (self.popover.clone(), self.popover_clip.clone()) {
                            let window = self.window.clone();
                            if let Some(old) = self.popover_overlay.take() { old.destroy(); }
                            self.popover_low.set(false);
                            if let Some(overlay) = window.add_overlay_view(Some(&mut View::from(&panel)), DockingMode::CUSTOM, if needed { 1 } else { 0 }) {
                                let (width, height) = self.popover_size;
                                overlay.set_bounds(Some(&Rect { x: 0, y: 0, width, height }));
                                overlay.set_visible(0);
                                self.popover_overlay = Some(overlay);
                                self.popover_rect.set(-1); self.popover_activatable = needed;
                            } else {
                                // No overlay to host it: close the browser too (it
                                // leaked, and the next open made a second one) and
                                // leave the kind unset so that open starts clean.
                                if let Some(host) = view.browser().and_then(|b| b.host()) { host.close_browser(1); }
                                self.popover = None;
                                self.popover_clip = None;
                                self.popover_kind = None;
                                if let Some(frame) = self.chrome.browser().and_then(|b| b.main_frame()) {
                                    let _ = frame.execute_java_script(Some(&"dispatchEvent(new CustomEvent('browsella-popover-kind', {detail: null}));".into()), Some(&CHROME.into()), 0);
                                }
                                return None;
                            }
                        }
                    }
                    if let Some(frame) = self.popover_frame() {
                        // A hash set while the surface's first load is still
                        // running is lost (it kept showing the old kind):
                        // load the new kind's URL instead.
                        if self.popover.as_ref().and_then(|v| v.browser()).is_some_and(|b| b.is_loading() != 0) {
                            frame.load_url(Some(&format!("{POPOVER}#{name}").as_str().into()));
                        } else {
                            let script = format!("location.hash = {};", serde_json::to_string(&format!("#{name}")).ok()?);
                            let _ = frame.execute_java_script(Some(&script.as_str().into()), None, 0);
                        }
                    }
                }
                if let Some(view) = &self.popover {
                    View::from(view).set_focusable(if passive_popover(name) { 0 } else { 1 });
                }
            }
        }
        let changed = self.popover_kind.as_deref() != kind.as_deref();
        self.popover_kind = kind.clone();
        // Omnibox placement is kept across kinds: the UI dedupes popoverPlace, and readers are suggestions-gated.
        if changed {
            // Keep the header buttons' pressed state in sync with the view.
            if let Some(frame) = self.chrome.browser().and_then(|browser| browser.main_frame()) {
                let detail = serde_json::to_string(&kind).ok()?;
                let script = format!("dispatchEvent(new CustomEvent('browsella-popover-kind', {{detail: {detail}}}));");
                let _ = frame.execute_java_script(Some(&script.as_str().into()), Some(&CHROME.into()), 0);
            }
        }
        self.layout_views();
        if kind.is_some() && changed && !self.popover_sample_pending.get() && !self.popover_shown.get() {
            // Hidden until the card's size report samples and shows it (a kind change resets popover_ready).
            // A sample timer here (30 ms) only delayed every card: the report came first and waited for it.
            if !self.popover_low.get() { self.hide_popover_overlay(); }
        }
        // Suggestions: the popover view is non-focusable (see set_focusable
        // above), but showing its activatable overlay still steals host
        // focus in practice; PopoverSize re-asserts chrome host focus for
        // suggestions after showing it (see there).
        Some(())
    }

    /// Report install results to the popover view too: in native mode the
    /// Extensions card (and its form) live there, not in the header view.
    pub(super) fn popover_event(&self, name: &str) {
        let Some(frame) = self.popover_frame() else { return };
        let Ok(encoded) = serde_json::to_string(&format!("browsella-{name}")) else { return };
        let script = format!("dispatchEvent(new Event({encoded}));");
        let _ = frame.execute_java_script(Some(&script.as_str().into()), None, 0);
    }

    /// True when an ext popup is open but keyboard focus has moved to a
    /// view outside it (a tab page, the chrome, or the popover surface).
    /// CEF Views has no window mouse-down callback, so page clicks (which
    /// never reach the chrome view's pointerdown handler) are detected by
    /// the resulting focus change on the next bridge poll (<=250ms).
    pub(super) fn ext_outside_focused(&self) -> bool {
        let Some(ext) = &self.ext_popup else { return false };
        if !self.ext_shown.get() { return false; }
        // Any other card closes the pop-up, so this one is its own menu or dialog.
        if self.popover_kind.as_ref().is_some_and(|kind| kind.starts_with("ask:")) { return false; }
        if View::from(ext).has_focus() != 0 { self.ext_had_focus.set(true); return false; }
        if self.ext_opened_at.get().is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400)) { return false; }
        // Focus never reached the popup (e.g. the opening click also activated
        // the window): the toolbar still holding focus is not an outside click,
        // only a page click is. Closing here made Bitwarden flash and vanish.
        if !self.ext_had_focus.get() { return self.tab_focused(); }
        let Some(focused) = self.window.focused_view() else { return false };
        let mut ext_view = View::from(ext);
        focused.is_same(Some(&mut ext_view)) == 0
    }
}
