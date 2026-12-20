// SPDX-License-Identifier: GPL-3.0-or-later
//! Picture-in-picture: an address-bar button while the tab on screen plays a video, and a page
//! menu item on a video; leaving a tab whose video plays opens it too. The floating player is a card inside the
//! browser window, above every tab: a blank page of the shell's own in an overlay. The video plays on in its page,
//! blacked out, and reaches the card live over a local WebRTC connection (`captureStream`); the card's controls go
//! back on its data channel. The shell only passes the offer and the answer. (A pop-up of the page could share the
//! stream directly, but CEF can't put a Chrome-style tab's pop-up in an overlay: one Chrome-style view a window.)
//! Video that can't be copied (DRM, cross-origin) gets Chromium's own window, only when asked for.
use cef::{rc::*, *};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, sync::atomic::Ordering};

const PROBE_MS: i64 = 2000;
/// Sixteen seconds, about Chromium's own patience.
const STUCK_AFTER: u32 = 8;
// [a video plays, the sign-in field: 0 none, 1 visible and empty, 2 typed in]
const PLAYING: &str = "[[...document.querySelectorAll('video')].some(v => !v.paused && !v.ended && v.readyState > 2 \
    && !v.disablePictureInPicture) || !!document.pictureInPictureElement || !!window.__browsellaPip, \
    (f => f.length ? (f.some(e => e.value) ? 2 : 1) : 0)([...document.querySelectorAll('input[type=password]')] \
    .filter(e => e.getClientRects().length && !e.disabled && !e.readOnly))]";
/// Ends picture-in-picture in the page.
const END: &str = "window.__browsellaPip?.()";
/// The card's console messages: `answer <sdp>`, `close`, and `move <dx> <dy>` (CSS px) from its top bar.
const PREFIX: &str = "__BROWSELLA_PIP__";
/// The card's width (DIP); its height follows the video.
const WIDTH: i32 = 400;
/// Room kept between the card and the window's edges (DIP).
const MARGIN: i32 = 16;

/// The card: its page, in an overlay of the browser window, and the tab whose video it shows.
struct Card { view: BrowserView, overlay: OverlayController, opener: i32, size: (i32, i32),
    /// Opened by leaving the tab: coming back closes it.
    auto: bool,
    /// The page's offer, until the card's page has loaded.
    offer: String,
    /// Top-left in the browser window (DIP) once placed, and what was last applied: (x, y, w, h), shown.
    at: Option<(i32, i32)>, applied: Option<((i32, i32, i32, i32), bool)> }

