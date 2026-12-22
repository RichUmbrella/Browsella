// SPDX-License-Identifier: GPL-3.0-or-later
//! Where every view sits, and the page corners and glass behind them.
use super::*;

/// Pack a rect into one i64 for equality guards (values are window DIP
/// coordinates, well under 2^16 each in practice; mask to be safe).
// A DevTools clip can temporarily resize the live CEF surface. Concurrent
// clips may restore each other's tiny bounds. Capture the unmodified chrome
// viewport once and crop locally. Only corner pixels may enter a web page.
#[derive(Clone)]
pub(super) struct CornerCapture {
    pub(super) tab: i32,
    pub(super) rect: i64,
    pub(super) generation: u64,
    pub(super) window: (i32, i32),
    pub(super) wanted: [bool; 4],
    pub(super) colors: [String; 4],
    pub(super) look: u64,
}

/// What corner patches were cut for: the toolbar's pixels under the page's corners depend only on these.
type CornerKey = (i64, (i32, i32), [String; 4], u64);

impl CornerCapture {
    fn key(&self) -> CornerKey { (self.rect, self.window, self.colors.clone(), self.look) }
}

thread_local! {
    /// The last patches cut: they are the same for every tab at that place, so a tab switch, new or closed tab
    /// paints them at once instead of capturing and encoding the whole window again (~25 ms on the UI thread mid-animation).
    static CORNER_CACHE: RefCell<Option<(CornerKey, Vec<(usize, String)>)>> = const { RefCell::new(None) };
    static CORNER_LOOK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The toolbar's look changed (theme, appearance): patches cut before may no longer match it.
pub(super) fn corner_look_changed() { CORNER_LOOK.set(CORNER_LOOK.get() + 1); }

pub(super) const PAGE_CORNER_RADIUS: i32 = 12;

pub(super) fn current_corners(id: i32, generation: u64) -> bool {
    CORNER_GENERATIONS.with_borrow(|m| m.get(&id) == Some(&generation))
}

/// Script that (re)draws corner masks in `colors` (tl,tr,bl,br; empty = square).
/// Fixed, click-through, in a shadow root; styles via CSSOM so page CSP allows it.
pub(super) fn page_corner_script(colors: &[String; 4]) -> String { corner_script(colors, false) }

/// `page_corner_script`, with a hairline along each curve: a pop-up card's page continuing its frame's edge.
pub(super) fn popup_corner_script(colors: &[String; 4]) -> String { corner_script(colors, true) }

fn corner_script(colors: &[String; 4], hairline: bool) -> String {
    let spec = serde_json::to_string(colors).unwrap_or_else(|_| "[]".into());
    let edge = if hairline { "'+'color-mix(in srgb,black 20%,'+c+') '+(r-1.5)+'px,color-mix(in srgb,black 20%,'+c+') '+(r-.5)+'px,'+c+' '+r+'px" } else { "'+c+' '+r+'px" };
    format!("(()=>{{const s={spec},r={PAGE_CORNER_RADIUS};let h=document.getElementById('__browsella_corners');\
if(!s.some(Boolean)){{if(h)h.remove();return}}\
if(!h){{h=document.createElement('browsella-corners');h.id='__browsella_corners';h.attachShadow({{mode:'open'}});document.documentElement.appendChild(h)}}\
h.style.cssText='display:block;position:fixed;inset:0;margin:0;padding:0;border:0;background:none;opacity:1;transform:none;filter:none;pointer-events:none;z-index:2147483647;contain:strict';\
const p=[['top:0;left:0','100% 100%'],['top:0;right:0','0 100%'],['bottom:0;left:0','100% 0'],['bottom:0;right:0','0 0']];\
h.shadowRoot.replaceChildren(...s.map((c,i)=>{{const d=document.createElement('div');if(c)d.style.cssText='position:absolute;width:'+r+'px;height:'+r+'px;'+p[i][0]+';background:radial-gradient(circle at '+p[i][1]+',transparent '+(r-{fade})+'px,{edge})';return d}}))}})()", fade = if hairline { 2.25 } else { 0.75 })
}

pub(super) fn schedule_page_corners(id: i32) {
    let generation = CORNER_GENERATIONS.with_borrow_mut(|m| {
        let value = m.entry(id).or_default();
        *value += 1;
        *value
    });
    post_delayed_task(ThreadId::UI, Some(&mut PageCorners::new(id, generation)), 160);
}

pub(super) fn unpack_rect(k: i64) -> (i32, i32, i32, i32) {
    (((k >> 48) & 0xffff) as i32, ((k >> 32) & 0xffff) as i32, ((k >> 16) & 0xffff) as i32, (k & 0xffff) as i32)
}

pub(super) fn rect_key(x: i32, y: i32, w: i32, h: i32) -> i64 {
    ((x as i64 & 0xffff) << 48) | ((y as i64 & 0xffff) << 32) | ((w as i64 & 0xffff) << 16) | (h as i64 & 0xffff)
}

pub(super) fn bitmap_png(pixels: &[u8], w: i32, h: i32) -> Option<String> { bitmap_data(pixels, w, h, false) }

/// `fast`: JPEG at full quality. PNG takes 130 ms for a large photographic picture.
pub(super) fn bitmap_data(pixels: &[u8], w: i32, h: i32, fast: bool) -> Option<String> {
    let image = image_create()?;
    if image.add_bitmap(1.0, w, h, ColorType::RGBA_8888, AlphaType::OPAQUE, Some(pixels)) == 0 { return None; }
    let (mut width, mut height) = (0, 0);
    let png = if fast { image.as_jpeg(1.0, 100, Some(&mut width), Some(&mut height)) } else { image.as_png(1.0, 0, Some(&mut width), Some(&mut height)) }?;
    let mut bytes = vec![0; png.size()];
    if png.data(Some(&mut bytes), 0) != bytes.len() { return None; }
    Some(CefString::from(&base64_encode(Some(&bytes))).to_string())
}

/// Cuts the wanted page-corner patches out of a whole-chrome JPEG capture, as base64 PNGs.
/// Runs off the UI thread: decoding the full-window capture took ~65 ms there on every relayout.
fn corner_crops(job: &CornerCapture, data: &str) -> Option<Vec<(usize, String)>> {
    let jpeg = base64_decode(Some(&data.into()))?;
    let mut bytes = vec![0; jpeg.size()];
    if jpeg.data(Some(&mut bytes), 0) != bytes.len() { return None; }
    let image = image_create()?;
    if image.add_jpeg(1.0, Some(&bytes)) == 0 { return None; }
    let (mut width, mut height) = (0, 0);
    let bitmap = image.as_bitmap(1.0, ColorType::RGBA_8888, AlphaType::OPAQUE, Some(&mut width), Some(&mut height))?;
    let (ww, wh) = job.window;
    if ww <= 0 || wh <= 0 || width <= 0 || height <= 0 { return None; }
    let (x, y, w, h) = unpack_rect(job.rect);
    let r = PAGE_CORNER_RADIUS;
    if w < r || h < r || x+w > ww || y+h > wh { return None; }
    let scale = width as f64 / ww as f64;
    if (scale * wh as f64 - height as f64).abs() > 3.0 { return None; }
    let size = (r as f64 * scale).round() as i32;
    if !(1..=256).contains(&size) || size > width.min(height) { return None; }
    let mut crops = Vec::new();
    for (n, (sx, sy)) in [(x,y), (x+w-r,y), (x,y+h-r), (x+w-r,y+h-r)].into_iter().enumerate() {
        if !job.wanted[n] { continue; }
        let left = ((sx as f64 * scale).round() as i32).min(width-size);
        let top = ((sy as f64 * scale).round() as i32).min(height-size);
        let mut buffer = vec![0; size as usize * 4];
        let mut pixels = vec![0; (size * size * 4) as usize];
        for (row, line) in pixels.chunks_exact_mut(size as usize * 4).enumerate() {
            let offset = ((top as usize + row) * width as usize + left as usize) * 4;
            if bitmap.data(Some(&mut buffer), offset) != line.len() { return None; }
            line.copy_from_slice(&buffer);
        }
        crops.push((n, bitmap_png(&pixels, size, size)?));
    }
    Some(crops)
}

wrap_task! {
    pub(super) struct DecodeCorners { job: CornerCapture, data: String }
    impl Task {
        fn execute(&self) {
            let Some(crops) = corner_crops(&self.job, &self.data) else { return };
            post_task(ThreadId::UI, Some(&mut PaintCorners::new(self.job.clone(), crops)));
        }
    }
}

wrap_task! {
    struct PaintCorners { job: CornerCapture, crops: Vec<(usize, String)> }
    impl Task {
        fn execute(&self) {
            CORNER_CACHE.with_borrow_mut(|cache| *cache = Some((self.job.key(), self.crops.clone())));
            if !current_corners(self.job.tab, self.job.generation) { return; }
            SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() { if let Some(shell) = slot.as_ref() { shell.paint_corners(&self.job, &self.crops); } });
        }
    }
}

impl Shell {
    pub(super) fn layout_views(&self) {
        if !self.presented.get() { return; }
        let size = self.window.size();
        let win_w = size.width.max(1);
        let win_h = size.height.max(1);
        let header_h = HEADER_HEIGHT.load(Ordering::Relaxed).min(win_h).max(36);
        // The page sits below a fixed top inset; the chrome is a top-most
        // overlay, so growing it for suggestions/popovers never reflows or
        // shrinks the page. The inset changes with the collapsed header (or a
        // full-page Settings view), never with an open popover.
        // Replacing the layout manager and re-showing the overlay on every
        // call drops keyboard focus from the active page. Only relayout when
        // the inset or window size changed; overlay bounds (cheap, no focus
        // effect) are still refreshed on every call.
        let sidebar_w = SIDEBAR_WIDTH.load(Ordering::Relaxed).clamp(0, 400);
        // Sidebar-width-only AND window-size-only changes must NOT replace
        // the layout manager: that flashed the chrome strips each frame
        // (sidebar) and loses tab widgets on resize (each drag step
        // replaced the LM and the tab layer never committed again).
        // Tab overlays below use custom bounds, so they still follow;
        // the (empty) content panel's box inset catches up on the next
        // real relayout (header inset change).
        let right = SIDEBAR_RIGHT.load(Ordering::Relaxed);
        let relayout = self.layout_inset.get() != header_h || self.layout_right.get() != right;
        if relayout {
            let layout = self.window.set_to_box_layout(Some(&BoxLayoutSettings {
                horizontal: 0,
                cross_axis_alignment: cef::sys::cef_axis_alignment_t::CEF_AXIS_ALIGNMENT_STRETCH.into(),
                inside_border_insets: if right { Insets { top: header_h, right: sidebar_w, ..Default::default() } }
                    else { Insets { top: header_h, left: sidebar_w, ..Default::default() } },
                ..Default::default()
            })).unwrap();
            layout.set_flex_for_view(Some(&mut View::from(&self.content_panel)), 1);
            self.window.invalidate_layout();
            self.window.layout();
            // Relayout drops keyboard focus; the omnibox may be mid-typing.
            if self.chrome_focus && self.ext_popup.is_none() { self.chrome.request_focus(); }
            self.layout_inset.set(header_h);
            self.layout_sidebar.set(sidebar_w);
            self.layout_right.set(right);
        }
        if let Some(overlay) = &self.chrome_overlay {
            // The chrome overlay is ALWAYS full window height (its surface
            // is transparent below the header; active tab overlays above it
            // cover the page area and take its clicks). Resizing it between
            // header height and full height at sidebar toggle endpoints
            // presented a cleared frame — the end-of-animation flash.
            // Skip redundant set_bounds: fit() fires on most renders, and a
            // same-rect set_bounds still resizes/repaints the surface.
            let key = rect_key(0, 0, win_w, win_h);
            if self.chrome_rect.get() != key {
                overlay.set_bounds(Some(&Rect { x: 0, y: 0, width: win_w, height: win_h }));
                self.chrome_rect.set(key);
            }
            // Only a real relayout (new inset/size/sidebar) re-shows the
            // overlay; bounds-only refreshes must not disturb focus.
            if relayout { overlay.set_visible(1); }
        }
        // Tab overlays composite above the chrome overlay inside the content
        // rect (right of the sidebar inset, below the header inset). A
        // full-page chrome surface (Settings/History/Extensions/...) reports
        // the full window height as its header, covering the tabs entirely.
        // A page in HTML fullscreen (video) covers the whole window.
        let full = self.page_fullscreen.get().map(|(id, _)| id);
        let page_full = full.is_some() && self.tabs.get(self.active).and_then(|t| t.browser()).map(|b| b.identifier()) == full;
        let (header_h, sidebar_w) = if page_full { (0, 0) } else { (header_h, sidebar_w) };
        let covered = !page_full && header_h >= win_h;
        // Sliding: full width, the right part outside the window, so only the place changes per frame.
        let cw = if SIDEBAR_SLIDING.load(Ordering::Relaxed) && !right { win_w } else { win_w - sidebar_w }.max(1);
        // Where the page area starts: after a left sidebar, at the edge when it is on the right.
        let page_x = if right { 0 } else { sidebar_w };
        let ch = win_h.saturating_sub(header_h).max(1);
        let tab_id = |tab: &BrowserView| tab.browser().map(|b| b.identifier());
        let active_id = self.tabs.get(self.active).and_then(|t| tab_id(t));
        // A full page over the tabs, or another tab, ends the wait.
        let arriving = self.arriving.get().filter(|(new, _)| !covered && Some(*new) == active_id);
        let split = self.split_shown();
        let split_on = !page_full && split.is_some() && split != active_id;
        let mut visible_idx: Vec<usize> = Vec::new();
        if !covered {
            for (i, tab) in self.tabs.iter().enumerate() {
                let is_split = split_on && tab_id(tab) == split && tab_id(tab) != active_id;
                if i == self.active || is_split { visible_idx.push(i); }
            }
        }
        let left_idx = visible_idx.iter().copied().find(|&i| {
            self.split_left.is_some() && tab_id(&self.tabs[i]) == self.split_left
        }).unwrap_or_else(|| visible_idx.first().copied().unwrap_or(usize::MAX));
        let split_two = visible_idx.len() >= 2;
        // Hide outgoing tabs first: showing the incoming tab before hiding
        // the outgoing one can present a both-visible intermediate frame
        // (the old tab's page/background bleeding around the new surface).
        for (i, overlay) in self.tab_overlays.iter().enumerate() {
            let Some(overlay) = overlay else { continue };
            if arriving.is_some_and(|(_, old)| tab_id(&self.tabs[i]) == Some(old)) { continue; }
            if !visible_idx.contains(&i) && self.tab_visible.get(i).map_or(true, |c| c.get() != 0) {
                overlay.set_visible(0);
                if let Some(cell) = self.tab_visible.get(i) { cell.set(0); }
            }
        }
        super::devtools_dock::begin();
        for (i, overlay) in self.tab_overlays.iter().enumerate() {
            let Some(overlay) = overlay else { continue };
            let visible = visible_idx.contains(&i);
            if visible {
                let (x, w) = if split_two && i != left_idx {
                    let left_w = (cw.saturating_sub(2)) / 2;
                    (page_x + left_w + 2, cw - left_w - 2)
                } else if split_two {
                    (page_x, (cw.saturating_sub(2)) / 2)
                } else {
                    // A new start tab paints beside the window first (`arrive_from`), all but one pixel:
                    // a view wholly outside never gets a frame.
                    (if arriving.is_some() { page_x + win_w - 1 } else { page_x }, cw)
                };
                // Keep the cleared-surface colour matched to what the tab
                // currently shows: the artwork's dimmed average for the
                // start page, opaque white for web pages (their normal bg).
                if let Some(cell) = self.tab_bg_colours.get(i) {
                    let is_start = self.tabs[i].browser().and_then(|browser| browser.main_frame())
                        .map(|frame| CefString::from(&frame.url()).to_string())
                        .map(|url| url.starts_with("browsella://start"))
                        .unwrap_or(false);
                    let desired = if is_start { START_BG.load(Ordering::Relaxed) } else { 0xffff_ffff };
                    if cell.get() != desired {
                        self.tabs[i].set_background_color(desired);
                        cell.set(desired);
                    }
                }
                let w = w.max(1);
                // Docked developer tools take the bottom of their tab's page area.
                let dock = self.tabs[i].browser().and_then(|b| super::devtools_dock::height(b.identifier(), ch)).unwrap_or(0);
                let ch = (ch - dock).max(1);
                if dock > 0 { super::devtools_dock::place(Rect { x, y: header_h + ch + 2, width: w, height: dock - 2 }); }
                let key = rect_key(x, header_h, w, ch);
                let prev = self.tab_rects.get(i).map(|cell| cell.get());
                // Deadband: never resize the native surface for a <=1px
                // x/w delta. A 1px final tick at animation end otherwise
                // presents a cleared frame until the (area-proportional)
                // repaint lands — visible at large window sizes, sub-frame
                // at small ones. On tolerance-hit the stored key stays, so
                // accumulated steps still apply every 2px during animation.
                // A move without a resize never clears the frame, so it is always exact.
                let one_px = prev.is_some_and(|k| k >= 0 && (k >> 16) & 0xffff != w as i64
                    && ((k >> 32) & 0xffff) == header_h as i64
                    && (k & 0xffff) == ch as i64
                    && ((x as i64 - ((k >> 48) & 0xffff)).abs() <= 1)
                    && ((w as i64 - ((k >> 16) & 0xffff)).abs() <= 1));
                if prev != Some(key) && !one_px {
                    overlay.set_bounds(Some(&Rect { x, y: header_h, width: w, height: ch }));
                    if let Some(cell) = self.tab_rects.get(i) { cell.set(key); }
                    if let Some(b) = self.tabs[i].browser() { schedule_page_corners(b.identifier()); }
                }
            }
            let leaving = arriving.is_some_and(|(_, old)| tab_id(&self.tabs[i]) == Some(old));
            if leaving { continue; }
            let vis = visible as i32;
            let vis_changed = self.tab_visible.get(i).map_or(true, |c| c.get() != vis);
            // A relayout re-shows the full-height chrome overlay, which raises it
            // over the page: re-show visible tabs so they stack above it again.
            if vis_changed || (relayout && visible) {
                overlay.set_visible(vis);
                if let Some(cell) = self.tab_visible.get(i) { cell.set(vis); }
                if visible { if let Some(b) = self.tabs[i].browser() { schedule_page_corners(b.identifier()); } }
            }
        }
        super::devtools_dock::finish(relayout);
        // Over the tabs, under menus.
        place_popup_cards(&self.window, relayout, page_full);
        let page = self.tab_overlays.get(self.active).and_then(Option::as_ref).map(OverlayController::bounds);
        reader_view::place(active_id.filter(|_| !covered).zip(page), relayout);
        if relayout {
            if self.popover_shown.get() && !self.popover_low.get() { if let Some(o) = &self.popover_overlay { o.set_visible(1); } }
            if self.ext_shown.get() { if let Some(o) = &self.ext_popup_overlay { o.set_visible(1); } }
            self.raise_ext_card();
            TABS_SHOWN.set(Some(std::time::Instant::now()));
            // Re-showing an activatable tab overlay takes focus; give it back to the chrome if it owned it.
            if self.chrome_focus && self.ext_popup.is_none() { self.focus_chrome(); }
            let _ = post_delayed_task(ThreadId::UI, Some(&mut Refocus::new()), 30);
        }
        self.shape_main_window(false);
        // The popover is a separate view so the opaque chrome base never shows
        // beside it: the view is exactly the card and the page surrounds it.
        // Anchor popups below the toolbar, not at the (possibly full-height)
        // header inset: with Settings/a full page open, header_h is the whole
        // window height and anchoring there put popups at/below the bottom
        // edge. Suggestions anchor at the omnibox bottom relayed by the
        // chrome view; other popovers/ext popups use the last collapsed
        // toolbar bottom.
        let toolbar_bottom = TOOLBAR_BOTTOM.load(Ordering::Relaxed).min(win_h.saturating_sub(1)).max(1);
        // A full page (Settings) covers the tab: nothing would hide a card parked below it.
        if self.popover_low.get() && header_h >= win_h { self.hide_popover_overlay(); }
        if self.popover_overlay.is_some() && self.popover.is_some() {
            if self.popover_kind.is_some() {
                let (mut width, height) = self.popover_size;
                let mut x = (win_w - width - 10).max(0);
                let mut y = toolbar_bottom;
                let mut room = win_h - 16;
                if self.popover_kind.as_deref() == Some("suggestions") {
                    if let (Some(px), Some(pw)) = (self.popover_x, self.popover_w) {
                        width = pw.clamp(160, win_w.max(160));
                        x = px.clamp(0, (win_w - width).max(0));
                    }
                    if let Some(py) = self.popover_y {
                        y = py.clamp(1, win_h.saturating_sub(1).max(1));
                    }
                } else if self.popover_kind.as_deref() == Some("siteinfo") || self.popover_x.is_some() && asks::asking_permission() {
                    // Under the shield at the omnibox's left end, not the toolbar's right.
                    if let Some(px) = self.popover_x { x = px.clamp(0, (win_w - width).max(0)); }
                    if let Some(py) = self.popover_y { y = py.clamp(1, (win_h - height).max(1)); }
                } else if self.popover_kind.as_ref().is_some_and(|kind| kind.starts_with("ask:")) && asks::filling().is_some() {
                    // The fill offer: top right of its page, clear of the sign-in form.
                    let page = asks::tab().and_then(|tab| self.tab_index(tab)).and_then(|i| self.tab_overlays.get(i)?.as_ref())
                        .map(OverlayController::bounds).filter(|page| page.width > 0);
                    let (left, across) = page.map_or((0, win_w), |page| (page.x, page.width));
                    x = (left + across - width - 16).clamp(0, (win_w - width).max(0));
                    y = (toolbar_bottom + 12).min((win_h - height).max(1));
                } else if self.popover_kind.as_ref().is_some_and(|kind| kind.starts_with("ask:") && asks::anchor(kind).is_none()) {
                    // Over the page that asked: not the sidebar, nor the other half of a split view.
                    let page = asks::tab().and_then(|tab| self.tab_index(tab)).and_then(|i| self.tab_overlays.get(i)?.as_ref())
                        .map(OverlayController::bounds).filter(|page| page.width > 0);
                    let (left, across) = page.map_or((0, win_w), |page| (page.x, page.width));
                    x = (left + (across - width) / 2).clamp(0, (win_w - width).max(0));
                    y = (toolbar_bottom + 24).min((win_h - height).max(1));
                } else if let Some((px, py)) = self.popover_kind.as_deref().and_then(|kind| tab_menu_anchor(kind).or_else(|| asks::anchor(kind))) {
                    x = px.clamp(0, (win_w - width).max(0));
                    y = py.clamp(1, (win_h - height).max(1));
                } else {
                    room = win_h - toolbar_bottom - 8;
                }
                // A card taller than its room ran off the window, its last rows out of reach: its page limits it and scrolls.
                if self.popover_kind.as_deref() != Some("suggestions") && room != self.popover_room.get() && (height > room || self.popover_room.get() != 0) {
                    if let Some(frame) = self.popover_frame() {
                        self.popover_room.set(room);
                        frame.execute_java_script(Some(&format!("window.browsellaRoom={};dispatchEvent(new Event('browsella-room'))", room.max(48)).as_str().into()), None, 0);
                    }
                }
                // popover_size is already fitted to the card's device pixels
                // (see Command::PopoverSize); suggestions use the omnibox width.
                let bw = width.min(win_w).max(1);
                let bh = height.min(win_h.saturating_sub(y)).max(1);
                let key = rect_key(x, y, bw, bh);
                if self.popover_rect.get() != key {
                    let was_shown = self.popover_shown.get();
                    let old = (self.popover_rect.get() >= 0).then(|| unpack_rect(self.popover_rect.get()));
                    let offer = self.popover_kind.as_ref().is_some_and(|kind| kind.starts_with("ask:")) && asks::filling().is_some();
                    if was_shown && (offer || old.is_some_and(|(ox, oy, ow, _)| (ox, oy, ow) == (x, y, bw))) {
                        // Only taller or shorter: the photo behind the card already
                        // covers the new rows, so it resizes in place, never hiding.
                        // The fill offer too: showing it again takes the keyboard from the page.
                        self.popover_rect.set(key);
                        self.place_popover();
                    } else if was_shown {
                        // Moved/resized while shown: debounced settle — keep
                        // the card visible at its old rect and only
                        // hide->bounds->resample once changes stop for
                        // 120ms (per-report hide/show blinked black).
                        self.popover_gen.set(self.popover_gen.get() + 1);
                        self.popover_sample_pending.set(false);
                        post_delayed_task(ThreadId::UI, Some(&mut ResamplePopover::new(self.popover_gen.get())), 120);
                    } else {
                        self.popover_rect.set(key);
                        self.place_popover();
                    }
                }
            }
        }
        if let (Some(overlay), Some(ext_popup)) = (&self.ext_popup_overlay, &self.ext_popup) {
            let width = popup_width(self.ext_popup_width, win_w);
            let y = self.ext_popup_y.map(|v| v.clamp(1, win_h.saturating_sub(1).max(1))).unwrap_or(toolbar_bottom);
            let height = self.ext_popup_height.min(win_h.saturating_sub(y)).max(1);
            let x = (self.ext_anchor_right.get().map(|off| win_w - off - width / 2).unwrap_or(self.ext_popup_x - width / 2)).clamp(8, (win_w - width - 8).max(8));
            // Bounds are 1px smaller than measured (CEF viewport = bounds+1,
            // same as the popover overlay) and rect-guarded: a same-rect
            // set_bounds resizes/repaints and presents a cleared frame.
            let bw = (width - 1).max(1);
            let bh = (height - 1).max(1);
            // The window changed under an open popup: step out, retake the photo.
            if self.ext_shown.get() && !self.ext_photo_current() {
                self.ext_shown.set(false);
                self.raise_tabs();
                self.settle_ext(70);
            }
            // The page must cover all of it until then.
            let y = if self.ext_shown.get() { y } else { y.max(header_h + 1) };
            let key = rect_key(x, y, bw, bh);
            if self.ext_bounds_key.get() != key {
                overlay.set_bounds(Some(&Rect { x, y, width: bw, height: bh }));
                self.ext_bounds_key.set(key);
                if let (Some((px, ..)), Some(frame)) = (self.ext_photo.get(), ext_popup.browser().and_then(|b| b.main_frame())) {
                    frame.execute_java_script(Some(&format!("document.documentElement.style.setProperty('--browsella-x','{}px')", px - x).as_str().into()), None, 0);
                }
            }
        }
    }