thread_local! {
    /// The tab whose video is playing (or in picture-in-picture), if it is the one on screen.
    static PLAYING_TAB: Cell<Option<i32>> = const { Cell::new(None) };
    /// For each page on screen: the probe it still has to answer (0: none), and how many in a row it left unanswered.
    static PROBES: RefCell<BTreeMap<i32, (i32, u32)>> = const { RefCell::new(BTreeMap::new()) };
    static OBSERVERS: RefCell<BTreeMap<i32, Registration>> = const { RefCell::new(BTreeMap::new()) };
    /// Pages asked for an offer: (tab, DevTools message, the user left the tab).
    static OFFERS: RefCell<Vec<(i32, i32, bool)>> = const { RefCell::new(Vec::new()) };
    /// Cards on their way out (`DropCards`).
    static CLOSING: RefCell<Vec<Card>> = const { RefCell::new(Vec::new()) };
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

/// True when the button belongs in the address bar for `tab`.
pub fn playing(tab: i32) -> bool { PLAYING_TAB.get() == Some(tab) }

pub fn forget(tab: i32) {
    OBSERVERS.with_borrow_mut(|all| { all.remove(&tab); });
    PROBES.with_borrow_mut(|all| { all.remove(&tab); });
    OFFERS.with_borrow_mut(|all| all.retain(|(id, ..)| *id != tab));
    if PLAYING_TAB.get() == Some(tab) { PLAYING_TAB.set(None); }
}

/// `offer`: with a user gesture, and the answer is the promise's.
fn evaluate(browser: &Browser, expression: &str, offer: bool) -> Option<i32> {
    let host = browser.host()?;
    let mut params = dictionary_value_create()?;
    params.set_string(Some(&"expression".into()), Some(&expression.into()));
    params.set_bool(Some(&"returnByValue".into()), 1);
    if offer { for key in ["userGesture", "awaitPromise"] { params.set_bool(Some(&key.into()), 1); } }
    let id = host.execute_dev_tools_method(0, Some(&"Runtime.evaluate".into()), Some(&mut params));
    (id != 0).then_some(id)
}

/// Ends a page that no longer answers; handled outside the page's own thread, so a busy script can't stop it.
pub fn stop(browser: &Browser) {
    if let Some(host) = browser.host() { host.execute_dev_tools_method(0, Some(&"Page.crash".into()), None); }
}

/// Counts the probes in a row a page on screen left unanswered (one every `PROBE_MS`), and asks about it after `STUCK_AFTER`.
fn watch(browser: &Browser, can_answer: bool) {
    let stuck = PROBES.with_borrow_mut(|all| {
        let Some((message, missed)) = all.get_mut(&browser.identifier()) else { return false };
        *missed = if can_answer && *message != 0 { *missed + 1 } else { 0 };
        let stuck = *missed == STUCK_AFTER;
        if stuck { *missed = 0; }
        stuck
    });
    if stuck { super::asks::stuck(browser); }
}

/// Starts picture-in-picture in `browser`, or ends it.
pub fn toggle(browser: &Browser) {
    if owns(browser.identifier()) { close_card(); } else { request(browser, false); }
}

/// The card shows `tab`'s video.
pub fn owns(tab: i32) -> bool { CARD.with_borrow(|card| card.as_ref().is_some_and(|c| c.opener == tab)) }

/// Other tabs are on screen now; `left` were until now. A card that opened by itself closes when its tab is back,
/// and leaving a playing video opens one.
pub fn switched(left: [i32; 2]) {
    if CARD.with_borrow(|card| card.as_ref().is_some_and(|c| c.auto && super::asks::on_screen(c.opener))) { close_card(); }
    if CARD.with_borrow(|card| card.is_some()) { return; }
    for id in left {
        if super::asks::on_screen(id) { continue; }
        if let Some(browser) = browser_host_get_browser_by_identifier(id) { request(&browser, true); }
    }
}

/// Asks the page for its video; the offer arrives in `PipObserver`.
fn request(browser: &Browser, auto: bool) {
    let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    if !url.starts_with("http://") && !url.starts_with("https://") { return; }
    observe(browser);
    let script = include_str!("pip_page.js").replace("AUTO;", if auto { "true;" } else { "false;" });
    if let Some(message) = evaluate(browser, &script, true) { OFFERS.with_borrow_mut(|all| all.push((browser.identifier(), message, auto))); }
}

/// The page's offer: `{ sdp, w, h }`, or null without a video to show.
fn offered(browser: &Browser, offer: Option<&serde_json::Value>, auto: bool) {
    let id = browser.identifier();
    let Some((sdp, w, h)) = offer.and_then(|o| Some((o.get("sdp")?.as_str()?, o.get("w")?.as_f64()?, o.get("h")?.as_f64()?))) else { return };
    // Back on the tab already, or another tab's card came first.
    let late = auto && (super::asks::on_screen(id) || CARD.with_borrow(|card| card.is_some()));
    let window = super::peek(|slot| slot.as_ref().map(|shell| (shell.window.clone(), shell.page_fullscreen.get().is_some())));
    let height = (f64::from(WIDTH) * h / w.max(1.0)).clamp(120.0, 720.0).round() as i32;
    let shown = !late && window.is_some_and(|(window, full)| open(&window, full, id, sdp.to_owned(), (WIDTH, height), auto));
    if !shown { evaluate(browser, END, false); }
}

/// Shows the card over `window`; one at a time.
fn open(window: &Window, fullscreen: bool, opener: i32, offer: String, size: (i32, i32), auto: bool) -> bool {
    close_card();
    // A context of its own, in memory: pages hide this computer's addresses from WebRTC (privacy.rs), and one end
    // of the connection has to give its own.
    let Some(mut context) = request_context_create_context(Some(&RequestContextSettings::default()), Some(&mut CardContext::new())) else { return false };
    let settings = BrowserSettings { background_color: 0xff00_0000, ..Default::default() };
    let Some(view) = browser_view_create(Some(&mut CardClient::new()), Some(&"about:blank".into()), Some(&settings), None, Some(&mut context),
        Some(&mut super::ViewStyle::new(RuntimeStyle::ALLOY, ChromeToolbarType::NONE))) else { return false };
    // Not activatable: the page keeps the keyboard, and re-showing it (to stay above tabs) takes no focus.
    let Some(overlay) = window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 0) else { return false };
    CARD.set(Some(Card { view, overlay, opener, size, auto, offer, at: None, applied: None }));
    place(window, fullscreen);
    true
}

fn close_card() {
    let Some(card) = CARD.take() else { return };
    if let Some(page) = browser_host_get_browser_by_identifier(card.opener) { evaluate(&page, END, false); }
    card.overlay.set_visible(0);
    // From a task: the card's own × gets here from inside its browser.
    CLOSING.with_borrow_mut(|all| all.push(card));
    post_task(ThreadId::UI, Some(&mut DropCards::new()));
}