    // Use the adjacent colour only while the capture is pending. JPEG at quality 100: a PNG of the
    // whole window took Chromium ~110 ms to encode and convert on the UI thread at every tab switch.
    pub(super) fn apply_page_corners(&self, id: i32, generation: u64) {
        let Some(i) = self.tabs.iter().position(|t| t.browser().is_some_and(|b| b.identifier() == id)) else { return round_popup_page_of(id) };
        let Some(frame) = self.tabs[i].browser().and_then(|b| b.main_frame()) else { return };
        let k = self.tab_rects.get(i).map(|c| c.get()).unwrap_or(-1);
        let visible = self.tab_visible.get(i).is_some_and(|c| c.get() != 0);
        let win = self.window.size();
        let mut colors: [String; 4] = Default::default();
        if k >= 0 && visible {
            let (x, y, w, h) = unpack_rect(k);
            let (left, top, right, bottom) = (x > 0, y > 0, x + w < win.width, y + h < win.height);
            let r = PAGE_CORNER_RADIUS;
            let points = [
                if left { (x - 3, y + r) } else { (x + r, y - 3) },
                if top { (x + w - r, y - 3) } else { (x + w + 3, y + r) },
                if left { (x - 3, y + h - r) } else { (x + r, y + h + 3) },
                if right { (x + w + 3, y + h - r) } else { (x + w - r, y + h + 3) },
            ];
            let want = [left || top, right || top, left || bottom, right || bottom];
            let sampled = self.corner_colors_at(points);
            for n in 0..4 { if want[n] { colors[n] = sampled[n].clone(); } }
        }
        frame.execute_java_script(Some(&CefString::from(page_corner_script(&colors).as_str())), None, 0);
        let wanted = colors.each_ref().map(|c| !c.is_empty());
        if !wanted.contains(&true) { return; }
        let job = CornerCapture { tab: id, rect: k, generation, window: (win.width, win.height), wanted, colors, look: CORNER_LOOK.get() };
        if let Some(crops) = CORNER_CACHE.with_borrow(|cache| cache.as_ref().filter(|(key, _)| *key == job.key()).map(|(_, crops)| crops.clone())) {
            self.paint_corners(&job, &crops);
            return;
        }
        let Some(host) = self.chrome.browser().and_then(|b| b.host()) else { return };
        SNAP_OBSERVER.with_borrow_mut(|observer| {
            if observer.is_none() { *observer = host.add_dev_tools_message_observer(Some(&mut SnapObserver::new())); }
        });
        let Some(mut params) = dictionary_value_create() else { return };
        params.set_string(Some(&"format".into()), Some(&"jpeg".into()));
        params.set_int(Some(&"quality".into()), 100);
        let message = host.execute_dev_tools_method(0, Some(&"Page.captureScreenshot".into()), Some(&mut params));
        if message != 0 {
            SNAPS.with_borrow_mut(|m| { m.insert(message, job); });
        }
    }