wrap_task! {
    // Without its overlay and the last reference to its view, a card's browser closes.
    struct DropCards;
    impl Task {
        fn execute(&self) { for card in CLOSING.take() { card.overlay.destroy(); } }
    }
}

/// `id` closed or loads another page: its card goes too.
pub fn page_gone(id: i32) { if owns(id) { close_card(); } }

fn is_card(id: i32) -> bool { CARD.with_borrow(|card| card.as_ref().is_some_and(|c| c.view.browser().is_some_and(|b| b.identifier() == id))) }

/// A PREFIX message from the card's console.
fn heard(text: &str) {
    if text == "close" { return close_card(); }
    if let Some(sdp) = text.strip_prefix("answer ") {
        let page = CARD.with_borrow(|card| card.as_ref().map(|c| c.opener)).and_then(browser_host_get_browser_by_identifier);
        if let Some(page) = page { evaluate(&page, &format!("window.__browsellaPip?.answer({})", serde_json::json!(sdp)), false); }
    }
    if let Some(rest) = text.strip_prefix("move ") { drag(rest); }
}

wrap_request_context_handler! {
    struct CardContext;
    impl RequestContextHandler {
        fn on_request_context_initialized(&self, context: Option<&mut RequestContext>) {
            if let Some(context) = context {
                super::privacy::set(&PreferenceManager::from(&*context), "webrtc.ip_handling_policy", |value| value.set_string(Some(&"default".into())));
            }
        }
    }
}

wrap_client! {
    struct CardClient;
    impl Client {
        fn load_handler(&self) -> Option<LoadHandler> { Some(CardLoad::new()) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(CardNavigation::new()) }
        fn display_handler(&self) -> Option<DisplayHandler> { Some(CardDisplay::new()) }
    }
}

wrap_load_handler! {
    struct CardLoad;
    impl LoadHandler {
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            let (Some(browser), Some(frame)) = (browser, frame) else { return };
            if !is_card(browser.identifier()) { return; }
            let offer = CARD.with_borrow_mut(|card| card.as_mut().map(|c| std::mem::take(&mut c.offer))).unwrap_or_default();
            if offer.is_empty() { return; }
            let script = include_str!("pip_card.js").replace("'PREFIX'", &format!("'{PREFIX}'")).replace("sdp: OFFER", &format!("sdp: {}", serde_json::json!(offer)));
            frame.execute_java_script(Some(&script.as_str().into()), None, 0);
        }
    }
}

wrap_request_handler! {
    struct CardNavigation;
    impl RequestHandler {
        // A card shows no address, so it may only ever be blank.
        fn on_before_browse(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>, r: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            r.is_none_or(|r| CefString::from(&r.url()).to_string() != "about:blank") as i32
        }
    }
}

wrap_display_handler! {
    struct CardDisplay;
    impl DisplayHandler {
        fn on_console_message(&self, browser: Option<&mut Browser>, _level: LogSeverity,
                              message: Option<&CefString>, _source: Option<&CefString>, _line: i32) -> i32 {
            let message = message.map(|m| m.to_string()).unwrap_or_default();
            let Some(text) = message.strip_prefix(PREFIX) else { return 0 };
            if browser.is_some_and(|b| is_card(b.identifier())) { heard(text); }
            1
        }
    }
}

/// The card's top bar was dragged: `dx dy`.
fn drag(rest: &str) {
    let mut parts = rest.split(' ').map(|v| v.parse::<i32>().ok());
    let (Some(Some(dx)), Some(Some(dy))) = (parts.next(), parts.next()) else { return };
    CARD.with_borrow_mut(|card| if let Some(card) = card { card.at = card.at.map(|(x, y)| (x + dx.clamp(-400, 400), y + dy.clamp(-400, 400))); });
    if let Some((window, full)) = super::peek(|slot| slot.as_ref().map(|shell| (shell.window.clone(), shell.page_fullscreen.get().is_some()))) {
        place(&window, full);
    }
}