    /// Paints the corner crops `corner_crops` cut, if the tab is still where it was captured.
    pub(super) fn paint_corners(&self, job: &CornerCapture, crops: &[(usize, String)]) -> Option<()> {
        let i = find_after(&self.tabs, job.tab)?;
        if self.tab_rects.get(i)?.get() != job.rect || self.tab_visible.get(i)?.get() == 0 { return None; }
        let frame = self.tabs[i].browser()?.main_frame()?;
        for (n, data) in crops {
            let (cx, cy) = [(1, 1), (0, 1), (1, 0), (0, 0)][(*n).min(3)];
            let script = format!("(()=>{{const h=document.getElementById('__browsella_corners');const d=h&&h.shadowRoot&&h.shadowRoot.children[{n}];if(!d||!d.style.background)return;\
const b=atob('{data}'),u=new Uint8Array(b.length);for(let i=0;i<b.length;i++)u[i]=b.charCodeAt(i);\
createImageBitmap(new Blob([u],{{type:'image/png'}})).then(img=>{{const r={PAGE_CORNER_RADIUS},s=devicePixelRatio,c=document.createElement('canvas');c.width=Math.round(r*s);c.height=Math.round(r*s);\
c.style.cssText='position:absolute;inset:0;width:100%;height:100%';const x=c.getContext('2d');x.drawImage(img,0,0,c.width,c.height);\
x.globalCompositeOperation='destination-out';x.beginPath();x.arc({cx}*c.width,{cy}*c.height,c.width,0,Math.PI*2);x.fill();d.style.background='none';d.replaceChildren(c)}}).catch(()=>{{}})}})()");
            frame.execute_java_script(Some(&script.as_str().into()), None, 0);
        }
        Some(())
    }