/// Keeps the card inside the page area of `window`, bottom right until moved, above the tabs; hidden while
/// a page fills the screen. Called after every layout, which may have raised a tab over it.
pub fn place(window: &Window, fullscreen: bool) {
    CARD.with_borrow_mut(|card| {
        let Some(card) = card else { return };
        let size = window.size();
        let top = super::HEADER_HEIGHT.load(Ordering::Relaxed).clamp(0, size.height);
        let w = card.size.0.min(size.width - 2 * MARGIN).max(1);
        let h = card.size.1.min(size.height - top - 2 * MARGIN).max(1);
        let (x, y) = card.at.unwrap_or((size.width - w - MARGIN, size.height - h - MARGIN));
        let (x, y) = (x.clamp(0, (size.width - w).max(0)), y.clamp(top, (size.height - h).max(top)));
        card.at = Some((x, y));
        let shown = !fullscreen;
        let moved = card.applied.is_none_or(|(rect, _)| rect != (x, y, w, h));
        card.applied = Some(((x, y, w, h), shown));
        if moved { card.overlay.set_bounds(Some(&Rect { x, y, width: w, height: h })); }
        // Every time: showing a tab stacks it above the card.
        card.overlay.set_visible(shown as i32);
    });
}

fn observe(browser: &Browser) {
    let id = browser.identifier();
    if OBSERVERS.with_borrow(|all| all.contains_key(&id)) { return; }
    let registration = browser.host().and_then(|host| host.add_dev_tools_message_observer(Some(&mut PipObserver::new())));
    if let Some(registration) = registration { OBSERVERS.with_borrow_mut(|all| { all.insert(id, registration); }); }
}

/// Asks a page on screen whether it plays a video; the answer arrives in `PipObserver`.
fn probe(browser: &Browser) {
    let id = browser.identifier();
    let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        PROBES.with_borrow_mut(|all| { all.remove(&id); });
        if PLAYING_TAB.get() == Some(id) { PLAYING_TAB.set(None); super::changed(); }
        return;
    }
    observe(browser);
    if let Some(message) = evaluate(browser, PLAYING, false) { PROBES.with_borrow_mut(|all| all.entry(id).or_default().0 = message); }
}

wrap_dev_tools_message_observer! {
    struct PipObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            let id = browser.identifier();
            let offer = OFFERS.with_borrow_mut(|all| all.iter().position(|(tab, message, _)| (*tab, *message) == (id, message_id)).map(|at| all.remove(at)));
            if let Some((.., auto)) = offer {
                let value = result.filter(|_| success != 0).and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok());
                return offered(browser, value.as_ref().and_then(|v| v.pointer("/result/value")), auto);
            }
            let ours = PROBES.with_borrow_mut(|all| all.get_mut(&id).filter(|probe| probe.0 == message_id).map(|probe| *probe = (0, 0)));
            if ours.is_none() { return; }
            super::asks::recovered(Some(browser));
            // The address-bar button is the active tab's.
            if super::asks::ACTIVE_TAB.load(std::sync::atomic::Ordering::Relaxed) != id { return; }
            let value = (success != 0).then(|| result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())).flatten();
            let playing = value.as_ref().and_then(|v| v.pointer("/result/value/0")?.as_bool()) == Some(true);
            let field = value.as_ref().and_then(|v| v.pointer("/result/value/1")?.as_u64()).unwrap_or(0) as u8;
            if field != 0 || super::asks::filling() == Some(id) { super::defer(super::Pending::LoginField(id, field)); }
            let now = playing.then_some(id);
            if PLAYING_TAB.replace(now) != now { super::changed(); }
        }
    }
}

wrap_task! {
    // Probes the tab on screen every couple of seconds.
    pub struct PipWatch;
    impl Task {
        fn execute(&self) {
            // The active tab first, then the other half of a split view.
            let (pages, front) = super::peek(|slot| slot.as_ref().map(|shell| {
                let split = shell.split_shown();
                let other = shell.tabs.iter().filter_map(|t| t.browser()).find(|b| split == Some(b.identifier()));
                let active = shell.tabs.get(shell.active).and_then(|t| t.browser());
                (active.into_iter().chain(other).collect::<Vec<_>>(), shell.window.is_active() != 0)
            })).unwrap_or_default();
            PROBES.with_borrow_mut(|all| all.retain(|id, _| pages.iter().any(|page| page.identifier() == *id)));
            for page in &pages {
                // A page also waits while a dialog of ours, the system's (print) or a DevTools breakpoint holds it.
                watch(page, front && !super::asks::open() && !super::content_requests::crashed(page.identifier())
                    && page.host().is_some_and(|host| host.has_dev_tools() == 0));
                probe(page);
            }
            match pages.first() {
                Some(active) => {
                    if PLAYING_TAB.get().is_some_and(|tab| tab != active.identifier()) { PLAYING_TAB.set(None); super::changed(); }
                    super::tab_preview::tick(active);
                }
                None => if PLAYING_TAB.replace(None).is_some() { super::changed(); },
            }
            let _ = post_delayed_task(ThreadId::UI, Some(&mut PipWatch::new()), PROBE_MS);
        }
    }
}