    pub(super) fn shape_main_window(&self, force: bool) {
        let size = self.window.size();
        let maximized = self.window.is_maximized() != 0;
        // XShape per layout pass is a needless round-trip during drags;
        // shape only depends on (w, h, maximized).
        let key = ((size.width.max(1) as i64) << 40) | ((size.height.max(1) as i64) << 16) | maximized as i64;
        if !force && self.shape_key.get() == key { return; }
        self.shape_key.set(key);
        window_shape::shape_rounded(self.window.window_handle(), size.width.max(1), size.height.max(1),
            0.0, true, true); // square corners (user request); page corners are rounded instead
    }

    // The overlay is hidden during sampling. Read only the four notches of
    // the final composite, including any boundary between header and tab.
    pub(super) fn sample_corners(&self) {
        let Some(frame) = self.popover_frame() else { return };
        let key = self.popover_rect.get();
        if key < 0 { return; }
        let (x,y,w,h) = unpack_rect(key);
        // Crops and the flat under-colour go in separate variables: the
        // crops are masked to the pixels outside the card's rounded corners
        // (style.css, html[data-surface=popover]::before) so the translucent
        // card always sits on one uniform colour. Painting the crops under
        // the whole card showed four 24 DIP page squares through the glass.
        let (crops, flat) = self.corner_layers(x,y,w,h);
        let script = format!("document.documentElement.style.setProperty('--under-crops', '{}');document.documentElement.style.setProperty('--under', '{flat}');",
            if crops.is_empty() { "none".to_owned() } else { crops });
        frame.execute_java_script(Some(&script.as_str().into()), None, 0);
        self.sample_under_photo(&frame, x, y, w);
    }

    /// (corner crop layers, flat fallback colour) for an overlay rect.
    pub(super) fn corner_layers(&self, x: i32, y: i32, w: i32, h: i32) -> (String, String) {
        let handle = self.window.window_handle();
        let scale = window_shape::scale_for(handle, self.window.size().width);
        // Must cover the card radius in DIP: 22px More/suggestions radius ×
        // the largest Interface scale, 1.5 (ui/src/appearance.ts) = 33 DIP.
        let r = 34.min(w).min(h);
        let size = (r as f64 * scale).round().max(1.0) as i32;
        let mut layers = Vec::new();
        for (dx, dy, pos) in [(0,0,"left top"), (w-r,0,"right top"), (0,h-r,"left bottom"), (w-r,h-r,"right bottom")] {
            let px = ((x+dx) as f64 * scale).round() as i32;
            let py = ((y+dy) as f64 * scale).round() as i32;
            if let Some(data) = window_shape::region_rgba(handle, px, py, size).and_then(|p| bitmap_png(&p, size, size)) {
                // The popover document is CSS-zoomed by --ui-scale: size in DIP.
                layers.push(format!("url(data:image/png;base64,{data}) {pos} / calc({r}px / var(--ui-scale, 1)) calc({r}px / var(--ui-scale, 1)) no-repeat fixed"));
            }
        }
        (layers.join(","), format!("#{:06x}", window_bg_color() & 0xffffff))
    }

    /// Sample X11 pixels at four DIP points (tl,tr,bl,br), falling back to
    /// the theme page colour per corner on failure (a failed region must not
    /// abort all four colours, or the CSS transparent fallback shows CEF's
    /// white base in the notches).
    pub(super) fn corner_colors_at(&self, points: [(i32, i32); 4]) -> [String; 4] { colors_at(&self.window, points) }
}

/// The colours on screen at four points of `window` (DIP), as #rrggbb; the window colour where unreadable.
pub(super) fn colors_at(win: &Window, points: [(i32, i32); 4]) -> [String; 4] {
    {
        let window = win.size();
        let handle = win.window_handle();
        let scale = window_shape::scale_for(handle, window.width);
        let fallback = format!("#{:06x}", window_bg_color() & 0x00ff_ffff);
        let mut colors = Vec::new();
        for (cx, cy) in points {
            let max_px = ((window.width as f64 * scale).round() as i32 - 5).max(0);
            let max_py = ((window.height as f64 * scale).round() as i32 - 5).max(0);
            let px = ((cx as f64 * scale).round() as i32 - 2).clamp(0, max_px);
            let py = ((cy as f64 * scale).round() as i32 - 2).clamp(0, max_py);
            match window_shape::average_region(handle, px, py, 5) {
                Some((r, g, b)) => colors.push(format!("#{r:02x}{g:02x}{b:02x}")),
                None => colors.push(fallback.to_string()),
            }
        }
        <[String; 4]>::try_from(colors).unwrap_or_else(|_| [fallback.clone(), fallback.clone(), fallback.clone(), fallback])
    }
}

impl Shell {
    /// Showing a shown overlay only puts it on top.
    pub(super) fn raise_tabs(&self) {
        for (overlay, visible) in self.tab_overlays.iter().zip(&self.tab_visible) {
            if let (Some(overlay), true) = (overlay, visible.get() != 0) { overlay.set_visible(1); }
        }
    }

    /// First real presentation: open the startup gate, then the normal
    /// post-show path applies tab bounds/visibility for real (all guard
    /// cells are still -1, so every transition genuinely happens).
    pub(super) fn present(&self) {
        if self.presented.replace(true) { return; }
        if window_shape::wayland_failed() { let _ = post_delayed_task(ThreadId::UI, Some(&mut WaylandNotice::new()), 800); }
        let _ = post_delayed_task(ThreadId::UI, Some(&mut FreezeTick::new()), FREEZE_TICK_MS);
        let _ = post_delayed_task(ThreadId::UI, Some(&mut ZoomWatch::new()), 120);
        let _ = post_delayed_task(ThreadId::UI, Some(&mut pip::PipWatch::new()), 1000);
        let _ = post_delayed_task(ThreadId::UI, Some(&mut Watch::new(true)), 250);
        // Opt-in (Settings > Updates); main windows only, not private or app windows.
        if self.auto_update && !self.private && APP_IDENTITY.get().is_none() { updater::spawn(); }
        self.show_active();
        if self.startup_link.is_some() {
            // The local document and the first chrome Resize can arrive in
            // either order. Don't wait indefinitely if the local load fails.
            post_task(ThreadId::UI, Some(&mut OpenStartupLink::new(false)));
            post_delayed_task(ThreadId::UI, Some(&mut OpenStartupLink::new(true)), 1500);
        }
        // A popover opened programmatically before presentation had its
        // sample aborted by the gate; kick it now (ext popups resample via
        // the corner-rect mismatch in this layout pass).
        if self.popover_kind.is_some() && !self.popover_shown.get() && !self.popover_sample_pending.get() {
            self.popover_sample_pending.set(true);
            post_delayed_task(ThreadId::UI, Some(&mut SamplePopoverCorners::new(self.popover_gen.get(), 0)), 30);
        }
    }

    /// Push the chrome appearance variables (glass knobs) into the popover
    /// surface and ext-popup frames so they match the chrome's material.
    /// Interface scale (Settings), 0.8 to 1.5.
    pub(super) fn ui_scale(&self) -> f64 {
        self.appearance_vars.get("--ui-scale").and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.1).clamp(0.8, 1.5)
    }
}
