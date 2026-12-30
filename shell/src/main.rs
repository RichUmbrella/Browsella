// SPDX-License-Identifier: GPL-3.0-or-later
#![recursion_limit = "256"] // the state message is one long json!
mod import;
mod desktop;
mod start_page;
mod layout;
mod popover;
mod tabs;
mod groups;
mod vault;
mod clipboard;
mod pip;
mod tab_preview;
mod perf;

/// Unit tests make no direct call into libcef, so --as-needed would drop it and the cef crate's
/// calls would not link. This reference keeps it.
#[cfg(test)]
#[used]
static KEEP_LIBCEF: unsafe extern "C" fn() -> std::os::raw::c_int = cef::sys::cef_get_exit_code;
mod passwords;
mod state;
mod privacy;
mod updater;
mod list_updates;
mod reader_view;
mod devtools_dock;
mod page_save;
mod window_shape;
mod network_blocker;
mod tab_freezer;
mod page_traits;
mod asks;
mod leave;
mod content_requests;
mod extensions;
mod file_picker;
mod session;
mod web_app;
use session::{Session, StartAppearance, Visit};
use cef::{rc::*, wrapper::{byte_read_handler::{ByteReadHandler, ByteStream}, message_router::*, stream_resource_handler::StreamResourceHandler}, *};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{cell::RefCell, collections::BTreeMap, path::PathBuf, sync::{Arc, Mutex, atomic::{AtomicI32, Ordering}}};
use url::Url;

use import::*;
use desktop::*;
use start_page::*;
use layout::*;
use popover::*;
use tabs::*;
use state::*;

const CHROME: &str = "browsella://chrome/";
const START: &str = "browsella://start";
/// A second, size-to-content chrome view. Windowed CEF paints an opaque base
/// under every web contents, so a popover drawn inside the tall header view
/// leaves a white band across the page. Giving the popover its own view that is
/// only as large as the card keeps the page visible around it.
const POPOVER: &str = "browsella://popover/";
/// The header of a pop-up window (ui/src/popup.tsx).
const POPUP_BAR: &str = "browsella://popup/";
const EXT_POPUP_WIDTH: i32 = 472;
const EXT_POPUP_HEIGHT: i32 = 550;
const EXT_POPUP_HEIGHT_PREFIX: &str = "__BROWSELLA_EXT_POPUP_HEIGHT__";
const WEBSTORE_PREFIX: &str = "__BROWSELLA_WEBSTORE_INSTALL__";
/// Popovers that never take the keyboard: suggestions (the address bar keeps typing) and tab hover cards.
fn passive_popover(kind: &str) -> bool { kind == "suggestions" || kind.starts_with("tabpreview:") }

const POPOVER_KINDS: [&str; 8] = ["more", "extensions", "bookmarks", "history", "downloads", "suggestions", "siteinfo", "find"];
static CHROME_HEIGHT: AtomicI32 = AtomicI32::new(112);
/// Window close passes; can_close closes the browsers first (see there).
static CLOSE_ATTEMPTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static COOKIES_FLUSHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SESSION_FINAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A private window's throwaway profile, removed on exit.
static PRIVATE_PROFILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
/// Web apps whose removal worker is still running (slugs); reinstall waits.
static REMOVING_APPS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

wrap_completion_callback! {
    struct CookiesFlushed;
    impl CompletionCallback {
        fn on_complete(&self) { COOKIES_FLUSHED.store(true, Ordering::Relaxed); }
    }
}
static HEADER_HEIGHT: AtomicI32 = AtomicI32::new(112);
/// Collapsed toolbar bottom (last non-full-height header measurement).
/// Popovers/ext-popup anchor below the toolbar even while a full-height
/// page (Settings/History/...) reports the whole window as its header.
static TOOLBAR_BOTTOM: AtomicI32 = AtomicI32::new(112);
static SIDEBAR_WIDTH: AtomicI32 = AtomicI32::new(0);
/// The sidebar sits on the right edge of the window instead of the left.
static SIDEBAR_RIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The sidebar is sliding: the page moves with its edge and is resized when it rests.
static SIDEBAR_SLIDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Host -> favicon, published for the start page (which runs off the UI thread).
static HOST_FAVICONS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
fn publish_favicons(favicons: &BTreeMap<String, String>) {
    if let Ok(mut slot) = HOST_FAVICONS.lock() { *slot = favicons.clone(); }
}
fn escape_html(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&#39;")
}

static UI_BROWSER: AtomicI32 = AtomicI32::new(-1);
static POPOVER_BROWSER: AtomicI32 = AtomicI32::new(-1);
thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
    static MATCHES: RefCell<BTreeMap<i32, (i32, i32)>> = const { RefCell::new(BTreeMap::new()) };
    pub(crate) static TITLES: RefCell<BTreeMap<i32,String>> = const { RefCell::new(BTreeMap::new()) };
    static LOAD_FAILED: RefCell<std::collections::BTreeSet<i32>> = const { RefCell::new(std::collections::BTreeSet::new()) };
    static FAVICONS: RefCell<BTreeMap<i32, String>> = const { RefCell::new(BTreeMap::new()) };
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
}

// Work queued by CEF callbacks that need `&mut Shell`.
//
// CEF can invoke load/find/title handlers re-entrantly from inside a CEF API
// call made while `dispatch()` already holds `SHELL` (for example a new tab
// starting to load during layout). Mutating the shell
// directly there would panic with "RefCell already borrowed". Queue the
// mutation and apply it once no borrow is active.
thread_local! {
    /// Browser ids of tabs the user closed. Their DoClose must not fall
    /// through to the window close handler (that would close the app).
    pub(crate) static CLOSING_TABS: RefCell<std::collections::BTreeSet<i32>> = RefCell::new(std::collections::BTreeSet::new());
}

pub(crate) enum Pending {
    DesktopLaunch(Vec<String>),
    /// The toolbar's drag areas: dropping a change while busy (often at startup) left stale areas over its buttons.
    DragRegions(Vec<DraggableRegion>),
    /// A page entered or left fullscreen while the shell was busy.
    PageFullscreen(i32, bool),
    ShowDownloads,
    PopoverLoaded,
    /// The other half of a split view got the keyboard (a click in it).
    HalfFocused(i32),
    /// Show the card `asks` just queued.
    Ask(String),
    /// The page on screen's password field: 0 none, 1 visible and empty, 2 typed in.
    LoginField(i32, u8),
    /// A tab dropped its dialogs (it navigated).
    AskGone(i32),
    SignInGone(i32),
    /// A tab's main frame started loading: match its cleared colour to it.
    PageBase(i32, bool),
    TabClosed(i32),
    /// The Chrome-style first tab's page closed itself: its browser is already gone.
    TabEnded(i32),
    /// The page agreed (or the user did): close this tab.
    CloseTab(i32),
    /// Show "Leave this page?" for a tab.
    AskLeave(i32, leave::Closing),
    /// A clicked link another program handles.
    External(i32, String),
    /// Every page agreed to the window closing, or one was just let go.
    CloseWindow(leave::Closing),
    /// A tab shows another address: the saved tabs are out of date.
    TabsChanged,
    Visit { tab: i32, url: String, title: Option<String> },
    /// The store page's install button.
    InstallExtension(String),
    CloseExtPopup(i32),
    ResizeExtPopup(i32, i32, i32),
    ExtPopupStarted(i32),
    ExtPopupLoaded(i32),
    /// Nobody clicked the button that was hovered.
    CoolExtPopup(u64),
    /// The sizes reported while the pop-up's page started have settled.
    SizeExtPopup(i32),
    /// A `window.open` popup whose native window was cancelled; open as a tab.
    /// A pop-up window an extension asked for: a card in this window instead.
    OpenPopupCard(String),
    /// An extension's worker wants this address saved.
    Download { url: String, name: String, ask: bool },
    /// `made`: the page itself, when CEF made it so that its opener keeps the window (`window.open`).
    OpenPopupTab { url: String, made: Option<BrowserView>, foreground: bool, current: bool, opener: i32 },
    /// A permission prompt decision to persist (resolve runs inside dispatch,
    /// where SHELL is already mutably borrowed — defer the mutation).
    PersistPermission { origin: String, kind: String, allow: bool },
    /// Install worker finished (JSON payload, see finish_web_app_install).
    WebAppInstalled(String),
    /// A second launch of this installed app (pin, launcher, shortcut
    /// action): focus the window, and open the shortcut URL if it differs
    /// from the app's start URL.
    AppRelaunch(Option<String>),
}

thread_local! {
    static LAST_POPUP: std::cell::RefCell<Option<(std::time::Instant, String)>> = const { std::cell::RefCell::new(None) };
}

/// Cancel a CEF popup window and open its target as a tab instead. Native
/// popup windows (for example an extension onboarding page) otherwise keep
/// the process alive after the main window closes. Always returns 1
/// (cancel); only http/https and registered-extension URLs become tabs.
/// A real popup (window.open with size features) opens at the size the page asked for.
fn size_popup(features: Option<&PopupFeatures>, window_info: Option<&mut WindowInfo>) {
    let _ = window_info;
    let Some(f) = features else { return };
    // CEF hosts popups in Views and ignores WindowInfo bounds: remember the
    // size for on_popup_browser_view_created, which makes the window.
    let size = (f.width_set != 0 || f.height_set != 0)
        .then(|| (if f.width_set != 0 { f.width.clamp(200, 4000) } else { 800 }, if f.height_set != 0 { f.height.clamp(150, 4000) } else { 600 }));
    POPUP_SIZE.with(|cell| cell.set(size));
}

thread_local! { static POPUP_SIZE: std::cell::Cell<Option<(i32, i32)>> = const { std::cell::Cell::new(None) }; }
thread_local! {
    /// The pop-up CEF is making is a tab of this page's.
    static POPUP_TAB_OF: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// A pop-up (window.open with a size: sign-in, payment) shown as a card inside the browser window:
/// a header Browsella draws, naming the site, over the page. `overlay` is the header, `page` the page.
/// Shown only while `opener`'s tab is on screen. `page` is None for a pop-up in a window of its own (`PopupWindow`).
struct PopupAddress { popup: BrowserView, bar: BrowserView, overlay: OverlayController, page: Option<OverlayController>,
    opener: i32, width: i32, height: i32, scale: f64, url: String, shown: std::cell::Cell<i32>,
    /// Its tab has closed: it goes too, without asking.
    ending: std::cell::Cell<bool>,
    /// What shows just outside the card's corners (tl, tr, bl, br): its header page fills its rounded corners with it.
    under: std::cell::RefCell<Vec<String>>,
    /// The card itself (x, y, w, h), without its shadow.
    rect: std::cell::Cell<(i32, i32, i32, i32)>,
    /// The screen round the card (PNG) and how far it reaches on each side (l, t, r, b): the shadow falls on it.
    photo: std::cell::RefCell<Option<(String, [i32; 4])>> }
/// How far a pop-up card's shadow reaches (DIP).
const POPUP_SHADOW: i32 = 18;
/// Browser ids of those headers: pages are served on the IO thread.
static POPUP_BARS: Mutex<std::collections::BTreeSet<i32>> = Mutex::new(std::collections::BTreeSet::new());
/// extension_windows.js opens an extension's `windows.create({type: 'popup'})` here, with the real
/// address in `u`: on Wayland no X11 window role tells a pop-up window from a tab. Never loaded.
const POPUP_MARK: &str = "https://browsella.invalid/popup-window?";
/// extension_windows.js asks here for a download of a worker: address `u`, `name`, `ask` where to save.
const DOWNLOAD_MARK: &str = "https://browsella.invalid/download?";
/// extension_windows.js sends a tab here to close it.
pub(crate) const CLOSE_MARK: &str = "https://browsella.invalid/close-tab";
thread_local! { static POPUP_ADDRESSES: std::cell::RefCell<Vec<PopupAddress>> = const { std::cell::RefCell::new(Vec::new()) }; }

/// What a pop-up's header says: the site only, so nothing the page
/// controls (title, path) can pose as it. A host that does not fit loses its
/// start, never its end: the end names who owns the site. `room` is in ems.
fn popup_address(url: &str, room: f64) -> String {
    let Ok(parsed) = Url::parse(url) else { return "about:blank".into() };
    let site = match (parsed.scheme(), parsed.host_str()) {
        ("http" | "https", Some(host)) => parsed.port().map_or(host.to_owned(), |port| format!("{host}:{port}")),
        ("about", _) => return "about:blank".into(),
        (scheme, _) => return format!("{scheme}: page"),
    };
    // The header's shield says it too when there is no room for the words.
    let (prefix, room) = if parsed.scheme() == "http" && room >= 16.0 { ("Not secure · ", room - 6.5) } else { ("", room) };
    // Widest case per letter, so the label never cuts the end itself.
    let em = |c: char| if matches!(c, 'm' | 'w') { 1.0 } else { 0.65 };
    if site.chars().map(em).sum::<f64>() <= room { return format!("{prefix}{site}"); }
    let mut left = room.max(6.0) - 1.0;
    let start = site.char_indices().rev().take_while(|(_, c)| { left -= em(*c); left >= 0.0 }).last().map_or(site.len(), |(at, _)| at);
    format!("{prefix}…{}", &site[start..])
}

/// The tab that opened pop-up card `id`.
pub(crate) fn popup_opener(id: i32) -> Option<i32> {
    POPUP_ADDRESSES.with(|cell| cell.try_borrow().ok()?.iter().find(|e| e.popup.browser().is_some_and(|b| b.identifier() == id)).filter(|e| e.page.is_some()).map(|e| e.opener))
}

/// True for a browser in a pop-up card.
fn is_popup(id: i32) -> bool {
    POPUP_ADDRESSES.with_borrow(|all| all.iter().any(|entry| entry.page.is_some() && entry.popup.browser().is_some_and(|b| b.identifier() == id)))
}

/// Redraws the header of every pop-up `pick` accepts; `pick` may update its URL.
fn refresh_popup_addresses(pick: impl Fn(&mut PopupAddress) -> bool) {
    let vars = SHELL.with(|cell| cell.try_borrow().ok().and_then(|slot| slot.as_ref().map(|shell| shell.appearance_vars.clone()))).unwrap_or_default();
    let background = START_APPEARANCE.lock().ok().and_then(|slot| slot.clone());
    POPUP_ADDRESSES.with(|cell| if let Ok(mut all) = cell.try_borrow_mut() { for entry in all.iter_mut() {
        if !pick(entry) { continue; }
        let Some(frame) = entry.bar.browser().and_then(|b| b.main_frame()) else { continue };
        // The card's own width: its view also holds the shadow.
        let width = if entry.rect.get().2 > 0 { entry.rect.get().2 } else { entry.overlay.bounds().width.max(1) };
        // What the logo, shield, padding and Close leave for the name.
        let wide = f64::from(width) / entry.scale;
        let room = wide - 142.0;
        let detail = json!({
            "site": popup_address(&entry.url, room / 13.0), "secure": entry.url.starts_with("https://"),
            "maximized": false, "controls": false, "narrow": true, "theme": start_theme_name(), "vars": vars, "under": *entry.under.borrow(), "window": entry.page.is_none(),
            "shadow": entry.photo.borrow().as_ref().map(|(png, inset)| json!({"image": png, "inset": inset})),
            "background": background.as_ref().map(|a| json!({"background": a.background, "image": a.image, "filter": a.filter, "overlay": a.overlay})),
        });
        let script = format!("dispatchEvent(new CustomEvent('browsella-bar', {{detail: {detail}}}));");
        frame.execute_java_script(Some(&script.as_str().into()), Some(&POPUP_BAR.into()), 0);
    } });
}

/// A page now shows `url`: name its site, if it is a pop-up's.
pub(crate) fn popup_went_to(id: i32, url: &str) {
    refresh_popup_addresses(|entry| {
        let ours = entry.popup.browser().is_some_and(|b| b.identifier() == id);
        if ours {
            entry.url = url.to_owned();
            // A Chrome-style pop-up takes its page base from the view colour.
            entry.popup.set_background_color(0xffff_ffff);
        }
        ours
    });
}

wrap_life_span_handler! {
    struct PopupBarLife;
    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let (Some(browser), Ok(mut bars)) = (browser, POPUP_BARS.lock()) { bars.insert(browser.identifier()); }
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let (Some(browser), Ok(mut bars)) = (browser, POPUP_BARS.lock()) { bars.remove(&browser.identifier()); }
        }
    }
}

wrap_load_handler! {
    struct PopupBarLoad { popup: BrowserView }
    impl LoadHandler {
        fn on_load_end(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _http_status_code: i32) {
            refresh_popup_addresses(|entry| entry.popup.is_same(Some(&mut View::from(&self.popup))) != 0);
        }
    }
}

wrap_request_handler! {
    struct PopupBarNavigation { popup: BrowserView }
    impl RequestHandler {
        fn on_before_browse(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>, r: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            let url = r.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            match url.strip_prefix(POPUP_BAR) {
                Some("") => return 0,
                // Asks the page first (beforeunload); `ContentLife::do_close` then removes the card.
                Some("close") => if let Some(host) = self.popup.browser().and_then(|b| b.host()) { host.close_browser(0); },
                _ => {}
            }
            1
        }
    }
}

wrap_client! {
    struct PopupBarClient { popup: BrowserView }
    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(PopupBarLife::new()) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(PopupBarLoad::new(self.popup.clone())) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(PopupBarNavigation::new(self.popup.clone())) }
    }
}

/// Opens a pop-up as a card in `window`, centred over the page area.
fn open_popup_card(window: &Window, popup: BrowserView, opener: i32, width: i32, height: i32) -> Option<()> {
    let scale = peek(|slot| slot.as_ref().map(|shell| shell.ui_scale())).unwrap_or(1.1);
    // A pop-up opened from a pop-up belongs to the same tab.
    let opener = POPUP_ADDRESSES.with_borrow(|all| all.iter().find(|e| e.popup.browser().is_some_and(|b| b.identifier() == opener)).map(|e| e.opener)).unwrap_or(opener);
    // One opened from an extension's pop-up belongs to the tab on screen.
    let is_tab = peek(|slot| slot.as_ref().map(|shell| shell.tab_index(opener).is_some())).unwrap_or(true);
    let opener = if is_tab { opener } else { asks::ACTIVE_TAB.load(Ordering::Relaxed) };
    // The header view is the card: its header on top, a frame around the page, which is added
    // after it and so drawn above it. Not activatable: the page keeps the keyboard.
    let bar = chrome_view(POPUP_BAR, PopupBarClient::new(popup.clone()));
    let overlay = window.add_overlay_view(Some(&mut View::from(&bar)), DockingMode::CUSTOM, 0)?;
    let Some(page) = window.add_overlay_view(Some(&mut View::from(&popup)), DockingMode::CUSTOM, 1) else { overlay.destroy(); return None };
    let url = popup.browser().and_then(|b| b.main_frame()).map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    POPUP_ADDRESSES.with_borrow_mut(|all| all.push(PopupAddress { popup: popup.clone(), bar, overlay, page: Some(page), opener, width, height, scale, url, shown: (-1).into(), ending: false.into(), under: Default::default(), rect: Default::default(), photo: Default::default() }));
    place_popup_cards(window, false, peek(|slot| slot.as_ref().is_some_and(|shell| shell.page_fullscreen.get().is_some())));
    popup.request_focus();
    Some(())
}

/// Centres each pop-up card in the page area; only those of tabs on screen are shown, and none
/// while a page fills the screen. `raise` re-shows them over tabs a relayout re-showed (which takes focus: only then).
fn place_popup_cards(window: &Window, raise: bool, fullscreen: bool) {
    let size = window.size();
    // The page area: beside the sidebar, on whichever side it is.
    let sidebar = SIDEBAR_WIDTH.load(Ordering::Relaxed).clamp(0, 400).min(size.width / 2);
    let left = if SIDEBAR_RIGHT.load(Ordering::Relaxed) { 0 } else { sidebar };
    let area = size.width - sidebar;
    let top = HEADER_HEIGHT.load(Ordering::Relaxed).clamp(0, size.height);
    let active = asks::ACTIVE_TAB.load(Ordering::Relaxed);
    let split = asks::SPLIT_TAB.load(Ordering::Relaxed);
    let placed = POPUP_ADDRESSES.with(|cell| cell.try_borrow().is_ok_and(|all| {
        let client = window.client_area_bounds_in_screen();
        for entry in all.iter() {
            let Some(page) = &entry.page else {
                // The first tab's pop-up, a window of its own: keep it over the page like a card, and hide it with its tab.
                let Some(own) = entry.popup.window() else { continue };
                let b = own.bounds();
                let (x, y) = (client.x + left + (area - b.width) / 2, client.y + top + (size.height - top - b.height).max(0) / 2);
                if (b.x, b.y) != (x, y) { own.set_position(Some(&Point { x, y })); }
                shape_popup_window(&own);
                let shown = (!fullscreen && (entry.opener == active || entry.opener == split)) as i32;
                if entry.shown.replace(shown) != shown { if shown != 0 { own.show(); } else { own.hide(); } }
                continue;
            };
            // A hairline round the page, as in the pop-up window.
            let (strip, frame) = ((44.0 * entry.scale).round() as i32, 1);
            let w = (entry.width.max((240.0 * entry.scale) as i32) + 2 * frame).min((area - 32).max(1));
            let h = (entry.height + strip + frame).min((size.height - top - 32).max(strip + frame + 1));
            let (x, y) = (left + (area - w) / 2, top + (size.height - top - h) / 2);
            if entry.rect.get() != (x, y, w, h) || entry.under.borrow().is_empty() {
                // Without its shadow first: the screen round it is photographed once that is drawn.
                entry.rect.set((x, y, w, h));
                *entry.photo.borrow_mut() = None;
                entry.overlay.set_bounds(Some(&Rect { x, y, width: w, height: h }));
                post_delayed_task(ThreadId::UI, Some(&mut ShadowPopupCard::new(entry.popup.clone())), 80);
                let (r, b) = (x + w + 2, y + h + 2);
                *entry.under.borrow_mut() = colors_at(window, [(x - 3, y - 3), (r, y - 3), (x - 3, b), (r, b)]).to_vec();
                round_popup_page(entry);
            }
            page.set_bounds(Some(&Rect { x: x + frame, y: y + strip, width: w - 2 * frame, height: h - strip - frame }));
            let shown = (!fullscreen && (entry.opener == active || entry.opener == split)) as i32;
            if raise || entry.shown.replace(shown) != shown {
                entry.overlay.set_visible(shown);
                page.set_visible(shown);
            }
        }
        !all.is_empty()
    }));
    if placed { refresh_popup_addresses(|_| true); }
    pip::place(window, fullscreen);
}

wrap_task! {
    struct OpenWebCard { window: Window, popup: BrowserView }
    impl Task {
        fn execute(&self) {
            // No card for it: its page would live on unseen.
            if open_popup_card(&self.window, self.popup.clone(), asks::ACTIVE_TAB.load(Ordering::Relaxed), 480, 640).is_none() {
                if let Some(host) = self.popup.browser().and_then(|b| b.host()) { host.close_browser(1); }
            }
        }
    }
}

thread_local! { static LEFT: RefCell<std::collections::BTreeSet<i32>> = const { RefCell::new(std::collections::BTreeSet::new()) }; }
/// How long a page gets to close its dialogs (ms).
const LEAVE_MS: i64 = 250;

/// A dialog of Chromium's own (printing) that outlives its page ends the browser; going to an empty page closes it.
/// Ask before destroying a page's view: true means not yet, ask again after `LEAVE_MS`.
fn leave_first(view: &BrowserView) -> bool {
    let Some(browser) = view.browser().filter(|browser| browser.is_valid() != 0) else { return false };
    let id = browser.identifier();
    if LEFT.with_borrow_mut(|left| left.remove(&id)) { return false; }
    let Some(frame) = browser.main_frame() else { return false };
    LEFT.with_borrow_mut(|left| left.insert(id));
    frame.load_url(Some(&"about:blank".into()));
    true
}

wrap_task! {
    struct EndClosedTab { id: i32 }
    impl Task {
        fn execute(&self) { defer(Pending::TabClosed(self.id)); }
    }
}

wrap_task! {
    // A pop-up's page has closed: remove its card.
    struct RemovePopupCard { id: i32 }
    impl Task {
        fn execute(&self) {
            let of = |e: &PopupAddress| e.popup.browser().is_none_or(|b| b.identifier() == self.id);
            let popup = POPUP_ADDRESSES.with_borrow(|all| all.iter().find(|e| of(e)).map(|e| e.popup.clone()));
            if popup.is_some_and(|popup| leave_first(&popup)) {
                POPUP_ADDRESSES.with_borrow_mut(|all| if let Some(entry) = all.iter_mut().find(|e| of(e)) {
                    entry.opener = -1; // no tab shows it any more
                    entry.overlay.set_visible(0);
                    if let Some(page) = &entry.page { page.set_visible(0); }
                });
                post_delayed_task(ThreadId::UI, Some(&mut RemovePopupCard::new(self.id)), LEAVE_MS);
                return;
            }
            let gone = POPUP_ADDRESSES.with_borrow_mut(|all| Some(all.remove(all.iter().position(of)?)));
            if let Some(entry) = gone {
                entry.overlay.destroy();
                if let Some(page) = entry.page { page.destroy(); }
                // The page that opened it gets the keyboard back.
                let _ = post_delayed_task(ThreadId::UI, Some(&mut Refocus::new()), 100);
            }
        }
    }
}

wrap_window_delegate! {
    // A pop-up that can't be a card: the same header over the page, in a window of its own.
    struct PopupWindow { popup: BrowserView, opener: i32, width: i32, height: i32 }
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size { Size { width: self.width, height: self.height } }
    }
    impl PanelDelegate {}
    impl WindowDelegate {
        fn linux_window_properties(&self, _w: Option<&mut Window>, properties: Option<&mut LinuxWindowProperties>) -> i32 {
            let Some(properties) = properties else { return 0 };
            set_window_identity(properties);
            1
        }
        fn can_resize(&self, _w: Option<&mut Window>) -> i32 { 1 }
        // A child of the browser window, without a frame: no taskbar entry, and it stays over Browsella like a card.
        fn parent_window(&self, _w: Option<&mut Window>, _menu: Option<&mut i32>, _activate: Option<&mut i32>) -> Option<Window> {
            // CEF ties the two through a call Chromium has only for X11; on Wayland it ends the browser.
            if window_shape::wayland() { return None; }
            peek(|slot| slot.as_ref().map(|shell| shell.window.clone()))
        }
        fn is_frameless(&self, _w: Option<&mut Window>) -> i32 { 1 }
        // Chromium resets view colours on theme changes (window activation): put the frame's back.
        fn on_theme_colors_changed(&self, window: Option<&mut Window>, _chrome_theme: i32) {
            let Some(window) = window else { return };
            window.set_background_color(popup_frame_color());
            if let Some(panel) = window.child_view_at(0) { panel.set_background_color(popup_frame_color()); }
        }
        // The page closes first, and may ask to stay: not when its tab or Browsella is closing.
        fn can_close(&self, _w: Option<&mut Window>) -> i32 {
            let ending = POPUP_ADDRESSES.with(|cell| cell.try_borrow().is_ok_and(|all| all.iter().any(|e| e.ending.get() && e.popup.is_same(Some(&mut View::from(&self.popup))) != 0)));
            if ending || CLOSE_ATTEMPTS.load(Ordering::Relaxed) > 0 { return 1; }
            self.popup.browser().and_then(|b| b.host()).is_none_or(|host| host.try_close_browser() != 0) as i32
        }
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            if let Some(mut icon) = window_icon_image() {
                window.set_window_icon(Some(&mut icon));
                window.set_window_app_icon(Some(&mut icon));
            }
            let (parent, scale) = peek(|slot| slot.as_ref().map(|shell| (shell.window.bounds(), shell.ui_scale()))).unzip();
            let scale = scale.unwrap_or(1.1);
            let (strip, frame) = ((44.0 * scale).round() as i32, 1);
            // A frame like a pop-up card's, so a white page still stands out on a white page: a panel of
            // ours (on_theme_colors_changed keeps its colour). The outer 2 px are shaped away.
            window.set_to_fill_layout();
            let Some(panel) = panel_create(Some(&mut FramePanel::new())) else { return };
            panel.set_background_color(popup_frame_color());
            let layout = panel.set_to_box_layout(Some(&BoxLayoutSettings {
                horizontal: 0,
                cross_axis_alignment: cef::sys::cef_axis_alignment_t::CEF_AXIS_ALIGNMENT_STRETCH.into(),
                inside_border_insets: Insets { top: strip, left: frame + 2, right: frame + 2, bottom: frame + 2 },
                ..Default::default()
            }));
            window.set_background_color(popup_frame_color());
            let popup = self.popup.clone();
            panel.add_child_view(Some(&mut View::from(&popup)));
            if let Some(layout) = layout { layout.set_flex_for_view(Some(&mut View::from(&popup)), 1); }
            window.add_child_view(Some(&mut View::from(&panel)));
            window.set_title(Some(&"Browsella".into()));
            let (w, h) = (self.width.max((240.0 * scale) as i32) + 2 * (frame + 2), self.height + strip + frame + 2);
            match parent {
                Some(p) if p.width > 0 && p.height > 0 =>
                    window.set_bounds(Some(&Rect { x: p.x + (p.width - w) / 2, y: p.y + (p.height - h) / 2, width: w, height: h })),
                _ => window.center_window(Some(&Size { width: w, height: h })),
            }
            // Not activatable: the page keeps the keyboard.
            let bar = chrome_view(POPUP_BAR, PopupBarClient::new(popup.clone()));
            if let Some(overlay) = window.add_overlay_view(Some(&mut View::from(&bar)), DockingMode::CUSTOM, 0) {
                let url = popup.browser().and_then(|b| b.main_frame()).map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
                overlay.set_bounds(Some(&Rect { x: 0, y: 0, width: w, height: strip }));
                overlay.set_visible(1);
                POPUP_ADDRESSES.with_borrow_mut(|all| all.push(PopupAddress { popup: popup.clone(), bar, overlay, page: None,
                    opener: self.opener, width: self.width, height: strip, scale, url, shown: 1.into(), ending: false.into(), under: Default::default(), rect: Default::default(), photo: Default::default() }));
            }
            window.show();
            shape_popup_window(window);
            popup.request_focus();
        }
        fn on_window_bounds_changed(&self, window: Option<&mut Window>, _bounds: Option<&Rect>) {
            let Some(window) = window else { return };
            shape_popup_window(window);
            let width = window.client_area_bounds_in_screen().width.max(1);
            refresh_popup_addresses(|entry| {
                let ours = entry.popup.is_same(Some(&mut View::from(&self.popup))) != 0;
                if ours { entry.overlay.set_bounds(Some(&Rect { x: 0, y: 0, width, height: entry.height })); }
                ours
            });
        }
        fn on_window_destroyed(&self, _w: Option<&mut Window>) {
            POPUP_ADDRESSES.with_borrow_mut(|all| all.retain(|entry| entry.popup.is_same(Some(&mut View::from(&self.popup))) == 0));
        }
    }
}

wrap_panel_delegate! {
    // Chromium resets a view's colour on theme changes (window activation): the frame keeps its own.
    struct FramePanel {}
    impl ViewDelegate {
        fn on_theme_changed(&self, view: Option<&mut View>) {
            if let Some(view) = view { view.set_background_color(popup_frame_color()); }
        }
    }
    impl PanelDelegate {}
}

wrap_task! {
    // Grows a pop-up card's view by its shadow, over a photo of the screen there.
    // shortcut: the photo is taken once per placement, so a page scrolled under the card leaves the band stale; re-shoot on scroll if that shows.
    struct ShadowPopupCard { popup: BrowserView }
    impl Task {
        fn execute(&self) {
            let Some(window) = peek(|slot| slot.as_ref().map(|shell| shell.window.clone())) else { return };
            let size = window.size();
            let handle = window.window_handle();
            let scale = window_shape::scale_for(handle, size.width);
            let px = |v: i32| (f64::from(v) * scale).round() as i32;
            let mine = |e: &PopupAddress| e.page.is_some() && e.popup.is_same(Some(&mut View::from(&self.popup))) != 0;
            let grown = POPUP_ADDRESSES.with(|cell| {
                let all = cell.try_borrow().ok()?;
                let entry = all.iter().find(|e| mine(e))?;
                let (x, y, w, h) = entry.rect.get();
                let m = POPUP_SHADOW;
                let (l, t, r, b) = (m.min(x).max(0), m.min(y).max(0), m.min(size.width - x - w).max(0), m.min(size.height - y - h).max(0));
                let (ex, ey, ew, eh) = (x - l, y - t, w + l + r, h + t + b);
                let (pw, ph) = (px(ew), px(eh));
                let pixels = window_shape::rect_rgba(handle, px(ex), px(ey), pw, ph)?;
                // The page just outside each corner, from the band: the card's corners show it, and so do
                // its page's bottom corners. (The card itself is in the photo too, so not from there.)
                let at = |cx: i32, cy: i32| {
                    let i = ((px(cy).clamp(0, ph - 1) * pw + px(cx).clamp(0, pw - 1)) * 4) as usize;
                    pixels.get(i..i + 3).map_or_else(|| format!("#{:06x}", window_bg_color() & 0xff_ffff), |c| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]))
                };
                *entry.under.borrow_mut() = vec![at(l - 3, t - 3), at(l + w + 2, t - 3), at(l - 3, t + h + 2), at(l + w + 2, t + h + 2)];
                let png = bitmap_png(&pixels, pw, ph)?;
                *entry.photo.borrow_mut() = Some((png, [l, t, r, b]));
                round_popup_page(entry);
                entry.overlay.set_bounds(Some(&Rect { x: ex, y: ey, width: ew, height: eh }));
                Some(())
            });
            if grown.is_some() {
                refresh_popup_addresses(|e| mine(e));
            }
        }
    }
}

/// A pop-up card's page rounds its bottom corners into the card's, over what is under them.
fn round_popup_page(entry: &PopupAddress) {
    let under = entry.under.borrow();
    let (Some(bl), Some(br)) = (under.get(2), under.get(3)) else { return };
    let Some(frame) = entry.popup.browser().and_then(|b| b.main_frame()) else { return };
    // Under a card's shadow (the screen can't be read there: overlays aren't in it), shaded as much as it is.
    let shade = |c: &String| if entry.photo.borrow().is_some() { format!("color-mix(in srgb, black 9%, {c})") } else { c.clone() };
    let script = popup_corner_script(&[String::new(), String::new(), shade(bl), shade(br)]);
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
}

/// `id` loaded a page: if it is a pop-up card's, round its corners again.
pub(crate) fn round_popup_page_of(id: i32) {
    POPUP_ADDRESSES.with(|cell| if let Ok(all) = cell.try_borrow() {
        if let Some(entry) = all.iter().find(|e| e.page.is_some() && e.popup.browser().is_some_and(|b| b.identifier() == id)) { round_popup_page(entry); }
    });
}

/// The frame round a pop-up window: the theme's window colour, a little darker.
fn popup_frame_color() -> u32 {
    let c = window_bg_color();
    let dim = |shift: u32| (((c >> shift) & 0xff) * 82 / 100) << shift;
    0xff00_0000 | dim(16) | dim(8) | dim(0)
}

/// The first tab's pop-up window: rounded like the pages, without the line Chromium draws round a frameless window (its outer 2 px).
fn shape_popup_window(window: &Window) {
    let size = window.size();
    window_shape::shape_rounded_inset(window.window_handle(), size.width, size.height, layout::PAGE_CORNER_RADIUS as f64, true, true, 2);
    // CEF puts back a plain rectangle after its own layout: shape again once that has run.
    post_delayed_task(ThreadId::UI, Some(&mut ShapePopupWindow::new(window.clone())), 120);
}

wrap_task! {
    struct ShapePopupWindow { window: Window }
    impl Task {
        fn execute(&self) {
            let size = self.window.size();
            window_shape::shape_rounded_inset(self.window.window_handle(), size.width, size.height, layout::PAGE_CORNER_RADIUS as f64, true, true, 2);
        }
    }
}

/// `ContentLife::do_close` for a pop-up card: true when the card is removed here.
pub(crate) fn popup_closing(id: i32) -> bool {
    if !is_popup(id) || CLOSE_ATTEMPTS.load(Ordering::Relaxed) > 0 { return false; }
    post_task(ThreadId::UI, Some(&mut RemovePopupCard::new(id)));
    true
}

/// Closes the pop-ups a tab opened (the tab is closing).
fn close_popups_of(tab: i32) {
    // A window closes itself: closing its browser would still ask about unsaved input.
    let (hosts, windows): (Vec<BrowserHost>, Vec<Window>) = POPUP_ADDRESSES.with_borrow(|all| {
        let ours = || all.iter().filter(|e| e.opener == tab);
        ours().for_each(|e| e.ending.set(true));
        (ours().filter(|e| e.page.is_some()).filter_map(|e| e.popup.browser()?.host()).collect(),
         ours().filter(|e| e.page.is_none()).filter_map(|e| e.popup.window()).collect())
    });
    for host in hosts { host.close_browser(1); }
    for window in windows { window.close(); }
}

/// `window.open` without a size from a tab: CEF makes the page, so its opener gets the window it asked for (null
/// reads as "pop-up blocked"), and it becomes a tab. Not from the first tab: its pop-ups are
/// Chrome-style too, and asking for the other style there crashes CEF 158.
fn popup_becomes_tab(opener: i32, target_url: Option<&CefString>, disposition: WindowOpenDisposition) -> bool {
    let url = target_url.map(CefString::to_string).unwrap_or_default();
    let web = url.starts_with("https://") || url.starts_with("http://") || matches!(url.as_str(), "" | "about:blank");
    let from_tab = || peek(|slot| slot.as_ref().is_some_and(|shell| shell.tab_index(opener).is_some_and(|at| shell.tabs[at].runtime_style() == RuntimeStyle::ALLOY)));
    let as_tab = disposition == WindowOpenDisposition::NEW_FOREGROUND_TAB && web && url.len() <= 8192 && from_tab();
    POPUP_TAB_OF.set(as_tab.then_some(opener));
    as_tab
}

fn open_popup_as_tab(opener: i32, target_url: Option<&CefString>, disposition: WindowOpenDisposition) -> i32 {
    let (current, foreground) = if disposition == WindowOpenDisposition::CURRENT_TAB {
        (true, true)
    } else if disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB {
        (false, false)
    } else if disposition == WindowOpenDisposition::SAVE_TO_DISK
        || disposition == WindowOpenDisposition::OFF_THE_RECORD
        || disposition == WindowOpenDisposition::IGNORE_ACTION {
        return 1;
    } else {
        (false, true)
    };
    let Some(url) = target_url.map(|u| u.to_string()) else { return 1 };
    // Sign-in buttons often open a blank pop-up, then send it to the provider; pages also open a blank tab
    // and give it an address later. Both need the window they opened (a tab made here returns null): CEF makes it.
    if matches!(url.as_str(), "" | "about:blank") { return 0; }
    if url.is_empty() || url.len() > 8192 { return 1; }
    if !url.starts_with("https://") && !url.starts_with("http://") && !url.starts_with("chrome-extension://") {
        return 1;
    }
    // Scripted popups (window.open with size features: sign-in, payment)
    // need a real window so the page keeps its handle (window.opener,
    // postMessage, popup.closed). Let CEF create it.
    if disposition == WindowOpenDisposition::NEW_POPUP {
        if !url.starts_with("chrome-extension://") { return 0; }
        defer(Pending::OpenPopupCard(url));
        return 1;
    }
    // CEF can report one window.open twice (popup creation plus its first
    // navigation); collapse same-URL reports arriving together.
    let duplicate = LAST_POPUP.with_borrow(|last| {
        matches!(last.as_ref(), Some((at, previous)) if previous == &url
            && at.elapsed() < std::time::Duration::from_millis(750))
    });
    if duplicate { return 1; }
    LAST_POPUP.with_borrow_mut(|last| *last = Some((std::time::Instant::now(), url.clone())));
    defer(Pending::OpenPopupTab { url, made: None, foreground, current, opener });
    1
}

/// Strict command check: the command must re-serialize to exactly what the
/// UI sent (no smuggled fields), treating an omitted optional field and an
/// explicit null alike. Without that, `{"type":"splitView"}` was rejected
/// because `SplitView { id: None }` serializes as `"id":null`.
fn command_round_trips(command: &Command, sent: serde_json::Value) -> bool {
    fn strip(value: serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => serde_json::Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k, whole(v))).collect()),
            other => other,
        }
    }
    // JavaScript sends a whole f64 (a scale of 1) as `1`; serde writes it back as `1.0`.
    fn whole(value: serde_json::Value) -> serde_json::Value {
        match value.as_f64() {
            Some(f) if value.is_f64() && f.fract() == 0.0 && f.abs() < 9e15 => serde_json::Value::from(f as i64),
            _ => value,
        }
    }
    serde_json::to_value(command).ok().map(strip) == Some(strip(sent))
}

/// This process's installed-app identity (app windows only), set once in
/// main() from --browsella-app-id/-url/-scope.
struct AppIdentity { slug: String, start_url: String, scope: String }
static APP_IDENTITY: std::sync::OnceLock<AppIdentity> = std::sync::OnceLock::new();

/// Should a top-level navigation from `from` to `to` leave the app window
/// for a normal Browsella tab? Only user-initiated, non-redirect moves from
/// inside the app's scope to another web page outside it. Redirects and
/// script navigations stay, so sign-in flows through identity providers
/// (and their redirects back) complete inside the app. So does a plain link
/// to a provider: signing in elsewhere would leave the app signed out.
fn app_leaves_scope(scope: &str, from: &str, to: &str, gesture: bool, redirect: bool) -> bool {
    gesture && !redirect && web_url(to).is_some()
        && (from.is_empty() || web_app::in_scope(scope, from))
        && !web_app::in_scope(scope, to) && !web_app::signs_in(scope, to)
}

/// Open a URL in the main Browsella profile: a running instance takes it
/// as a new tab (on_already_running_app_relaunch), otherwise it starts.
fn open_in_browser(url: &str) -> bool {
    let Some(exe) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file())
        .or_else(|| std::env::current_exe().ok()) else { return false };
    let mut cmd = crate::command(exe);
    if let Some(platform) = window_shape::platform_arg() { cmd.arg(platform); }
    cmd.arg(url)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    spawn_detached(&mut cmd)
}

pub(crate) fn defer(event: Pending) {
    PENDING.with_borrow_mut(|queue| queue.push(event));
    drain_pending();
}

/// Reads the shell from a CEF callback, which can arrive while it is being
/// changed: then there is no answer, where `with_borrow` would end the browser.
pub(crate) fn peek<T: Default>(read: impl FnOnce(&Option<Shell>) -> T) -> T {
    SHELL.with(|cell| cell.try_borrow().map(|slot| read(&slot)).unwrap_or_default())
}

fn drain_pending() {
    // `try_borrow_mut` keeps a re-entrant callback from panicking: if the
    // shell is already borrowed, the outer scope drains the queue when it
    // releases its borrow.
    SHELL.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return; };
        let Some(shell) = slot.as_mut() else { return; };
        // Applying one event can queue others.
        loop {
            let events = PENDING.with_borrow_mut(std::mem::take);
            if events.is_empty() { break; }
            for event in events {
                if ends_a_page(&event) {
                    ENDING.with_borrow_mut(|all| all.push(event));
                    post_task(ThreadId::UI, Some(&mut EndPages::new()));
                } else { apply_pending(shell, event); }
            }
            changed();
        }
    });
}

/// Destroys a page's browser. Callbacks from that very page (a DevTools answer, a key press, `window.close()`) lead
/// here, and Chromium ends the whole browser if the page goes before they return: `EndPages` does it afterwards.
fn ends_a_page(event: &Pending) -> bool {
    matches!(event, Pending::CloseTab(_) | Pending::TabClosed(_) | Pending::TabEnded(_) | Pending::CloseExtPopup(_))
}

thread_local! { static ENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) }; }

wrap_task! {
    struct EndPages;
    impl Task {
        fn execute(&self) {
            let events = ENDING.with_borrow_mut(std::mem::take);
            if events.is_empty() { return; }
            SHELL.with(|cell| match cell.try_borrow_mut() {
                Ok(mut slot) => if let Some(shell) = slot.as_mut() { for event in events { apply_pending(shell, event); } changed(); },
                // Busy: whoever has the shell drains the queue, which posts them again.
                Err(_) => PENDING.with_borrow_mut(|queue| queue.extend(events)),
            });
            drain_pending();
        }
    }
}

fn apply_pending(shell: &mut Shell, event: Pending) {
    match event {
        Pending::DragRegions(regions) => if shell.frameless { shell.window.set_draggable_regions(Some(&regions)); },
        Pending::Ask(kind) => {
            // Refused (fullscreen, or already replaced): the page must not wait for it.
            if asks::kind().as_ref() == Some(&kind) {
                // The click that asked is too recent for `PageKeepsFocus`.
                if shell.tab_focused() { shell.chrome_focus = false; }
                if shell.set_popover(Some(kind)).is_none() { asks::cancel(); }
                // The fill offer leaves the keyboard in the page: someone may be typing there already.
                else if asks::quiet() { shell.popover_quiet.set(true); }
            }
        }
        Pending::HalfFocused(id) => {
            if shell.split_shown() != Some(id) { return; }
            shell.activate_half(id);
            shell.remember_tab(id);
            shell.focused_for.set(Some(id)); // the click gave it the keyboard
            shell.show_active();
            changed();
        }
        Pending::LoginField(tab, field) => {
            // Typing in the form or the field going away closes the offer without counting as "Not now".
            if asks::filling() == Some(tab) { if field != 1 { let _ = shell.set_popover(None); } }
            else if field == 1 { passwords::offer_fill(shell, tab); }
        }
        Pending::SignInGone(page) => if asks::page() == Some(page) && asks::signing_in() { let _ = shell.set_popover(None); },
        Pending::AskGone(page) => {
            if asks::page() == Some(page) && !asks::saving_password() && !asks::signing_in() && !asks::opening_app() { let _ = shell.set_popover(None); }
        }
        Pending::DesktopLaunch(urls) => {
            // The launcher starts a second process even if this profile is
            // open. CEF forwards the request here on the UI thread.
            if !urls.is_empty() {
                shell.close_ext_popup();
                let _ = shell.set_popover(None);
                shell.chrome_focus = false;
                let first = shell.tabs.len();
                for url in urls.into_iter().take(128usize.saturating_sub(first)) {
                    shell.add_tab(&url, RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                }
                if first < shell.tabs.len() {
                    shell.active = first;
                    if let Some(browser) = shell.tabs[first].browser() {
                        shell.remember_tab(browser.identifier());
                    }
                    shell.show_active();
                    shell.tabs[first].request_focus();
                }
            }
            if shell.window.is_minimized() != 0 { shell.window.restore(); }
            shell.window.activate();
        }
        Pending::WebAppInstalled(payload) => shell.finish_web_app_install(&payload),
        Pending::AppRelaunch(url) => {
            if let Some(url) = url.filter(|u| APP_IDENTITY.get().is_some_and(|app| *u != app.start_url && web_app::in_scope(&app.scope, u))) {
                if let Some(frame) = shell.tabs.get(shell.active).and_then(|t| t.browser()).and_then(|b| b.main_frame()) {
                    frame.load_url(Some(&url.as_str().into()));
                }
            }
            if shell.window.is_minimized() != 0 { shell.window.restore(); }
            shell.window.activate();
        }
        Pending::PersistPermission { origin, kind, allow } => {
            for kind in kind.split(" and ") {
                shell.keep_permission(format!("{origin}|{kind}"), if allow { "allow" } else { "deny" }.to_owned());
            }
            shell.save_session(false);
        }
        Pending::Visit { tab, url, title } => {
            if shell.session_path.is_none() { return; }
            // Error-page tabs stay failed; a late visit record for the failed
            // URL must not consume the flag (load-end ordering varies).
            if content_requests::owns_error(tab) { return; }
            if LOAD_FAILED.with_borrow_mut(|failed| failed.remove(&tab)) { return; }
            if url.len() > 8192 || web_url(&url).is_none() { return; }
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            if let Some(index) = shell.history.iter().position(|visit| visit.url == url) {
                let mut visit = shell.history.remove(index);
                visit.count = visit.count.saturating_add(1);
                visit.at = at;
                if title.is_some() { visit.title = title; }
                shell.history.insert(0, visit);
            } else {
                shell.history.insert(0, Visit { url, title, count: 1, at });
            }
            shell.history.truncate(1000);
            refresh_top_sites(&shell.history);
        }
        Pending::InstallExtension(id) => { let _ = shell.install_webstore_extension(&id); }
        Pending::CloseExtPopup(browser_id) => { shell.destroy_closed_ext_popup(browser_id); }
        // A download started: show its progress, unless another card is open.
        Pending::TabClosed(id) => {
            if shell.closing_tabs.iter().find(|(tab, ..)| *tab == id).is_some_and(|(_, view, _)| leave_first(view)) {
                post_delayed_task(ThreadId::UI, Some(&mut EndClosedTab::new(id)), LEAVE_MS);
                return;
            }
            CLOSING_TABS.with_borrow_mut(|ids| { ids.remove(&id); });
            if let Some(pos) = shell.closing_tabs.iter().position(|(tab, _, _)| *tab == id) {
                let (_, view, overlay) = shell.closing_tabs.remove(pos);
                match overlay {
                    Some(overlay) => overlay.destroy(),
                    None => shell.content_panel.remove_child_view(Some(&mut View::from(&view))),
                }
            }
        }
        Pending::TabEnded(id) => {
            // Its view may still name the ended browser, or none by now.
            let gone = shell.tabs.iter().position(|tab| tab.runtime_style() == RuntimeStyle::CHROME && tab.browser().is_none_or(|b| b.identifier() == id));
            if let Some(index) = gone { let _ = shell.close_tab(index); shell.clean_up_tab(id); }
        }
        Pending::PageFullscreen(id, on) => shell.set_page_fullscreen(id, on),
        Pending::CloseTab(id) => {
            if let Some(index) = shell.tab_index(id) {
                let _ = shell.close_tab(index);
            }
        }
        Pending::External(id, url) => {
            let Some(browser) = browser_host_get_browser_by_identifier(id) else { return };
            let site = browser.main_frame().and_then(|frame| web_url(&CefString::from(&frame.url()).to_string()))
                .and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default();
            shell.leave_page_fullscreen();
            asks::external(&browser, &site, url);
        }
        Pending::AskLeave(leave::DOWNLOADS, closing) => {
            let Some(tab) = shell.tabs.get(shell.active).and_then(|tab| tab.browser()) else { return };
            match content_requests::running_downloads() {
                0 => leave::decided(leave::DOWNLOADS, closing, true), // finished meanwhile
                count => if !asks::leaving() { shell.leave_page_fullscreen(); asks::leave_downloads(tab.identifier(), count, closing); }
            }
        }
        Pending::AskLeave(id, closing) => {
            let Some(index) = shell.tab_index(id) else { return };
            // shortcut: one question at a time. Closing many tabs leaves the
            // other unsaved ones open, upgrade to a queue if that annoys.
            if asks::leaving() { return; }
            if index != shell.active {
                shell.go_to(index);
                shell.tabs_dirty.set(true);
                shell.remember_tab(id);
                shell.show_active();
            }
            shell.leave_page_fullscreen();
            asks::leave(id, closing);
        }
        Pending::CloseWindow(leave::Closing::Restart) => { let _ = shell.dispatch(Command::Restart); }
        Pending::CloseWindow(_) => { post_task(ThreadId::UI, Some(&mut PerformWindowAction::new(shell.window.clone(), WindowAction::Close))); }
        Pending::TabsChanged => shell.tabs_dirty.set(true),
        Pending::PopoverLoaded => shell.apply_appearance_vars(),
        Pending::PageBase(id, is_start) => {
            // The Chrome-style tab takes its page base from the view colour,
            // so a link or Back away from Start kept Start's dark colour.
            let Some(i) = shell.tabs.iter().position(|t| t.browser().is_some_and(|b| b.identifier() == id)) else { return };
            let desired = if is_start { START_BG.load(Ordering::Relaxed) } else { 0xffff_ffff };
            if let Some(cell) = shell.tab_bg_colours.get(i) {
                if cell.get() != desired { shell.tabs[i].set_background_color(desired); cell.set(desired); }
            }
        }
        Pending::ShowDownloads => {
            if shell.popover_kind.is_none() && shell.ext_popup.is_none() && shell.set_popover(Some("downloads".into())).is_some() { shell.popover_quiet.set(true); }
        }
        Pending::ExtPopupLoaded(browser_id) => {
            if shell.ext_popup.as_ref().and_then(|v| v.browser()).map(|b| b.identifier()) != Some(browser_id) { return; }
            if shell.ext_loading.get() {
                // It opened at its last size: give the page a moment to fill in before following it.
                post_delayed_task(ThreadId::UI, Some(&mut SizeExtPopup::new(browser_id)), 300);
            }
            // Normally its first size report has shown it already.
            if !shell.ext_shown.get() { shell.settle_ext(if shell.ext_photo_current() { 16 } else { 40 }); }
        }
        Pending::CoolExtPopup(generation) => if generation == shell.ext_warm_gen { shell.cool_ext_popup(); },
        Pending::SizeExtPopup(browser_id) => {
            if shell.ext_popup.as_ref().and_then(|v| v.browser()).map(|b| b.identifier()) != Some(browser_id) { return; }
            shell.ext_loading.set(false);
            shell.size_ext_popup();
        }
        Pending::ExtPopupStarted(browser_id) => {
            // A new page: what the last one was given (corner photo, card size) is gone.
            if shell.ext_popup.as_ref().and_then(|v| v.browser()).map(|b| b.identifier()) != Some(browser_id) { return; }
            shell.ext_photo.set(None); // the tab behind is the same: its photos stay
            shell.ext_bounds_key.set(-1);
            shell.ext_loading.set(shell.ext_size_known.get());
        }
        Pending::ResizeExtPopup(browser_id, width, height) => {
            // Ignore degenerate measurements (e.g. reported while the popup
            // viewport was 0/off-window): clamping those latched the popup
            // at the 260x160 minimum, a fill-layout page then measures its
            // own viewport forever and never grows back.
            if width < 10 || height < 10 { return; }
            if shell.ext_popup.as_ref().and_then(|v| v.browser()).map(|b| b.identifier()) != Some(browser_id) { return; }
            // Under the page until its size stops changing, but not for long.
            if !shell.ext_shown.get() {
                let late = shell.ext_opened_at.get().is_some_and(|t| t.elapsed().as_millis() > 600);
                if !shell.ext_photo_current() {
                    shell.ext_bounds_key.set(-1);
                    shell.layout_views();
                    shell.sample_ext_photo();
                }
                // Opened before, its size is known. Otherwise wait until it stops growing.
                shell.settle_ext(if late || shell.ext_size_known.get() { 16 } else { 40 });
            }
            shell.ext_reported.set(Some((width, height)));
            if !shell.ext_loading.get() { shell.size_ext_popup(); }
        }
        Pending::Download { url, name, ask } => {
            let host = shell.tabs.get(shell.active).and_then(|tab| tab.browser()).and_then(|browser| browser.host());
            if let Some(host) = host { content_requests::download_for_extension(&host, &url, name, ask); }
        }
        Pending::OpenPopupCard(url) => {
            if let Some(id) = url.strip_prefix("chrome-extension://").and_then(|rest| rest.split('/').next()) {
                let dir = shell.extensions.iter().find(|dir| shell.loaded_extensions.contains(*dir) && extensions::read_extension_meta(dir).id == id).cloned();
                if let Some(dir) = dir { let _ = shell.open_ext_page(&dir, &url, None, None); }
            } else if web_url(&url).is_some() {
                let popup = view(&url, ContentClient::new(), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                // Posted: placing the card reads the shell, which is borrowed here.
                post_task(ThreadId::UI, Some(&mut OpenWebCard::new(shell.window.clone(), popup)));
            }
        }
        Pending::OpenPopupTab { url, made, foreground, current, opener } => {
            if made.is_some() {
                // Checked when it was asked for; it may have no address yet.
            } else if url.starts_with("chrome-extension://") {
                let id = url["chrome-extension://".len()..].split('/').next().unwrap_or("");
                if id.is_empty() || !shell.extensions.iter().any(|dir| extensions::read_extension_meta(dir).id == id) {
                    return;
                }
            } else if web_url(url.strip_prefix("view-source:").unwrap_or(&url)).is_none() {
                return;
            }
            if current {
                if let Some(frame) = shell.tabs.get(shell.active).and_then(|t| t.browser()).and_then(|b| b.main_frame()) {
                    frame.load_url(Some(&url.as_str().into()));
                }
                return;
            }
            if shell.tabs.len() >= 128 {
                if let Some(host) = made.and_then(|page| page.browser()).and_then(|b| b.host()) { host.close_browser(1); }
                return;
            }
            match made {
                Some(page) => shell.take_tab(page, &url, RuntimeStyle::ALLOY),
                None => shell.add_tab(&url, RuntimeStyle::ALLOY, ChromeToolbarType::NONE),
            }
            let mut index = shell.tabs.len() - 1;
            // Like Chrome: right after the opener and the tabs it opened before.
            if let Some(from) = find_after(&shell.tabs, opener) {
                let opened_by = |t: &BrowserView| t.browser().is_some_and(|b| shell.openers.get(&b.identifier()) == Some(&opener));
                let mut to = from + 1;
                // Not past one that has left the opener's group: the group would break in two.
                let group = shell.tab_group.get(&opener).copied();
                while to < index && opened_by(&shell.tabs[to]) && shell.group_of_index(to) == group { to += 1; }
                let to = to.max(shell.pinned_count());
                let new_id = shell.tabs[index].browser().map(|b| b.identifier());
                if let Some(id) = new_id {
                    shell.openers.insert(id, opener);
                    let from = shell.tabs[from].browser().and_then(|b| b.main_frame()).map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
                    content_requests::watch_popup(id, from);
                    // Into the opener's workspace, which may not be the one on screen.
                    match shell.tab_workspace.get(&opener).copied() {
                        Some(space) => { shell.tab_workspace.insert(id, space); }
                        None => { shell.tab_workspace.remove(&id); }
                    }
                }
                shell.move_tab(index, to);
                index = to;
                // Like Chrome: a link opened from a grouped tab joins its group.
                if let (Some(id), Some(group)) = (new_id, shell.tab_group.get(&opener).copied()) { shell.tab_group.insert(id, group); }
                else if let Some(id) = new_id { shell.regroup_moved(id); }
            }
            if foreground {
                shell.active = index;
                if let Some(browser) = shell.tabs[shell.active].browser() { shell.remember_tab(browser.identifier()); }
            }
            shell.show_active();
        }
    }
}

/// The origin saved logins may be offered on: https only, where the page can't be swapped in transit.
fn login_origin(frame: &Frame) -> Option<String> {
    web_url(&CefString::from(&frame.url()).to_string()).filter(|url| url.scheme() == "https").map(|url| url.origin().ascii_serialization())
}

pub fn clear_favicon(tab: i32) {
    FAVICONS.with_borrow_mut(|favicons| { favicons.remove(&tab); });
}

pub fn favicon_for(tab: i32) -> Option<String> {
    FAVICONS.with_borrow(|favicons| favicons.get(&tab).cloned())
}

// A tab's /favicon.ico, fetched by Chromium: as a PNG data URL to the tab.
wrap_download_image_callback! {
    pub struct FaviconFetched { tab: i32 }
    impl DownloadImageCallback {
        fn on_download_image_finished(&self, _image_url: Option<&CefString>, http_status_code: std::os::raw::c_int, image: Option<&mut Image>) {
            if !(200..300).contains(&http_status_code) { return; }
            let Some(image) = image else { return };
            let (mut width, mut height) = (0, 0);
            let Some(png) = image.as_png(1.0, 1, Some(&mut width), Some(&mut height)) else { return };
            let mut bytes = vec![0; png.size()];
            if bytes.is_empty() || png.data(Some(&mut bytes), 0) != bytes.len() { return; }
            let data_url = format!("data:image/png;base64,{}", extensions::base64_encode(&bytes));
            post_task(ThreadId::UI, Some(&mut FaviconArrived::new(self.tab, data_url)));
        }
    }
}

pub fn mark_load_failed(tab: i32) {
    LOAD_FAILED.with_borrow_mut(|failed| { failed.insert(tab); });
}

pub fn clear_load_failed(tab: i32) {
    LOAD_FAILED.with_borrow_mut(|failed| { failed.remove(&tab); });
}

fn ui_frame(frame: &Frame) -> bool {
    let url = CefString::from(&frame.url()).to_string();
    frame.is_main() != 0 && (url == CHROME || url.starts_with(POPOVER))
}

/// The popover page is the same bundled app with `data-surface="popover"`, so
/// it shares the theme variables and glass styles instead of duplicating them.
fn popover_stream(root: &std::path::Path) -> Option<StreamReader> {
    let template = std::fs::read_to_string(root.join("index.html")).ok()?;
    let theme = start_theme_name();
    let html = template.replace(
        "<html lang=\"en\">",
        &format!("<html lang=\"en\" data-theme=\"{theme}\" data-surface=\"popover\">"),
    );
    let vars_css: String = SHELL.with(|slot| slot.try_borrow().ok()
        .and_then(|s| s.as_ref().map(|sh| sh.appearance_vars.iter().map(|(k, v)| format!("{k}:{v};")).collect()))
        .unwrap_or_default());
    let html = if vars_css.is_empty() { html } else {
        html.replace("</head>", &format!("<style>:root{{{vars_css}}}</style></head>"))
    };
    let mut handler = ByteReadHandler::new(Arc::new(Mutex::new(ByteStream::new(html.into_bytes()))));
    stream_reader_create_for_handler(Some(&mut handler))
}

wrap_scheme_handler_factory! {
    struct Assets { root: PathBuf }
    impl SchemeHandlerFactory {
        fn create(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
                  _unused: Option<&CefString>, request: Option<&mut Request>) -> Option<ResourceHandler> {
            let id = browser?.identifier();
            let request = request?;
            if CefString::from(&request.method()).to_string() != "GET" { return None; }
            let url = CefString::from(&request.url()).to_string();
            let start = url.starts_with(START);
            let reader = url.starts_with(reader_view::READER);
            let popover = url.starts_with(POPOVER);
            let popup = url.starts_with(POPUP_BAR);
            let relative = if start {
                if id == UI_BROWSER.load(Ordering::Relaxed) { return None; }
                // Standard schemes are canonicalized to `browsella://start/`, so
                // strip the separator CEF adds before looking up the entry file.
                url.strip_prefix(START)?.trim_start_matches('/')
            } else if reader {
                if !reader_view::owns(id) { return None; }
                url.strip_prefix(reader_view::READER)?
            } else if popover {
                if id != POPOVER_BROWSER.load(Ordering::Relaxed) { return None; }
                url.strip_prefix(POPOVER)?
            } else if popup {
                if !POPUP_BARS.lock().is_ok_and(|bars| bars.contains(&id)) { return None; }
                url.strip_prefix(POPUP_BAR)?
            } else {
                if id != UI_BROWSER.load(Ordering::Relaxed) { return None; }
                url.strip_prefix(CHROME)?
            };
            let relative = relative.split(['#', '?']).next().unwrap_or("");
            // Bundled artwork lives beside the bundled UI; serve it to every
            // Browsella surface (start page, chrome, popover), and only the
            // background directory and logo, with known image types.
            if relative.starts_with("media/") {
                let name = relative.strip_prefix("media/")?;
                let mime = if name == "logo.png" {
                    "image/png"
                } else {
                    let mut parts = name.split('/');
                    if parts.next() != Some("backgrounds") { return None; }
                    let file = parts.next()?;
                    if parts.next().is_some() { return None; }
                    let (id, extension) = file.rsplit_once('.')?;
                    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
                        return None;
                    }
                    match extension {
                        "webp" => "image/webp",
                        "png" => "image/png",
                        "jpg" | "jpeg" => "image/jpeg",
                        _ => return None,
                    }
                };
                let path = self.root.join("media").join(name);
                let stream = stream_reader_create_for_file(Some(&path.to_str()?.into()))?;
                return Some(StreamResourceHandler::new(200, "OK".into(), mime.into(), None, Some(stream)));
            }
            let (file, mime) = if relative.is_empty() {
                (if start { "start.html" } else if reader { "reader.html" } else if popup { "popup.html" } else { "index.html" }, "text/html")
            } else if reader && relative == "article.json" {
                ("", "application/json")
            } else if start {
                return None;
            } else {
                let name = relative.strip_prefix("assets/")?;
                if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)) {
                    return None;
                }
                let mime = match name.rsplit_once('.')?.1 {
                    "js" => "text/javascript",
                    "css" => "text/css",
                    _ => return None,
                };
                (relative, mime)
            };
            let stream = if file.is_empty() {
                reader_view::article_stream(id)?
            } else if reader && file == "reader.html" {
                reader_view::render_reader(&self.root)?
            } else if start && file == "start.html" {
                start_stream(&self.root)?
            } else if popover && file == "index.html" {
                popover_stream(&self.root)?
            } else {
                let path = self.root.join(file);
                stream_reader_create_for_file(Some(&path.to_str()?.into()))?
            };
            let mut headers = CefStringMultimap::new();
            if start {
                // The start page draws its background and may submit one
                // search form to exactly the configured engine's origin.
                let form_action = START_APPEARANCE.lock().ok()
                    .and_then(|value| value.as_ref().map(|a| a.search_action.clone()))
                    .and_then(|action| Url::parse(&action).ok())
                    .and_then(|url| {
                        let host = url.host_str()?;
                        Some(match url.port() {
                            Some(port) => format!("{}://{host}:{port}", url.scheme()),
                            None => format!("{}://{host}", url.scheme()),
                        })
                    })
                    .unwrap_or_else(|| "'none'".into());
                headers.append("Content-Security-Policy", &format!(
                    "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'; connect-src 'none'; form-action {form_action}"));
            } else {
                headers.append("Content-Security-Policy",
                    "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; connect-src 'self'; require-trusted-types-for 'script'; trusted-types dompurify");
            }
            Some(StreamResourceHandler::new(200, "OK".into(), mime.into(), Some(headers), Some(stream)))
        }
    }
}

wrap_load_handler! {
    struct RendererLoad;
    impl LoadHandler {
        fn on_load_start(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition: TransitionType) {
            if let Some(frame) = frame { network_blocker::page_started(frame); }
        }
    }
}

wrap_render_process_handler! {
    struct Renderer { router: Arc<RendererSideRouter> }
    impl RenderProcessHandler {
        fn load_handler(&self) -> Option<LoadHandler> { Some(RendererLoad::new()) }
        fn on_context_created(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, c: Option<&mut V8Context>) {
            network_blocker::inject_cosmetic(f.as_deref(), c.as_deref());
            if let Some(frame) = f.as_deref() {
                let url = CefString::from(&frame.url()).to_string();
                let webstore = url.starts_with("https://chromewebstore.google.com/")
                    || url.starts_with("https://chrome.google.com/webstore/");
                if webstore {
                    // Chrome's own Web Store asks `webstorePrivate`, which pinned
                    // CEF does not backend-wire. Hand a validated extension id to
                    // Browsella's verified CRX3 installer. No DOM injection, CSP
                    // relaxation, Trusted Types relaxation, or sandbox change.
                    let prefix = serde_json::to_string(WEBSTORE_PREFIX).unwrap_or_default();
                    let script = format!(r#"(()=>{{
    const PREFIX = {prefix};
    const install = () => {{
        const api = globalThis.chrome && chrome.webstorePrivate;
        if (!api || api.__browsellaInstall) return;
        api.beginInstallWithManifest3 = (details, callback) => {{
            const id = details && typeof details.id === 'string' ? details.id : '';
            console.log(PREFIX + id);
            if (callback) callback('');
        }};
        api.completeInstall = (_id, callback) => {{ if (callback) callback(); }};
        api.__browsellaInstall = true;
    }};
    if (globalThis.chrome && chrome.webstorePrivate) install(); else setTimeout(install, 0);
    // The store hides its own install action from non-Chrome brands, so route
    // the user's click on its Add to Chrome button to Browsella's verified
    // installer instead (delegated: the store is a single-page app).
    if (!globalThis.__browsellaAddToChrome) {{
        globalThis.__browsellaAddToChrome = true;
        document.addEventListener('click', event => {{
            const target = event.target && event.target.closest
                ? event.target.closest('button, a, [role="button"]') : null;
            if (!target) return;
            const text = (target.textContent || '').trim().toLowerCase();
            if (!text.includes('add to chrome')) return;
            const match = location.pathname.match(/\/([a-p]{{32}})(?:$|[/?#])/i);
            if (!match) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            console.log(PREFIX + match[1].toLowerCase());
        }}, true);
    }}
}})();"#);
                    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
                }
            }
            // Our docked DevTools: the frontend's embedder bridge (the browser side answers only its own view).
            let devtools = f.as_deref().filter(|f| f.is_main() != 0 && CefString::from(&f.url()).to_string().starts_with(devtools_dock::FRONTEND)).cloned();
            if f.as_deref().is_some_and(ui_frame) || devtools.is_some() {
                self.router.on_context_created(b.cloned(), f.cloned(), c.cloned());
            }
            if let Some(frame) = devtools { frame.execute_java_script(Some(&devtools_dock::HOST_SCRIPT.into()), None, 0); }
        }
        fn on_context_released(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, c: Option<&mut V8Context>) {
            if let Some(frame) = f.as_deref() { network_blocker::frame_gone(frame); }
            self.router.on_context_released(b.cloned(), f.cloned(), c.cloned());
        }
        fn on_process_message_received(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, source: ProcessId, m: Option<&mut ProcessMessage>) -> i32 {
            if let Some(message) = m.as_deref().filter(|m| source == ProcessId::BROWSER && CefString::from(&m.name()).to_string() == network_blocker::RULES_MESSAGE) {
                network_blocker::receive_rules(message);
                return 1;
            }
            if let (Some(message), Some(frame)) = (m.as_deref().filter(|m| source == ProcessId::BROWSER && CefString::from(&m.name()).to_string() == network_blocker::COSMETIC_MESSAGE), f.as_deref()) {
                network_blocker::apply_profile_css(frame, &CefString::from(&message.argument_list().map(|args| args.string(0)).unwrap_or_default()).to_string());
                return 1;
            }
            self.router.on_process_message_received(b.cloned(), f.cloned(), Some(source), m.cloned()) as i32
        }
    }
}

/// The toolbar or the menus lost their process: load them again, at most five
/// times a minute so a page that always crashes can't loop.
fn revive_ui(browser: &Browser, status: TerminationStatus, code: i32) {
    thread_local! { static RECENT: RefCell<Vec<std::time::Instant>> = const { RefCell::new(Vec::new()) }; }
    eprintln!("Browsella: interface process ended ({status:?}, {code})");
    let again = RECENT.with_borrow_mut(|recent| {
        recent.retain(|at| at.elapsed().as_secs() < 60);
        recent.push(std::time::Instant::now());
        recent.len() <= 5
    });
    if again { post_delayed_task(ThreadId::UI, Some(&mut ReviveUi::new(browser.clone())), 200); }
}

/// A crashed page counts as gone only once the system has written out its
/// memory, which left the tab stuck for a minute or more (and the page's
/// contents on disk). A limit of one byte skips the dump; zero still starts
/// the system's dump service.
fn no_core_dump() {
    unsafe extern "C" { fn setrlimit(resource: i32, limit: *const [u64; 2]) -> i32; }
    const RLIMIT_CORE: i32 = 4;
    unsafe { setrlimit(RLIMIT_CORE, &[1, 1]); }
}

wrap_task! {
    struct ReviveUi { browser: Browser }
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow_mut(|slot| { if let Some(shell) = slot { let _ = shell.set_popover(None); } });
            drain_pending();
            self.browser.reload();
        }
    }
}

wrap_request_handler! {
    struct ChromeNavigation { router: Arc<BrowserSideRouter> }
    impl RequestHandler {
        fn on_render_process_terminated(&self, browser: Option<&mut Browser>, status: TerminationStatus, code: i32, _text: Option<&CefString>) {
            self.router.on_render_process_terminated(browser.as_deref().cloned());
            if let Some(browser) = browser { revive_ui(browser, status, code); }
        }
        fn on_before_browse(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, r: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            if r.is_some_and(|r| CefString::from(&r.url()).to_string() == CHROME) {
                self.router.on_before_browse(b.cloned(), f.cloned());
                return 0;
            }
            1
        }
    }
}

wrap_life_span_handler! {
    struct ChromeLife { router: Arc<BrowserSideRouter> }
    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                UI_BROWSER.store(browser.identifier(), Ordering::Relaxed);
            }
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            self.router.on_before_close(browser.cloned());
        }
    }
}

wrap_drag_handler! {
    struct ChromeDrag;
    impl DragHandler {
        fn on_draggable_regions_changed(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, regions: Option<&[DraggableRegion]>) {
            if !browser.is_some_and(|browser| browser.identifier() == UI_BROWSER.load(Ordering::Relaxed))
                || !frame.as_deref().is_some_and(ui_frame) { return; }
            defer(Pending::DragRegions(regions.unwrap_or_default().to_vec()));
        }
    }
}

wrap_client! {
    struct ChromeClient { router: Arc<BrowserSideRouter> }
    impl Client {
        fn drag_handler(&self) -> Option<DragHandler> { Some(ChromeDrag::new()) }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(ChromeLife::new(self.router.clone())) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(ChromeNavigation::new(self.router.clone())) }
        fn on_process_message_received(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, source: ProcessId, m: Option<&mut ProcessMessage>) -> i32 {
            if !b.as_deref().is_some_and(|b| b.identifier() == UI_BROWSER.load(Ordering::Relaxed))
                || !f.as_deref().is_some_and(ui_frame) { return 0; }
            self.router.on_process_message_received(b.cloned(), f.cloned(), source, m.cloned()) as i32
        }
    }
}

wrap_life_span_handler! {
    struct PopoverLife { router: Arc<BrowserSideRouter> }
    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                POPOVER_BROWSER.store(browser.identifier(), Ordering::Relaxed);
            }
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            self.router.on_before_close(browser.cloned());
        }
    }
}

wrap_request_handler! {
    struct PopoverNavigation { router: Arc<BrowserSideRouter> }
    impl RequestHandler {
        fn on_render_process_terminated(&self, browser: Option<&mut Browser>, status: TerminationStatus, code: i32, _text: Option<&CefString>) {
            self.router.on_render_process_terminated(browser.as_deref().cloned());
            if let Some(browser) = browser { revive_ui(browser, status, code); }
        }
        fn on_before_browse(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, r: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            if r.is_some_and(|r| CefString::from(&r.url()).to_string().starts_with(POPOVER)) {
                self.router.on_before_browse(b.cloned(), f.cloned());
                return 0;
            }
            1
        }
    }
}

wrap_life_span_handler! {
    struct ExtPopupLife;
    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser { asks::EXT_POPUP.store(browser.identifier(), Ordering::Relaxed); }
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let id = browser.as_deref().map(|b| b.identifier()).unwrap_or(-1);
            defer(Pending::CloseExtPopup(id));
        }
        fn on_before_popup(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
                           _popup_id: i32, target_url: Option<&CefString>,
                           _target_frame_name: Option<&CefString>, target_disposition: WindowOpenDisposition,
                           _user_gesture: i32, _popup_features: Option<&PopupFeatures>,
                           _window_info: Option<&mut WindowInfo>, client: Option<&mut Option<Client>>,
                           _settings: Option<&mut BrowserSettings>,
                           _extra_info: Option<&mut Option<DictionaryValue>>,
                           _no_javascript_access: Option<&mut i32>) -> i32 {
            if target_disposition == WindowOpenDisposition::NEW_POPUP {
                size_popup(_popup_features, _window_info);
                if let Some(settings) = _settings { settings.background_color = 0xffff_ffff; } // white, as in tabs
            }
            // The new window is a page, not another extension card: with this
            // card's client it refused every web address and stayed blank.
            if let Some(client) = client { *client = Some(ContentClient::new()); }
            open_popup_as_tab(_browser.map_or(-1, |b| b.identifier()), target_url, target_disposition)
        }
    }
}

wrap_request_handler! {
    struct ExtPopupNavigation;
    impl RequestHandler {
        fn on_before_browse(&self, _b: Option<&mut Browser>, f: Option<&mut Frame>, r: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            if f.is_some_and(|f| f.is_main() == 0) { return 0; } // a frame may show a web page
            if r.is_some_and(|r| CefString::from(&r.url()).to_string().starts_with("chrome-extension://")) {
                return 0;
            }
            1
        }
    }
}

wrap_load_handler! {
    // The popover page can load after the chrome sent its appearance vars
    // (the Interface scale among them): give it the current ones.
    struct PopoverLoad;
    impl LoadHandler {
        fn on_load_end(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            if frame.as_ref().is_some_and(|f| f.is_main() != 0) { defer(Pending::PopoverLoaded); }
        }
    }
}

wrap_task! {
    struct CoolExtPopup { generation: u64 }
    impl Task {
        fn execute(&self) { defer(Pending::CoolExtPopup(self.generation)); }
    }
}

/// The file a hovered extension's process starts with: no code of the extension's runs.
const EXT_WARM_PAGE: &str = "/manifest.json";
fn is_warm_page(frame: &Frame) -> bool { CefString::from(&frame.url()).to_string().ends_with(EXT_WARM_PAGE) }

wrap_task! {
    struct SizeExtPopup { id: i32 }
    impl Task {
        fn execute(&self) { defer(Pending::SizeExtPopup(self.id)); }
    }
}

wrap_load_handler! {
    struct ExtPopupLoad;
    impl LoadHandler {
        fn on_load_start(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition: TransitionType) {
            let Some(frame) = frame.filter(|f| f.is_main() != 0 && !is_warm_page(f)) else { return };
            frame.execute_java_script(Some(&include_str!("extension_windows.js").into()), None, 0);
            // As soon as there is a body, not after the page's own start-up (a password manager's takes 250 ms).
            let prefix = serde_json::to_string(EXT_POPUP_HEIGHT_PREFIX).unwrap_or_else(|_| "\"\"".to_string());
            let script = include_str!("extension_popup.js")
                .replace("__PREFERRED_WIDTH__", &EXT_POPUP_WIDTH.to_string())
                .replace("__REPORT_PREFIX__", &prefix);
            let vars = SHELL.with(|slot| slot.try_borrow().ok().and_then(|s| s.as_ref().map(|shell| json!(shell.appearance_vars)))).unwrap_or_else(|| json!({}));
            let script = format!("{{const start = () => {{ for (const [name, value] of Object.entries({vars})) document.documentElement.style.setProperty(name, value);\n{script}\n}};\
                if (document.readyState === 'loading') document.addEventListener('readystatechange', start, {{once: true}}); else start();}}");
            frame.execute_java_script(Some(&script.as_str().into()), None, 0);
            if let Some(browser) = browser { defer(Pending::ExtPopupStarted(browser.identifier())); }
        }
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            if !frame.is_some_and(|f| f.is_main() != 0 && !is_warm_page(f)) { return; }
            if let Some(b) = browser { defer(Pending::ExtPopupLoaded(b.identifier())); }
        }
    }
}

wrap_display_handler! {
    struct ExtPopupDisplay;
    impl DisplayHandler {
        fn on_console_message(&self, browser: Option<&mut Browser>, _level: LogSeverity,
                              message: Option<&CefString>, _source: Option<&CefString>, _line: i32) -> i32 {
            if let Some(message) = message {
                let message = message.to_string();
                if let Some(rest) = message.strip_prefix(EXT_POPUP_HEIGHT_PREFIX) {
                    let mut parts = rest.trim().split('x');
                    let w = parts.next().and_then(|v| v.trim().parse::<i32>().ok());
                    let h = parts.next().and_then(|v| v.trim().parse::<i32>().ok());
                    if let (Some(w), Some(h)) = (w, h) {
                        let bid = browser.as_ref().map(|b| b.identifier()).unwrap_or(-1);
                        defer(Pending::ResizeExtPopup(bid, w, h));
                    }
                }
            }
            0
        }
    }
}

wrap_client! {
    struct ExtensionPopupClient;
    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(ExtPopupLife::new()) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(ExtPopupNavigation::new()) }
        fn download_handler(&self) -> Option<DownloadHandler> { Some(content_requests::ContentDownloads::new()) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(ExtPopupLoad::new()) }
        fn display_handler(&self) -> Option<DisplayHandler> { Some(ExtPopupDisplay::new()) }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> { Some(content_requests::PageMenu::new()) }
        fn jsdialog_handler(&self) -> Option<JsdialogHandler> { Some(asks::PageDialogs::new()) }
    }
}

wrap_client! {
    struct PopoverClient { router: Arc<BrowserSideRouter> }
    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(PopoverLife::new(self.router.clone())) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(PopoverNavigation::new(self.router.clone())) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(PopoverLoad::new()) }
        fn on_process_message_received(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, source: ProcessId, m: Option<&mut ProcessMessage>) -> i32 {
            if !b.as_deref().is_some_and(|b| b.identifier() == POPOVER_BROWSER.load(Ordering::Relaxed))
                || !f.as_deref().is_some_and(ui_frame) { return 0; }
            self.router.on_process_message_received(b.cloned(), f.cloned(), source, m.cloned()) as i32
        }
    }
}

wrap_display_handler! {
    struct PageDisplay;
    impl DisplayHandler {
        fn on_console_message(&self, browser: Option<&mut Browser>, _level: LogSeverity,
                              message: Option<&CefString>, source: Option<&CefString>, _line: i32) -> i32 {
            if let Some(message) = message {
                let message = message.to_string();
                if message == start_page::DRAWN {
                    let id = browser.filter(|b| b.main_frame().is_some_and(|f| CefString::from(&f.url()).to_string().starts_with(START))).map(|b| b.identifier());
                    if let Some(id) = id { start_page::tab_drawn(id); }
                    return 1;
                }
                if let Some(id) = message.strip_prefix(WEBSTORE_PREFIX) {
                    let source = source.map(|source| source.to_string()).unwrap_or_default();
                    // CEF does not always fill the console source; the page that
                    // produced the message identifies it reliably.
                    let page_url = browser.and_then(|browser| browser.main_frame())
                        .map(|frame| CefString::from(&frame.url()).to_string()).unwrap_or_default();
                    // A filled-in source must itself be the store: an iframe on
                    // a store page reports its own source and is not trusted.
                    let origin_url = if source.is_empty() { &page_url } else { &source };
                    let trusted_source = origin_url.starts_with("https://chromewebstore.google.com/")
                        || origin_url.starts_with("https://chrome.google.com/webstore/");
                    if trusted_source && page_url.starts_with("https://chrome") { defer(Pending::InstallExtension(id.to_owned())); }
                }
            }
            0
        }
        fn on_fullscreen_mode_change(&self, browser: Option<&mut Browser>, fullscreen: i32) {
            let Some(id) = browser.map(|b| b.identifier()) else { return };
            // Busy (or re-entered from our own exit_fullscreen call): applied once free; a repeat changes nothing.
            match SHELL.with(|cell| cell.try_borrow_mut().map(|mut slot| { if let Some(shell) = slot.as_mut() { shell.set_page_fullscreen(id, fullscreen != 0); } })) {
                Ok(()) => {}
                Err(_) => defer(Pending::PageFullscreen(id, fullscreen != 0)),
            }
        }
        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            let (Some(browser), Some(frame), Some(url)) = (browser, frame, url) else { return };
            if frame.is_main() == 0 { return; }
            popup_went_to(browser.identifier(), &url.to_string());
            content_requests::sound_for(browser);
            defer(Pending::TabsChanged); // in-page navigation has no load end
        }
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let (Some(browser), Some(title)) = (browser, title) {
                let title = title.to_string().chars().take(200).collect();
                TITLES.with_borrow_mut(|titles| { titles.insert(browser.identifier(), title); });
                changed();
                page_traits::refresh_title(browser);
            }
        }
    }
}

wrap_find_handler! {
    struct PageFind;
    impl FindHandler {
        fn on_find_result(&self, browser: Option<&mut Browser>, _identifier: i32, count: i32,
                          _rect: Option<&Rect>, ordinal: i32, _final_update: i32) {
            if let Some(browser) = browser {
                MATCHES.with_borrow_mut(|matches| {
                    let current = matches.entry(browser.identifier()).or_default();
                    if count >= 0 { current.0 = count; }
                    if ordinal >= 0 { current.1 = ordinal; }
                });
                changed();
            }
        }
    }
}

thread_local! {
    /// When tabs were last shown again: each takes the focus as it appears, and that is no click.
    static TABS_SHOWN: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

wrap_keyboard_handler! {
    // A new start tab takes the keyboard for a moment while it is shown. Letters typed right after Ctrl+T
    // belong in the address bar: hand them on, in the order they come.
    struct StartKeys;
    impl KeyboardHandler {
        fn on_pre_key_event(&self, browser: Option<&mut Browser>, event: Option<&KeyEvent>, _os_event: Option<&mut cef::sys::_XEvent>, _shortcut: Option<&mut i32>) -> i32 {
            const CONTROL_ALT_COMMAND: u32 = 1 << 2 | 1 << 3 | 1 << 7;
            let (Some(browser), Some(event)) = (browser, event) else { return 0 };
            let letter = event.type_ == KeyEventType::RAWKEYDOWN && event.character > 0x20 && event.character != 0x7f
                && event.modifiers & CONTROL_ALT_COMMAND == 0 && event.focus_on_editable_field == 0;
            if !letter || !tab_url(browser).is_some_and(|url| url.starts_with(START)) { return 0; }
            // By event: the toolbar may not have the focus, or not know of the new tab yet.
            let toolbar = browser_host_get_browser_by_identifier(UI_BROWSER.load(Ordering::Relaxed)).and_then(|b| b.main_frame());
            let (Some(toolbar), Some(typed)) = (toolbar, char::from_u32(event.character.into())) else { return 0 };
            let script = format!("dispatchEvent(new CustomEvent('browsella-typed',{{detail:{}}}))", json!(typed.to_string()));
            toolbar.execute_java_script(Some(&script.as_str().into()), None, 0);
            1
        }
    }
}

wrap_focus_handler! {
    // The half of a split view the user clicks is the one the toolbar works on.
    struct PageFocus;
    impl FocusHandler {
        // A closed tab on its way to an empty page (`leave_first`) must not take the keyboard with it.
        fn on_set_focus(&self, browser: Option<&mut Browser>, _source: FocusSource) -> i32 {
            browser.is_some_and(|b| CLOSING_TABS.with_borrow(|ids| ids.contains(&b.identifier()))) as i32
        }
        fn on_got_focus(&self, browser: Option<&mut Browser>) {
            let Some(id) = browser.map(|b| b.identifier()) else { return };
            // Not a click: a tab was just shown, or none yet (the window's own first focus at start).
            let shown = TABS_SHOWN.get().is_none_or(|at| at.elapsed().as_millis() < 150);
            if !shown && asks::SPLIT_TAB.load(Ordering::Relaxed) == id { defer(Pending::HalfFocused(id)); }
            post_delayed_task(ThreadId::UI, Some(&mut PageKeepsFocus::new()), 150);
        }
    }
}

wrap_completion_callback! {
    // Nothing to do, but CEF 158 calls it without checking that there is one, and crashes.
    struct CacheCleared;
    impl CompletionCallback { fn on_complete(&self) {} }
}

wrap_task! {
    // A click in the page took the keyboard from the address bar, which the toolbar doesn't always
    // report. A relayout takes it only for a moment and gives it back, so look a little later.
    struct PageKeepsFocus;
    impl Task {
        fn execute(&self) {
            SHELL.with(|cell| if let Ok(mut slot) = cell.try_borrow_mut() { if let Some(shell) = slot.as_mut() {
                if shell.chrome_focus && shell.window.is_active() != 0 && shell.tab_focused() { shell.chrome_focus = false; }
            } });
        }
    }
}

wrap_client! {
    struct ContentClient;
    impl Client {
        fn load_handler(&self) -> Option<LoadHandler> { Some(content_requests::ContentLoad::new()) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(content_requests::ContentNavigation::new()) }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(content_requests::ContentLife::new()) }
        fn permission_handler(&self) -> Option<PermissionHandler> { Some(content_requests::SitePermissions::new()) }
        fn download_handler(&self) -> Option<DownloadHandler> { Some(content_requests::ContentDownloads::new()) }
        fn find_handler(&self) -> Option<FindHandler> { Some(PageFind::new()) }
        fn focus_handler(&self) -> Option<FocusHandler> { Some(PageFocus::new()) }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> { Some(StartKeys::new()) }
        fn display_handler(&self) -> Option<DisplayHandler> { Some(PageDisplay::new()) }
        fn jsdialog_handler(&self) -> Option<JsdialogHandler> { Some(asks::PageDialogs::new()) }
        fn dialog_handler(&self) -> Option<DialogHandler> { Some(file_picker::FilePicker::new()) }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> { Some(content_requests::PageMenu::new()) }
        fn on_process_message_received(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>, _source: ProcessId, _m: Option<&mut ProcessMessage>) -> i32 {
            0
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Command {
    State, NewTab, Back, Forward, Reload, MinimizeWindow, ToggleMaximizeWindow, CloseWindow,
    Activate { id: i32 }, Close { id: i32 },
    /// The toolbar lets go of the keyboard for the page in tab `id`, if that is still the one on screen.
    FocusPage { id: i32 },
    Navigate { input: String },
    Resize { height: i32, #[serde(default, skip_serializing_if = "Option::is_none")] overlay_height: Option<i32>, #[serde(default, skip_serializing_if = "Option::is_none")] sidebar_width: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] sidebar_right: Option<bool>, #[serde(default, skip_serializing_if = "Option::is_none")] sidebar_sliding: Option<bool> },
    /// The user's answer to the open card (see asks).
    /// `secret` is a typed password: never logged, never in the state.
    Answer { id: u64, ok: bool, text: String, item: i32, #[serde(default, skip_serializing_if = "String::is_empty")] secret: String },
    /// Show one chrome popover in its own size-to-content view (`None` hides).
    Popover { kind: Option<String> },
    /// The popover view measured its card; position and show the view at it.
    PopoverSize { width: i32, height: i32, #[serde(default)] scale: Option<f64>, #[serde(default)] clip: Option<i32> },
    /// The shown card has drawn: uncover it (see place_popover).
    PopoverPainted,
    /// The surface card has unmounted (exit complete): retract now.
    PopoverGone,
    TabMenu { open: bool },
    SetAppearanceVars { vars: std::collections::BTreeMap<String, String> },
    /// Anchor the suggestions overlay under the omnibox (x/width in DIP).
    PopoverPlace { x: i32, width: i32, #[serde(default, skip_serializing_if = "Option::is_none")] y: Option<i32> },
    /// Omnibox suggestion state relayed to the popover-surface view, which
    /// renders the dropdown as an overlay card like the other popovers so
    /// opening it never changes the chrome view height (page never moves).
    OmniQuery { query: String, open: bool, index: i32 },
    /// Run the header view's suggestion at `index` (click in overlay card).
    SuggestionRun { index: i32 },
    FocusFind,
    ToggleSidebar,
    DefaultBrowser { set: bool },
    OpenSettings { #[serde(default, skip_serializing_if = "Option::is_none")] section: Option<String> },
    /// Download a verified CRX3 extension from Chromium's extension update
    /// service, unpack it into profile `extensions`, register it; restart to
    /// load it. `id` is a Chrome Web Store extension id.
    InstallWebStoreExtension { id: String },
    SetZoom { percent: u16 },
    Find { text: String, direction: FindDirection },
    StopFind,
    Stop,
    ClearHistory,
    DeleteHistory { urls: Vec<String> },
    RetryDownload { url: String },
    /// `cookies` / `passwords` left out mean yes (Settings imports everything).
    ImportFromBrowser { source: String, #[serde(default)] cookies: Option<bool>, #[serde(default)] passwords: Option<bool> },
    OpenPage { page: String },
    OpenReader,
    PictureInPicture,
    /// Takes a picture of the tab on screen for its hover card (the pointer is on the tab strip).
    CaptureTab,
    /// The hover card picture of tab `id`, as `{"image": data URL or null}`.
    TabPreview { id: i32 },
    /// The Performance page's figures (it asks every few seconds while open).
    GetPerformance,
    SetBlocking { enabled: bool },
    SetTabFreezing { minutes: u32 },
    SetPerformanceSaver { enabled: bool },
    /// Adds (`excluded`) or removes a site that is never frozen.
    SetFreezeExclusion { site: String, excluded: bool },
    /// Makes a workspace and shows it.
    NewWorkspace { name: String },
    /// Shows workspace `id` (0: the main one).
    SwitchWorkspace { id: u32 },
    RenameWorkspace { id: u32, name: String },
    /// Removes a workspace; its tabs move to the main one, never closed.
    DeleteWorkspace { id: u32 },
    MoveToWorkspace { tab: i32, workspace: u32 },
    ResolvePermission { id: String, allow: bool },
    ResolveDownload { id: u32, allow: bool },
    PauseDownload { id: u32 },
    ResumeDownload { id: u32 },
    SetDownloadsDir { dir: String },
    NewTabAt,
    CloseLeft,
    Cycle { direction: String },
    Pin { id: i32, pinned: bool },
    SetShortcuts { bindings: BTreeMap<String, String> },
    ToggleBookmark { url: String, title: Option<String> },
    RemoveBookmark { url: String },
    /// Renames or refiles a bookmark where it stands.
    EditBookmark { url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] folder: Option<String> },
    /// Moves a bookmark one place up (-1) or down (1) among those in its folder.
    MoveBookmark { url: String, by: i32 },
    ReopenClosedTab,
    DuplicateTab { id: i32 },
    /// Drag-reorder: move tab `id` to position `to` (clamped).
    MoveTab { id: i32, to: usize },
    /// Ctrl+W: closes the active tab, but only steps away from a pinned one.
    CloseActive,
    NewGroup { id: i32 },
    /// Puts a tab in a group, or (`group` absent) takes it out.
    SetGroup { id: i32, #[serde(default, skip_serializing_if = "Option::is_none")] group: Option<u32> },
    UpdateGroup { group: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] collapsed: Option<bool> },
    Ungroup { group: u32 }, CloseGroup { group: u32 },
    MoveGroup { group: u32, to: usize },
    CloseOthers { id: i32 },
    SetMuted { id: i32, muted: bool },
    /// Task manager: ends the tab's page process (the tab then offers a reload).
    EndTab { id: i32 },
    Print,
    DevTools,
    SavePage,
    Screenshot,
    OpenDownload { id: u32 },
    RevealDownload { id: u32 },
    ClearDownloads,
    /// Blocking off (`allowed`) or on for the active page's site.
    SetBlockingAllowed { allowed: bool, #[serde(default, skip_serializing_if = "Option::is_none")] site: Option<String> },
    SetCustomFilters { text: String },
    SetAskWhereToSave { enabled: bool },
    AddExtension { dir: String },
    RemoveExtension { dir: String },
    PinExtension { dir: String, pinned: bool },
    SetExtensionEnabled { dir: String, enabled: bool },
    OpenExtensionOptions { dir: String },
    OpenExtensionPopup { dir: String, #[serde(default, skip_serializing_if = "Option::is_none")] x: Option<i32>, #[serde(default, skip_serializing_if = "Option::is_none")] y: Option<i32> },
    /// The pointer is on the extension's button: start its process, so that its pop-up opens at once.
    WarmExtensionPopup { dir: String },
    CloseExtensionPopup,
    CancelExtensionInstall,
    DismissExtensionInstall,
    ApproveExtensionInstall { dir: String, #[serde(default, skip_serializing_if = "Option::is_none")] restart: Option<bool> },
    Restart,
    OpenExtensionsDir,
    SplitView { id: Option<i32> },
    SwapSplit,
    NewPrivateWindow,
    /// Fill the login the user picked; the origin must still be the active tab's.
    FillLogin { origin: String, username: String },
    InstallWebApp,
    RemoveWebApp { slug: String },
    /// Passwords are fetched on demand (Settings) instead of riding every
    /// state reply — the list can be large.
    GetPasswords,
    /// Tries the keyring again; `fresh` starts a new vault if it still fails (the old file is kept).
    ReopenVault { fresh: bool },
    SetPasswordManager { enabled: bool },
    RevealPassword { origin: String, username: String },
    EditPassword { origin: String, username: String,
        #[serde(default, rename = "newUsername", skip_serializing_if = "Option::is_none")] new_username: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] password: Option<String> },
    DeletePassword { origin: String, username: String },
    /// A login typed in Settings: `site` as typed (a host or address).
    AddPassword { site: String, username: String, password: String },
    ForgetNeverSave { origin: String },
    /// A password was just copied: take it off the clipboard later.
    ClearCopiedPassword,
    /// The large parts of the state (see `lists_rev`).
    Lists,
    SetSitePermission { kind: String, decision: Option<String> },
    SetRestoreTabs { enabled: bool },
    SetAutoUpdate { enabled: bool },
    /// Settings → Use native Wayland; applies at the next start.
    SetNativeWayland { enabled: bool },
    ClearBrowsingData,
    SetTheme { theme: String },
    /// The chrome's appearance settings for the native start page.
    SetStartAppearance { appearance: StartAppearance },
    /// Explicit settled start-photo geometry ("<w>px <h>px" size/position),
    /// applied live without reload (see START_GEOMETRY).
    SetStartGeometry { size: String, position: String },
    /// Pinned start-page shortcuts (url + title), shown before top sites.
    SetStartShortcuts { shortcuts: Vec<session::Bookmark> },
    /// The chrome owns keyboard focus (omnibox focused): page focus requests
    /// must not steal it back.
    ChromeFocus { owned: bool },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum FindDirection { Initial, Next, Previous }

wrap_task! {
    pub struct FaviconArrived { tab: i32, data_url: String }
    impl Task {
        fn execute(&self) {
            FAVICONS.with_borrow_mut(|favicons| { favicons.insert(self.tab, self.data_url.clone()); });
            changed();
            if self.data_url.len() > 32768 || !self.data_url.starts_with("data:image/") { return; }
            // Keep the host-keyed copy for the start page (persisted on exit).
            SHELL.with_borrow_mut(|slot| {
                let Some(shell) = slot else { return };
                let host = shell.tabs.iter()
                    .filter_map(|tab| tab.browser())
                    .find(|browser| browser.identifier() == self.tab)
                    .and_then(|browser| browser.main_frame())
                    .and_then(|frame| Url::parse(&CefString::from(&frame.url()).to_string()).ok())
                    .and_then(|url| url.host_str().map(str::to_owned));
                let Some(host) = host else { return };
                if shell.favicons.len() >= 80 && !shell.favicons.contains_key(&host) { return; }
                shell.favicons.insert(host, self.data_url.clone());
                publish_favicons(&shell.favicons);
            });
        }
    }
}

wrap_task! {
    struct WebAppInstalled { payload: String }
    impl Task {
        fn execute(&self) { defer(Pending::WebAppInstalled(self.payload.clone())); }
    }
}

wrap_task! {
    struct NotifyInstallProgress;
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                if let Some(shell) = slot {
                    shell.popover_event("extension-progress");
                    let _ = shell.chrome_event("extension-progress");
                }
            });
        }
    }
}

wrap_task! {
    struct RegisterUnpackedExtension { dir: String }
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow_mut(|slot| {
                if let Some(shell) = slot {
                    if shell.extensions.len() < 64 && !shell.extensions.contains(&self.dir) {
                        shell.extensions.push(self.dir.clone());
                    }
                    if !shell.disabled_extensions.contains(&self.dir) {
                        shell.disabled_extensions.push(self.dir.clone());
                    }
                    // Fresh from the store: not enableable until the install
                    // permissions stage is approved (dismissing it leaves it
                    // listed here, disabled and unapproved).
                    if !shell.unapproved_extensions.contains(&self.dir) {
                        shell.unapproved_extensions.push(self.dir.clone());
                    }
                }
            });
            drain_pending();
        }
    }
}

// An extension popup loads, sizes and paints itself underneath the page view,
// then is raised: no hide, no resize, so nothing flashes.
wrap_task! {
    struct SettleExt { generation: u64 }
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                let Some(shell) = slot.as_ref().filter(|shell| self.generation == shell.ext_gen.get() && !shell.ext_shown.get()) else { return };
                let Some(view) = &shell.ext_popup else { return };
                if !shell.ext_photo_current() {
                    shell.sample_ext_photo();
                    return shell.settle_ext(40); // let the page paint it
                }
                shell.ext_shown.set(true);
                shell.layout_views();
                if let Some(overlay) = &shell.ext_popup_overlay { overlay.set_visible(1); }
                if let Some(window) = view.window() { window.activate(); }
                // Its own menu or dialog stays on top, with the keyboard.
                if shell.raise_ext_card() { return; }
                view.request_focus();
                // Restart the outside-focus grace from show time so the poll
                // cannot close it at once.
                shell.ext_opened_at.set(Some(std::time::Instant::now()));
                if let Some(host) = view.browser().and_then(|b| b.host()) { host.set_focus(1); }
            });
        }
    }
}

// Sample the popover's corners after the hidden overlay
// has repainted away, then re-show (and re-assert omnibox host focus for
// suggestions, whose showing otherwise steals it).
wrap_task! {
    struct SamplePopoverCorners { generation: u64, attempt: u32 }
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                if let Some(shell) = slot {
                    if self.generation != shell.popover_gen.get() { return; }
                    shell.popover_sample_pending.set(false);
                    if !shell.presented.get() || !shell.popover_ready.get() { return; }
                    // Already shown: never sample our own surface (self-
                    // sampling locks in dark corner colours).
                    if shell.popover_kind.is_none() || shell.popover_shown.get() { return; }
                    // The previous card can stay in the composite well past
                    // the hide (seen >80 ms on a GPU desktop); its pixels
                    // sampled as corners were the squares around fast-
                    // reopened popovers. Wait until it is really gone.
                    if self.attempt < 12 && shell.composite_shows_ghost() || self.attempt < 40 && shell.composite_unpainted() {
                        shell.popover_sample_pending.set(true);
                        post_delayed_task(ThreadId::UI, Some(&mut SamplePopoverCorners::new(self.generation, self.attempt + 1)), 25);
                        return;
                    }
                    shell.popover_ghost.replace(None);
                    shell.sample_corners();
                    if shell.show_when_backed() { return; }
                    shell.show_popover();
                }
            });
        }
    }
}

wrap_task! {
    // Looks at the new start tab every frame; once painted it goes over the tab it replaces.
    struct TabArrived { id: i32, looks: u32 }
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                let Some(shell) = slot else { return };
                if shell.arriving.get().is_none_or(|(new, _)| new != self.id) { return; }
                // Half a second at most: then as it is.
                let ready = start_page::take_drawn(self.id) || self.looks > 30;
                if ready { shell.tab_arrived(self.id); }
                else { post_delayed_task(ThreadId::UI, Some(&mut TabArrived::new(self.id, self.looks + 1)), 16); }
            });
        }
    }
}

wrap_task! {
    // An address given to a start tab that is still beside the window, one pixel wide (`arrive_from`): a page laid
    // out like that opens scrolled down to the field it focuses. It loads as soon as the tab is in place.
    struct LoadOnArrival { id: i32, url: String }
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                let Some(shell) = slot else { return };
                if shell.arriving.get().is_some_and(|(new, _)| new == self.id) {
                    post_delayed_task(ThreadId::UI, Some(&mut LoadOnArrival::new(self.id, self.url.clone())), 16);
                    return;
                }
                let Some(index) = shell.tab_index(self.id) else { return };
                let Some(frame) = shell.tabs[index].browser().and_then(|browser| browser.main_frame()) else { return };
                typed_url(self.id, &self.url);
                frame.load_url(Some(&self.url.as_str().into()));
                shell.tabs[index].set_background_color(0xffff_ffff);
                if let Some(cell) = shell.tab_bg_colours.get(index) { cell.set(0xffff_ffff); }
            });
        }
    }
}

// Settle step for popover move/resize bursts: after 120ms without a new
// rect, hide once, lay out at the final rect, then sample+show. Stale
// generations (newer rects arrived meanwhile) abort.
wrap_task! {
    struct ResamplePopover { generation: u64 }
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                if let Some(shell) = slot {
                    if self.generation != shell.popover_gen.get() { return; }
                    if shell.popover_kind.is_none() || !shell.popover_shown.get() { return; }
                    shell.capture_popover_ghost();
                    shell.hide_popover_overlay();
                    shell.popover_up.set(false);
                    shell.popover_shown.set(false);
                    shell.layout_views();
                    if shell.popover_kind.is_some() && !shell.popover_sample_pending.get() {
                        shell.popover_sample_pending.set(true);
                        post_delayed_task(ThreadId::UI, Some(&mut SamplePopoverCorners::new(self.generation, 0)), 30);
                    }
                }
            });
        }
    }
}

// Backstop retract if the surface's PopoverGone never arrives (its exit
// timer normally hides the overlay in the same beat the card unmounts).
wrap_task! {
    struct HidePopover;
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                if let Some(shell) = slot {
                    if shell.popover_kind.is_none() {
                        if !shell.popover_low.get() || shell.popover_shown.get() { shell.hide_popover_overlay(); }
                        shell.popover_up.set(false);
                        shell.popover_shown.set(false);
                    }
                }
            });
        }
    }
}

wrap_task! {
    struct SendReply { callback: Arc<Mutex<dyn BrowserSideCallback>>, result: Option<String> }
    impl Task {
        fn execute(&self) {
            let callback = self.callback.lock().unwrap();
            match &self.result {
                Some(value) => callback.success_str(value),
                None => callback.failure(400, "Unsupported Browsella command"),
            }
        }
    }
}

struct Queries;
impl BrowserSideHandler for Queries {
    fn on_query_str(&self, _browser: Option<Browser>, _frame: Option<Frame>, _query_id: i64, request: &str,
                    persistent: bool, callback: Arc<Mutex<dyn BrowserSideCallback>>) -> bool {
        // Still bounded, but large enough for a start-page background data
        // URL (the appearance command caps its image at 600 KB).
        let command = if !persistent && request.len() <= 1_048_576 {
            // Single text parse; the round-trip compare keeps the strict
            // no-smuggled-fields property of the previous triple parse.
            serde_json::from_str::<serde_json::Value>(request).ok().and_then(|value| {
                let command = serde_json::from_value::<Command>(value.clone()).ok()?;
                command_round_trips(&command, value).then_some(command)
            })
        } else { None };
        drain_pending();
        if let Some(Command::DefaultBrowser { set }) = command {
            if !_frame.as_ref().is_some_and(|f| f.is_main() != 0 && CefString::from(&f.url()).to_string() == CHROME) {
                return false;
            }
            std::thread::spawn(move || {
                let status = if set && ensure_browser_entry().is_none() { "unverified" }
                    else { desktop_default(set, is_plasma(), desktop_command) };
                post_task(ThreadId::UI, Some(&mut SendReply::new(callback, Some(status.to_owned()))));
            });
            return true;
        }
        // Busy (a native dialog or drag runs its own event loop inside a command): no answer, where a second borrow would end the browser.
        let result = command.and_then(|command| SHELL.with(|cell| cell.try_borrow_mut().ok()?.as_mut()?.dispatch(command)));
        drain_pending();
        post_task(ThreadId::UI, Some(&mut SendReply::new(callback, result))) != 0
    }
}

wrap_browser_view_delegate! {
    struct ViewStyle { style: RuntimeStyle, toolbar: ChromeToolbarType }
    impl ViewDelegate {
        fn preferred_size(&self, view: Option<&mut View>) -> Size {
            if view.is_some_and(|view| view.id() == 1) {
                return Size { width: 1080, height: CHROME_HEIGHT.load(Ordering::Relaxed) };
            }
            Size::default()
        }
        fn on_theme_changed(&self, view: Option<&mut View>) {
            // CEF resets a view's colour on theme changes, which the
            // Chrome-style tab gets on window activation: put the page base
            // back (Start's colour, white for web pages).
            let Some(view) = view else { return };
            let Some(browser_view) = view.as_browser_view() else { return };
            let Some(frame) = browser_view.browser().and_then(|b| b.main_frame()) else { return };
            let url = CefString::from(&frame.url()).to_string();
            if url.is_empty() || url == CHROME || url.starts_with("browsella://popover") { return; }
            view.set_background_color(if url.starts_with(START) { START_BG.load(Ordering::Relaxed) } else { 0xffff_ffff });
        }
    }
    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle { self.style }
        fn chrome_toolbar_type(&self, _unused: Option<&mut BrowserView>) -> ChromeToolbarType { self.toolbar }
        fn delegate_for_popup_browser_view(&self, _view: Option<&mut BrowserView>, _settings: Option<&BrowserSettings>,
                                           _client: Option<&mut Client>, is_devtools: i32) -> Option<BrowserViewDelegate> {
            // A pop-up opened from a pop-up gets the same window.
            (is_devtools == 0).then(|| ViewStyle::new(self.style, ChromeToolbarType::NONE))
        }
        fn on_popup_browser_view_created(&self, view: Option<&mut BrowserView>, popup: Option<&mut BrowserView>, is_devtools: i32) -> i32 {
            // A card inside the browser window, under a header that names the site.
            // DevTools keeps CEF's own window.
            let (Some(view), Some(popup), 0) = (view, popup, is_devtools) else { return 0 };
            let (width, height) = POPUP_SIZE.with(|cell| cell.take()).unwrap_or((800, 600));
            let opener = view.browser().map_or(-1, |b| b.identifier());
            if POPUP_TAB_OF.take() == Some(opener) {
                defer(Pending::OpenPopupTab { url: "about:blank".into(), made: Some(popup.clone()), foreground: true, current: false, opener });
                return 1;
            }
            // The first tab is Chrome-style, and so are its pop-ups: CEF crashes when one is put in an overlay.
            if self.style == RuntimeStyle::CHROME {
                // One opened from a pop-up belongs to the same tab.
                let opener = POPUP_ADDRESSES.with_borrow(|all| all.iter().find(|e| e.popup.browser().is_some_and(|b| b.identifier() == opener)).map(|e| e.opener)).unwrap_or(opener);
                return window_create_top_level(Some(&mut PopupWindow::new(popup.clone(), opener, width, height))).is_some() as i32;
            }
            let Some(window) = view.window() else { return 0 };
            open_popup_card(&window, popup.clone(), opener, width, height).is_some() as i32
        }
    }
}


/// Start-page views get an OPAQUE background matched to the artwork's
/// dimmed average (appearance_bg_color): a transparent cleared frame does
/// not composite in windowed CEF — it falls back to the global settings
/// colour (white by default), which flashed on every bounds resize, e.g.
/// the final tick of the sidebar toggle animation. An opaque average
/// colour makes any residual cleared frame blend with the dimmed photo.

/// Window/content-panel background, shown wherever a cleared transparent
/// surface composites at the bottom of the stack (e.g. the last bounds
/// resize at the end of the sidebar animation). Dark themes use a slate
/// close to the dimmed-photo average so those frames blend in instead of
/// flashing the default white; light themes use their page background.
/// Browsella umbrella icon loaded from the bundled UI assets (relative to
/// the executable, so the AppImage layout works unchanged).
pub fn window_icon_image() -> Option<Image> {
    let exe = std::env::current_exe().ok()?;
    let bytes = std::fs::read(exe.parent()?.join("ui/media/logo.png")).ok()?;
    let image = image_create()?;
    (image.add_png(1.0, Some(&bytes)) != 0).then_some(image)
}

fn window_bg_color() -> u32 {
    match START_THEME.load(Ordering::Relaxed) {
        1 => 0xfff4eedd, // sepia
        2 => 0xffeef1f4, // gray
        3 | 4 => 0xff444d59, // night / midnight
        _ => 0xfff6f8fc, // light
    }
}

thread_local! {
    static SNAPS: RefCell<BTreeMap<i32, CornerCapture>> = const { RefCell::new(BTreeMap::new()) };
    static SNAP_OBSERVER: RefCell<Option<Registration>> = const { RefCell::new(None) };
    static CORNER_GENERATIONS: RefCell<BTreeMap<i32, u64>> = const { RefCell::new(BTreeMap::new()) };
}

wrap_dev_tools_message_observer! {
    struct SnapObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, _browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(job) = SNAPS.with_borrow_mut(|m| m.remove(&message_id)) else { return; };
            if success == 0 || !current_corners(job.tab, job.generation) { return; }
            let Some(data) = result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())
                .and_then(|v| v.get("data").and_then(|d| d.as_str()).map(str::to_owned)) else { return; };
            post_task(ThreadId::FILE_USER_BLOCKING, Some(&mut layout::DecodeCorners::new(job, data)));
        }
    }
}

// Rounded page corners: delayed so the chrome has repainted before its
// colour beside each corner is sampled.
wrap_task! {
    struct PageCorners { id: i32, generation: u64 }
    impl Task {
        fn execute(&self) {
            if current_corners(self.id, self.generation) {
                SHELL.with_borrow(|slot| if let Some(shell) = slot { shell.apply_page_corners(self.id, self.generation); });
            }
        }
    }
}
fn view(url: &str, mut client: Client, style: RuntimeStyle, toolbar: ChromeToolbarType) -> BrowserView {
    if url == START {
        let bg = current_start_bg();
        // The page base stays white: CEF fixes it at creation, and a start
        // tab later shows web pages that rely on the white default. The
        // start page paints its own art; the view colour covers resizes.
        let settings = BrowserSettings { background_color: 0xffff_ffff, ..Default::default() };
        let view = browser_view_create(Some(&mut client), Some(&url.into()), Some(&settings),
            None, None, Some(&mut ViewStyle::new(style, toolbar))).expect("create browser view");
        view.set_background_color(bg);
        view
    } else {
        let settings = BrowserSettings { background_color: 0xffff_ffff, ..Default::default() };
        browser_view_create(Some(&mut client), Some(&url.into()), Some(&settings),
            None, None, Some(&mut ViewStyle::new(style, toolbar))).expect("create browser view")
    }
}

/// Runs a script in the toolbar's page.
fn run_in_toolbar(script: &str) {
    let frame = SHELL.with_borrow(|slot| slot.as_ref()?.chrome.browser()?.main_frame());
    if let Some(frame) = frame { frame.execute_java_script(Some(&script.into()), Some(&CHROME.into()), 0); }
}

fn chrome_view(url: &str, mut client: Client) -> BrowserView {
    // Our toolbar alone may write to the clipboard without focus or a click: it clears copied passwords later.
    // Extension pop-ups come through here too and must not.
    let clipboard = if url == CHROME { cef::State::ENABLED } else { cef::State::DEFAULT };
    // The toolbar starts in its photo's colour, not in slate.
    let base = if url == CHROME { current_start_bg() } else { 0 };
    let settings = BrowserSettings { background_color: base, javascript_access_clipboard: clipboard, ..Default::default() };
    // Requests that belong to no tab (service and shared workers') go to the handler of any context on the same
    // storage that a browser uses: the toolbar's.
    let mut context = request_context_get_global_context().filter(|_| url == CHROME)
        .and_then(|global| request_context_cef_create_context_shared(Some(&mut global.clone()), Some(&mut network_blocker::WorkerRequests::new())));
    let view = browser_view_create(Some(&mut client), Some(&url.into()), Some(&settings),
        None, context.as_mut(), Some(&mut ViewStyle::new(RuntimeStyle::ALLOY, ChromeToolbarType::NONE)))
        .expect("create chrome browser view");
    view.set_background_color(0);
    view
}

#[derive(Clone)]
enum WindowAction { Minimize, ToggleMaximize, Close }

wrap_task! {
    struct PerformWindowAction { window: Window, action: WindowAction }
    impl Task {
        fn execute(&self) {
            if self.window.is_closed() != 0 { return; }
            match self.action {
                WindowAction::Minimize => self.window.minimize(),
                WindowAction::ToggleMaximize if self.window.is_maximized() != 0 => self.window.restore(),
                WindowAction::ToggleMaximize => self.window.maximize(),
                WindowAction::Close => self.window.close(),
            }
        }
    }
}

fn record_visit(browser: &Browser) {
    let tab = browser.identifier();
    let Some(url) = browser.main_frame().map(|frame| CefString::from(&frame.url()).to_string()) else { return };
    let title = TITLES.with_borrow(|titles| titles.get(&tab).cloned());
    if web_url(&url).is_some() { defer(Pending::TabsChanged); }
    // History writes are applied outside any active `SHELL` borrow; see `Pending`.
    defer(Pending::Visit { tab, url, title });
}

const SHORTCUT_ACTIONS: [&str; 18] = [
    "search", "newTab", "newTabAt", "closeTab", "closeLeft", "reopenTab", "cycleNext", "cyclePrev",
    "reload", "history", "downloads", "bookmarks", "sidebar", "find", "reader", "zen", "bookmark", "print",
];

/// Default bindings for every shortcut action (mirrors ui/src/shortcuts.ts).
/// All actions are registered as window accelerators so they work while a
/// page (or ext popup) has focus; the chrome renderer handles them itself
/// only while it is focused (see on_accelerator).
fn default_shortcuts() -> BTreeMap<String, String> {
    [("search", "ctrl+l"), ("newTab", "ctrl+t"), ("newTabAt", "ctrl+alt+t"),
     ("closeTab", "ctrl+w"), ("closeLeft", "ctrl+shift+w"), ("reopenTab", "ctrl+shift+t"),
     ("cycleNext", "ctrl+tab"), ("cyclePrev", "ctrl+shift+tab"), ("reload", "ctrl+r"),
     ("history", "ctrl+h"), ("downloads", "ctrl+j"), ("bookmarks", "ctrl+shift+o"),
     ("sidebar", "ctrl+b"), ("find", "ctrl+f"), ("reader", "ctrl+alt+r"),
     ("zen", "ctrl+alt+z"), ("bookmark", "ctrl+d"), ("print", "ctrl+p")]
        .into_iter().map(|(action, combo)| (action.to_owned(), combo.to_owned())).collect()
}

/// Window accelerator command ids per action. 1/2/3 keep their historical
/// find/reader/search handling in on_accelerator; 4 is Escape (ext popup).
const ACCEL_TABLE: [(i32, &str); 18] = [
    (1, "find"), (2, "reader"), (3, "search"), (10, "newTab"), (11, "newTabAt"),
    (12, "closeTab"), (13, "closeLeft"), (14, "reopenTab"), (15, "cycleNext"),
    (16, "cyclePrev"), (17, "reload"), (18, "history"), (19, "downloads"),
    (20, "bookmarks"), (21, "sidebar"), (22, "zen"), (23, "bookmark"), (24, "print"),
];

/// Fixed Ctrl zoom chords (id, VKEY, shift): 30-32 in (=, +, keypad +),
/// 33-34 out (-, keypad -), 35-36 reset (0, keypad 0).
const ZOOM_ACCELS: [(i32, i32, bool); 7] = [
    (30, 0xBB, false), (31, 0xBB, true), (32, 0x6B, false),
    (33, 0xBD, false), (34, 0x6D, false), (35, 0x30, false), (36, 0x60, false),
];

struct Accelerator { key: i32, shift: bool, ctrl: bool, alt: bool }

/// Parse the canonical `ctrl+alt+r` form. Meta chords are left to the window
/// manager, and a shortcut needs Ctrl or Alt so plain typing stays untouched.
fn accelerator(combo: &str) -> Option<Accelerator> {
    if combo.len() > 64 { return None; }
    let mut parsed = Accelerator { key: 0, shift: false, ctrl: false, alt: false };
    let mut key = None;
    for part in combo.split('+') {
        let value = match part {
            "ctrl" => { parsed.ctrl = true; continue; }
            "alt" => { parsed.alt = true; continue; }
            "shift" => { parsed.shift = true; continue; }
            "tab" => 0x09,
            value if value.len() == 1 && value.chars().all(|c| c.is_ascii_alphanumeric()) =>
                i32::from(value.to_ascii_uppercase().as_bytes()[0]),
            _ => return None,
        };
        if key.replace(value).is_some() { return None; }
    }
    parsed.key = key?;
    (parsed.ctrl || parsed.alt).then_some(parsed)
}

fn valid_bindings(bindings: &BTreeMap<String, String>) -> bool {
    bindings.len() <= SHORTCUT_ACTIONS.len()
        && bindings.iter().all(|(action, combo)|
            SHORTCUT_ACTIONS.contains(&action.as_str()) && accelerator(combo).is_some())
}

struct Shell {
    window: Window,
    chrome: BrowserView,
    chrome_overlay: Option<OverlayController>,
    popover: Option<BrowserView>,
    popover_overlay: Option<OverlayController>,
    /// The overlay's contents: clips the popover view to its card (see place_popover).
    popover_clip: Option<Panel>,
    /// The card's own height when the view is taller (suggestions).
    popover_clip_h: std::cell::Cell<Option<i32>>,
    popover_painted: std::cell::Cell<bool>,
    /// The overlay is visible but below the tabs (`park_popover`).
    popover_low: std::cell::Cell<bool>,
    popover_kind: Option<String>,
    popover_size: (i32, i32),
    /// Rect-key guard for popover overlay bounds: a same-rect set_bounds
    /// still resizes/repaints the surface and presents a cleared frame.
    popover_rect: std::cell::Cell<i64>,
    /// The height last given to the popover's page as its limit; 0: none yet (see layout_views).
    popover_room: std::cell::Cell<i32>,
    /// Generation for corner-sample tasks, bumped on size/kind change so a
    /// stale delayed task cannot show stale-kind geometry.
    popover_gen: std::cell::Cell<u64>,
    popover_sample_pending: std::cell::Cell<bool>,
    popover_shown: std::cell::Cell<bool>,
    /// The card as last on screen when it was hidden for a switch or
    /// reopen: (x, y, w, h in px, RGBA, when). See composite_shows_ghost.
    popover_ghost: RefCell<Option<(i32, i32, i32, i32, Vec<u8>, std::time::Instant)>>,
    /// The popover overlay is on screen (shown, or fading after a close).
    popover_up: std::cell::Cell<bool>,
    /// A PopoverSize report has arrived for the current kind (surface
    /// browser exists and has measured its card); never show before it.
    popover_ready: std::cell::Cell<bool>,
    tab_menu_open: std::cell::Cell<bool>,
    appearance_vars: std::collections::BTreeMap<String, String>,
    /// Whether the current popover overlay controller was created activatable.
    popover_activatable: bool,
    popover_x: Option<i32>,
    popover_w: Option<i32>,
    popover_y: Option<i32>,
    omni_query: String,
    omni_open: bool,
    omni_index: i32,
    ext_popup: Option<BrowserView>,
    ext_popup_overlay: Option<OverlayController>,
    ext_popup_dir: Option<String>,
    ext_unfocused: Option<(String, std::time::Instant)>,
    /// (browser id, overlay, view) for popups whose browser is closing;
    /// destroyed once that browser reports closed (see close_ext_popup).
    retired_ext_popups: Vec<(i32, OverlayController, BrowserView)>,
    /// A hidden view in an extension's process, for the pop-up that may be clicked next.
    ext_warm: Option<(String, OverlayController, BrowserView)>,
    ext_warm_gen: u64,
    ext_popup_x: i32,
    ext_popup_y: Option<i32>,
    /// Last bounds for which ext-popup corner colors were sampled.
    ext_photo: std::cell::Cell<Option<(i32, i32, i32)>>,
    /// Rect-key guard for ext-popup overlay bounds (see popover_rect).
    ext_bounds_key: std::cell::Cell<i64>,
    ext_anchor_right: std::cell::Cell<Option<i32>>,
    ext_opened_at: std::cell::Cell<Option<std::time::Instant>>,
    /// When the popover was last shown: the page-focus close waits until
    /// the popover's own focus request has landed (as ext_opened_at).
    popover_shown_at: std::cell::Cell<Option<std::time::Instant>>,
    /// Opened by itself (a download started): it leaves the keyboard where it
    /// is and goes away after a few seconds unless it is used.
    popover_quiet: std::cell::Cell<bool>,
    /// The tab last given the keyboard by `show_active`.
    focused_for: std::cell::Cell<Option<i32>>,
    ext_had_focus: std::cell::Cell<bool>,
    /// A ResizeExtPopup content report has arrived for the current popup
    /// (its page exists and has measured itself); never show before it.
    ext_shown: std::cell::Cell<bool>,
    /// Taken at the click, for its page once that has loaded.
    ext_early_photo: std::cell::Cell<Option<(i32, i32, i32, String)>>,
    ext_closed_at: std::cell::Cell<Option<std::time::Instant>>,
    /// Its page is starting: sizes it reports are noted, not followed yet.
    ext_loading: std::cell::Cell<bool>,
    ext_reported: std::cell::Cell<Option<(i32, i32)>>,
    /// It opened at the size it had last time (`ext_sizes`, by address without the query).
    ext_size_known: std::cell::Cell<bool>,
    ext_size_key: String,
    ext_sizes: std::collections::HashMap<String, (i32, i32)>,
    /// Generation for ext settle tasks (see SettleExt).
    ext_gen: std::cell::Cell<u64>,
    ext_popup_height: i32,
    ext_popup_width: i32,
    content_panel: Panel,
    content_layout: BoxLayout,
    tabs: Vec<BrowserView>,
    /// Overlay controller per tab (parallel to `tabs`); `None` for
    /// Chrome-style tabs, which stay in the content panel.
    tab_overlays: Vec<Option<OverlayController>>,
    active: usize,
    split_id: Option<i32>,
    /// Browser id shown in the left split half (panel order).
    split_left: Option<i32>,
    private: bool,
    style: RuntimeStyle,
    frameless: bool,
    session_path: Option<PathBuf>,
    saved_session: Option<Session>,
    history: Vec<Visit>,
    bookmarks: Vec<session::Bookmark>,
    downloads_dir: Option<PathBuf>,
    pinned: std::collections::BTreeSet<i32>,
    groups: Vec<session::TabGroup>,
    /// Tab id -> its group's id.
    tab_group: BTreeMap<i32, u32>,
    workspaces: Vec<session::Workspace>,
    /// Workspace of each tab not in the main one (id 0).
    tab_workspace: BTreeMap<i32, u32>,
    /// The workspace on screen: always the active tab's (see `show_active`).
    workspace: std::cell::Cell<u32>,
    mru: Vec<i32>,
    /// Recently closed web tabs: (url, index, pinned).
    closed_tabs: Vec<(String, usize, bool, u32)>,
    /// Tab id -> id of the tab whose link opened it.
    openers: BTreeMap<i32, i32>,
    extensions: Vec<String>,
    pinned_extensions: Vec<String>,
    disabled_extensions: Vec<String>,
    unapproved_extensions: Vec<String>,
    import_result: Option<String>,
    loaded_extensions: std::collections::BTreeSet<String>,
    ext_meta_cache: Vec<(String, extensions::ExtensionMeta)>,
    /// Hash of the state last announced to the toolbar and menus.
    told: std::cell::Cell<u64>,
    /// The session write under way on its own thread; true when it worked.
    saving: Option<std::thread::JoinHandle<bool>>,
    /// The last write failed: `saved_session` is not on disk.
    unsaved: bool,
    import_sources_cache: Option<(std::time::Instant, Vec<ImportSource>)>,
    last_session_write: std::cell::Cell<Option<std::time::Instant>>,
    session_save_scheduled: std::cell::Cell<bool>,
    extensions_dir: Option<PathBuf>,
    shortcuts: BTreeMap<String, String>,
    start_appearance: Option<StartAppearance>,
    favicons: BTreeMap<String, String>,
    start_shortcuts: Vec<session::Bookmark>,
    /// Web-app mode: this process is a dedicated app window (its name is
    /// the window title and the UI hides browser chrome), else None.
    app_name: Option<String>,
    web_apps: Vec<session::WebApp>,
    /// Last web-app install outcome for the UI: (installing|installed|error, text).
    web_app_status: Option<(String, String)>,
    passwords: Vec<session::StoredPassword>,
    /// Origins where the user said "Never for this site".
    never_save: Vec<String>,
    /// A sign-in waiting for the save card's answer: (tab, login, when).
    pending_login: Option<(i32, session::StoredPassword)>,
    /// Where saved passwords go; None until the vault has opened (or in private windows).
    /// A new start tab still painting outside the window, and the tab that stays in view until then.
    arriving: std::cell::Cell<Option<(i32, i32)>>,
    was_maximized: std::cell::Cell<bool>,
    vault: Option<vault::Store>,
    zoom_by_origin: std::collections::BTreeMap<String, i32>,
    site_permissions: std::collections::BTreeMap<String, String>,
    restore_tabs: bool,
    auto_update: bool,
    /// Set when tabs changed this session (save_session keeps the saved
    /// restore basis untouched otherwise, e.g. a racing fresh instance).
    tabs_dirty: std::cell::Cell<bool>,
    chrome_focus: bool,
    /// One-shot startup presentation gate: until the first chrome Resize
    /// (chrome renderer mounted, window mapped), layout_views is a no-op,
    /// so no bounds/visibility guard cell is stamped by pre-show calls
    /// that CEF drops. present() opens the gate and runs the first real
    /// show_active/layout; every later path is unchanged.
    presented: std::cell::Cell<bool>,
    /// Closed tabs whose browser is still shutting down: (id, view, overlay).
    closing_tabs: Vec<(i32, BrowserView, Option<OverlayController>)>,
    /// Browser id of the tab whose page is in HTML fullscreen (video), and
    /// whether the window was already fullscreen before it.
    page_fullscreen: std::cell::Cell<Option<(i32, bool)>>,
    // A cold desktop launch must survive the Chrome view's panel → overlay move.
    startup_link: Option<(BrowserView, String)>,
    /// Last inset/size applied by layout_views; relayout (which replaces the
    /// window layout manager) drops page keyboard focus, so it is only done
    /// when these actually change.
    layout_inset: std::cell::Cell<i32>,
    layout_sidebar: std::cell::Cell<i32>,
    layout_right: std::cell::Cell<bool>,
    /// Last (w,h,maximized) shape applied by shape_main_window.
    shape_key: std::cell::Cell<i64>,
    /// Last visibility applied per tab overlay, aligned with tab_overlays.
    /// set_visible on an activatable overlay is a focus-relevant transition
    /// (showing one steals host focus), so layout_views must only call it
    /// on change — calling it every pass can re-steal activation from the
    /// chrome overlay right after an omnibox click.
    tab_visible: Vec<std::cell::Cell<i32>>,
    /// View-layer visibility per tab (show_active), tracked separately from
    /// overlay visibility: a promoted tab's contents view reports visible
    /// via its overlay while its own flag is still 0, so is_visible() must
    /// not gate the one set_visible(1) that unhides its document.
    tab_view_visible: Vec<std::cell::Cell<i32>>,
    /// Last chrome-overlay rect applied (packed x,y,w,h), so layout_views
    /// does not re-set identical bounds on every fit() — a redundant
    /// set_bounds still resizes/repaints the surface and flashes.
    chrome_rect: std::cell::Cell<i64>,
    /// Same guard per tab overlay, aligned with tab_overlays.
    tab_rects: Vec<std::cell::Cell<i64>>,
    /// Whether each tab view's cleared background is currently the
    /// transparent start-page one (false = opaque white web default),
    /// aligned with tab_overlays; synced to the tab's current URL.
    tab_bg_colours: Vec<std::cell::Cell<u32>>,
}

impl Shell {
    /// Gives the toolbar the keyboard.
    fn focus_chrome(&self) {
        // Even when the view already owns the Views-level focus: CEF can leave
        // the renderer unfocused (document.hasFocus() false, keys dropped)
        // after the window is reactivated or another tab had focus.
        self.chrome.request_focus();
        // The chrome view is an overlay in its own sub-window (see
        // CefOverlayController::GetWindow), which can stay inactive while a
        // tab overlay is up, and then every key is lost.
        if let Some(host) = self.chrome.browser().and_then(|b| b.host()) { host.set_focus(1); }
        if let Some(win) = self.chrome.window() { win.activate(); }
    }

    /// Hands the keyboard back to whichever of toolbar and page had it.
    fn refocus(&self) {
        // Cards hold the keyboard themselves, except suggestions: the address bar keeps it.
        let card = self.popover_shown.get() && !self.popover_quiet.get() && !self.popover_kind.as_deref().is_some_and(passive_popover);
        if self.ext_popup.is_some() || self.window.is_active() == 0 { return; }
        if card {
            // A tab shown again under a dialog took the keyboard from it.
            if let Some(view) = self.popover.as_ref().filter(|_| !self.chrome_focus && self.popover_kind.as_ref().is_some_and(|kind| kind.starts_with("ask:"))) {
                view.request_focus();
                if let Some(host) = view.browser().and_then(|b| b.host()) { host.set_focus(1); }
            }
            return;
        }
        // A sign-in pop-up keeps it.
        let popup = POPUP_ADDRESSES.with(|cell| cell.try_borrow().ok()?.iter().find(|e| e.page.is_some() && View::from(&e.popup).has_focus() != 0).map(|e| e.popup.clone()));
        if let Some(popup) = popup {
            self.drop_page_focus();
            popup.request_focus();
            if let Some(host) = popup.browser().and_then(|b| b.host()) { host.set_focus(1); }
            return;
        }
        // A full page (Settings, History) covers the tab.
        if HEADER_HEIGHT.load(Ordering::Relaxed) >= self.window.size().height { self.focus_chrome(); return; }
        self.give_keyboard(self.chrome_focus);
    }

    /// A page that lost the keyboard can still count as focused, and then asking again
    /// changes nothing: go through the empty panel behind it first (through the
    /// toolbar, the address bar reopened).
    fn drop_page_focus(&self) {
        self.content_panel.set_focusable(1);
        self.content_panel.request_focus();
        self.content_panel.set_focusable(0);
    }

    fn give_keyboard(&self, toolbar: bool) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        if !toolbar { self.drop_page_focus(); }
        if !toolbar && reader_view::take_keyboard(tab.browser().map(|b| b.identifier())) { return; }
        tab.request_focus();
        if let Some(win) = tab.window() { win.activate(); }
        // Through the page on purpose: the toolbar already counts as focused,
        // so asking for it directly changes nothing.
        if toolbar { self.focus_chrome(); }
        // As in `focus_chrome`: re-shown, the view keeps its focus while the page inside has lost it.
        else if let Some(host) = tab.browser().and_then(|b| b.host()) { host.set_focus(1); }
    }

    fn apply_appearance_vars(&self) {
        if self.appearance_vars.is_empty() { return; }
        let mut script = String::new();
        for (k, v) in &self.appearance_vars {
            script.push_str(&format!("document.documentElement.style.setProperty({}, {});",
                serde_json::to_string(k).unwrap_or_default(), serde_json::to_string(v).unwrap_or_default()));
        }
        if let Some(frame) = self.popover_frame() {
            let _ = frame.execute_java_script(Some(&script.as_str().into()), None, 0);
        }
        if let Some(frame) = self.ext_popup.as_ref().and_then(|v| v.browser()).and_then(|b| b.main_frame()) {
            let _ = frame.execute_java_script(Some(&script.as_str().into()), None, 0);
        }
    }


    /// Download a verified CRX3 extension from Chromium's extension update
    /// service off the UI thread, unpack it into profile `extensions`, and
    /// prompt for permissions before enabling.
    fn install_webstore_extension(&mut self, id: &str) -> Option<()> {
        let id = id.trim();
        if id.len() != 32 || !id.bytes().all(|byte| (b'a'..=b'p').contains(&byte)) { return None; }
        let ext_root = self.extensions_dir.clone()?;
        // The store page still owns focus. Let the toolbar open progress on
        // demand, otherwise state polls dismiss the card before it can show.
        extensions::start_webstore_install(
            id.to_owned(),
            ext_root,
            || { post_task(ThreadId::UI, Some(&mut NotifyInstallProgress::new())); },
            |dir| { post_task(ThreadId::UI, Some(&mut RegisterUnpackedExtension::new(dir))); },
        );
        Some(())
    }

    /// Remembers a site's answer. Past the limit an old one goes, in Chromium too:
    /// it would otherwise stay in force with nothing here to show it.
    fn keep_permission(&mut self, key: String, answer: String) {
        self.site_permissions.insert(key.clone(), answer);
        while self.site_permissions.len() > 200 {
            let Some(old) = self.site_permissions.keys().find(|k| **k != key).cloned() else { return };
            self.site_permissions.remove(&old);
            if let (Some((origin, kind)), Some(browser)) = (old.rsplit_once('|'), self.tabs.get(self.active).and_then(|t| t.browser())) {
                content_requests::set_chromium_permission(&browser, origin, kind, None);
            }
        }
    }

    fn chrome_event(&self, name: &str) -> Option<()> {
        let frame = self.chrome.browser()?.main_frame()?;
        let script = format!("dispatchEvent(new Event({}));", serde_json::to_string(&format!("browsella-{name}")).ok()?);
        frame.execute_java_script(Some(&script.as_str().into()), Some(&CHROME.into()), 0);
        Some(())
    }

    fn apply_accelerators(&self) {
        for (command, _) in ACCEL_TABLE {
            self.window.remove_accelerator(command);
        }
        for (command, action) in ACCEL_TABLE {
            let Some(acc) = self.shortcuts.get(action).and_then(|combo| accelerator(combo)) else { continue; };
            self.window.set_accelerator(command, acc.key, acc.shift as i32, acc.ctrl as i32, acc.alt as i32, 1);
        }
        for (command, key, shift) in ZOOM_ACCELS { self.window.set_accelerator(command, key, shift as i32, 1, 0, 1); }
        // Ctrl+1..8: that tab; Ctrl+9: the last tab (as in Chrome).
        for n in 0..9 { self.window.set_accelerator(40 + n, 0x31 + n, 0, 1, 0, 1); }
        // Developer tools: F12 and Ctrl+Shift+I, as in Chrome.
        self.window.set_accelerator(50, 0x7B, 0, 0, 0, 1);
        self.window.set_accelerator(51, 0x49, 1, 1, 0, 1);
        // Save page as: Ctrl+S.
        self.window.set_accelerator(52, 0x53, 0, 1, 0, 1);
    }

    fn dispatch(&mut self, command: Command) -> Option<String> {
        // Outside-click close for the ext popup (see ext_outside_focused).
        // OpenExtensionPopup itself is exempt so the toggle button (focused
        // chrome view at dispatch time) still closes-then-doesn't-reopen.
        if !matches!(command, Command::OpenExtensionPopup { .. }) && self.ext_outside_focused() {
            self.ext_unfocused = self.ext_popup_dir.clone().map(|dir| (dir, std::time::Instant::now()));
            self.close_ext_popup();
        }
        // Ordinary popovers/tab menu: a page click moves focus to a tab
        // view (detected here on the next poll, like the ext popup).
        if self.popover_quiet.get() && self.popover_shown.get() {
            if self.popover.as_ref().is_some_and(|view| View::from(view).has_focus() != 0) { self.popover_quiet.set(false); }
            // The fill offer stays until it's answered or the page moves on.
            else if asks::filling().is_none() && self.popover_shown_at.get().is_some_and(|t| t.elapsed().as_secs() >= 6) { let _ = self.set_popover(None); }
        }
        if !matches!(command, Command::Popover { .. }) && self.popover_shown.get() && !self.popover_quiet.get()
            && self.popover_kind.as_ref().is_some_and(|kind| (!kind.starts_with("ask:") || asks::anchor(kind).is_some()) && !kind.starts_with("tabpreview:")) && self.tab_focused()
            && !self.popover_shown_at.get().is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400)) {
            // A click on the page closes an extension pop-up together with its menu.
            if self.ext_popup.is_some() { self.close_ext_popup(); }
            let _ = self.set_popover(None);
        }
        if self.tab_menu_open.get() && self.tab_focused() {
            self.tab_menu_open.set(false);
            self.chrome_event("close-tab-menu");
        }
        let active = self.tabs.get(self.active)?.browser()?;
        let split = self.split_shown().unwrap_or(-1);
        let left = [asks::ACTIVE_TAB.swap(active.identifier(), Ordering::Relaxed), asks::SPLIT_TAB.swap(split, Ordering::Relaxed)];
        let changed = left != [active.identifier(), split];
        if changed { pip::switched(left); }
        if changed { place_popup_cards(&self.window, false, self.page_fullscreen.get().is_some()); }
        let covered = asks::filling().is_some() && HEADER_HEIGHT.load(Ordering::Relaxed) >= self.window.size().height;
        if covered || asks::tab().is_some_and(|tab| !asks::on_screen(tab)) { let _ = self.set_popover(None); }
        if changed { asks::tab_shown(); }
        // A restored tab still opening has its address nowhere else: Stop and Reload keep it.
        if matches!(command, Command::Reload) && wake_again(&active) { return self.state(); }
        if matches!(command, Command::Stop) { doze(active.identifier()); }
        if matches!(command, Command::Stop | Command::Back | Command::Forward | Command::Reload) { url_arrived(active.identifier()); }
        if matches!(command, Command::Navigate { .. } | Command::Stop | Command::Back | Command::Forward | Command::Reload)
            && self.startup_link.as_ref().and_then(|(tab, _)| tab.browser()).is_some_and(|b| b.identifier() == active.identifier()) {
            self.startup_link = None;
        }
        if matches!(command, Command::Navigate { .. } | Command::Back | Command::Forward) { self.chrome_event("navigated"); }
        let find = |id| self.tabs.iter().position(|t| t.browser().is_some_and(|b| b.identifier() == id));
        match command {
            Command::State => {
                // A finished install/open message is feedback, not state: it
                // otherwise stayed as the button label on every later page.
                thread_local! { static SEEN: RefCell<Option<((String, String), std::time::Instant)>> = const { RefCell::new(None) }; }
                let expired = SEEN.with_borrow_mut(|seen| match &self.web_app_status {
                    Some(status) if status.0 != "installing" => match seen {
                        Some((s, at)) if s == status => at.elapsed().as_secs() >= if status.0 == "warning" { 60 } else { 8 },
                        _ => { *seen = Some((status.clone(), std::time::Instant::now())); false }
                    },
                    _ => { *seen = None; false }
                });
                if expired { self.web_app_status = None; }
            }
            Command::ClearHistory => {
                self.history.clear();
                self.forget_closed_tabs();
                refresh_top_sites(&self.history);
            }
            Command::DeleteHistory { urls } => {
                // As many as the history holds: everything on the page can be ticked.
                if urls.len() > 1000 { return None; }
                self.history.retain(|visit| !urls.contains(&visit.url));
                // Or "Reopen closed tab" brings a deleted page back.
                self.closed_tabs.retain(|tab| !urls.contains(&tab.0));
                self.tabs_dirty.set(true);
                refresh_top_sites(&self.history);
            }
            Command::RetryDownload { url } => {
                let url = url.trim();
                if web_url(url).is_none() || url.len() > 8192 { return None; }
                active.host()?.start_download(Some(&url.into()));
            }
            Command::ImportFromBrowser { source, cookies, passwords } => {
                self.start_import(&source, cookies.unwrap_or(true), passwords.unwrap_or(true))?;
            }
            Command::OpenPage { page } => {
                if !["history", "downloads", "bookmarks", "extensions", "performance"].contains(&page.as_str()) { return None; }
                let _ = self.set_popover(None);
                self.chrome_event(&format!("open-{page}"))?;
            }
            Command::MinimizeWindow | Command::ToggleMaximizeWindow | Command::CloseWindow => {
                if !self.frameless { return None; }
                let action = match command {
                    Command::MinimizeWindow => WindowAction::Minimize,
                    Command::ToggleMaximizeWindow => WindowAction::ToggleMaximize,
                    _ => WindowAction::Close,
                };
                post_task(ThreadId::UI, Some(&mut PerformWindowAction::new(self.window.clone(), action)));
            }
            Command::SetZoom { percent } if (25..=500).contains(&percent) => {
                let level = (f64::from(percent) / 100.0).log(1.2);
                active.host()?.set_zoom_level(level);
                if let Some(frame) = active.main_frame().filter(|f| CefString::from(&f.url()).to_string().starts_with(START)) {
                    apply_start_zoom(&frame, level);
                }
                if !self.private {
                    let url = CefString::from(&active.main_frame()?.url()).to_string();
                    if let Some(origin) = web_url(&url).map(|u| u.origin().ascii_serialization()) {
                        if percent == 100 {
                            self.zoom_by_origin.remove(&origin);
                        } else {
                            self.zoom_by_origin.insert(origin, percent as i32);
                            while self.zoom_by_origin.len() > 100 { self.zoom_by_origin.pop_first(); }
                        }
                    }
                }
            }
            Command::SetZoom { .. } => return None,
            Command::Find { text, direction } if !text.trim().is_empty() && text.len() <= 2048 => {
                if matches!(direction, FindDirection::Initial) {
                    MATCHES.with_borrow_mut(|results| results.remove(&active.identifier()));
                }
                active.host()?.find(Some(&text.as_str().into()),
                    (!matches!(direction, FindDirection::Previous)) as i32, 0,
                    (!matches!(direction, FindDirection::Initial)) as i32);
            }
            Command::Find { .. } => return None,
            Command::SetBlocking { enabled } => {
                network_blocker::set_enabled(enabled).ok()?;
                self.announce_rules();
            }
            Command::SetTabFreezing { minutes } => { tab_freezer::set_minutes(minutes).ok()?; }
            Command::SetPerformanceSaver { enabled } => { tab_freezer::set_saver(enabled).ok()?; if enabled { tab_preview::clear(); } }
            Command::SetFreezeExclusion { site, excluded } => { if !tab_freezer::set_excluded(&site, excluded) { return None; } }
            Command::NewWorkspace { name } => {
                let name: String = name.trim().chars().take(40).collect();
                if name.is_empty() || self.workspaces.len() >= 16 || self.tabs.len() >= 128 { return None; }
                let id = self.workspaces.iter().map(|w| w.id).max().unwrap_or(0) + 1;
                self.workspaces.push(session::Workspace { id, name });
                self.unsaved = true;
                self.switch_workspace(id)?;
            }
            Command::SwitchWorkspace { id } => { self.switch_workspace(id)?; }
            Command::RenameWorkspace { id, name } => {
                let name: String = name.trim().chars().take(40).collect();
                if name.is_empty() { return None; }
                self.workspaces.iter_mut().find(|w| w.id == id)?.name = name;
                self.unsaved = true;
            }
            Command::DeleteWorkspace { id } => {
                let at = self.workspaces.iter().position(|w| w.id == id)?;
                // A split waiting in another workspace must not open around the tab that moves there.
                if self.split_shown().is_none() { self.split_id = None; self.split_left = None; }
                self.workspaces.remove(at);
                let moved: Vec<i32> = self.tab_workspace.iter().filter(|(_, space)| **space == id).map(|(tab, _)| *tab).collect();
                self.tab_workspace.retain(|_, space| *space != id);
                // They can land inside a group of the main workspace.
                for tab in moved { self.regroup_moved(tab); }
                for closed in &mut self.closed_tabs { if closed.3 == id { closed.3 = 0; } }
                self.unsaved = true;
                self.tabs_dirty.set(true);
                self.show_active();
            }
            Command::MoveToWorkspace { tab, workspace } => {
                if workspace != 0 && !self.workspaces.iter().any(|w| w.id == workspace) { return None; }
                let index = find(tab)?;
                if workspace == 0 { self.tab_workspace.remove(&tab); } else { self.tab_workspace.insert(tab, workspace); }
                // Its group stays behind: groups live in one workspace.
                if self.tab_group.remove(&tab).is_some() { self.prune_groups(); }
                self.regroup_moved(tab);
                if self.split_id == Some(tab) || index == self.active { self.split_id = None; self.split_left = None; }
                self.tabs_dirty.set(true);
                // The tab on screen left: stay in this workspace (or follow, when it was the last one here).
                if index == self.active {
                    let here = self.workspace.get();
                    if let Some(i) = (0..self.tabs.len()).find(|&i| self.workspace_at(i) == here) { self.active = i; }
                }
                self.show_active();
            }
            Command::OpenReader => { let _ = self.set_popover(None); reader_view::open(&active)?; }
            Command::PictureInPicture => pip::toggle(&active),
            Command::CaptureTab => tab_preview::capture(&active),
            Command::StopFind => {
                active.host()?.stop_finding(1);
                MATCHES.with_borrow_mut(|results| results.remove(&active.identifier()));
            }
            Command::Stop => {
                active.stop_load();
                if asks::signing_in() && asks::page() == Some(active.identifier()) { let _ = self.set_popover(None); }
            }
            Command::ResolvePermission { id, allow } => self.askers().iter().find_map(|page| content_requests::resolve_permission(page, &id, allow)).map(|()| {
                // The page gets the keyboard back (`GivePermission`): a relayout must not return it to the toolbar.
                self.chrome_focus = false;
            })?,
            Command::ResolveDownload { id, allow } => content_requests::resolve_download(id, allow)?,
            Command::PauseDownload { id } => content_requests::pause_download(id, true)?,
            Command::ResumeDownload { id } => content_requests::pause_download(id, false)?,
            Command::SetDownloadsDir { dir } => {
                let dir = dir.trim();
                if dir.is_empty() {
                    self.downloads_dir = None;
                    content_requests::set_default_dir(None);
                } else {
                    let path = PathBuf::from(dir);
                    if !path.is_absolute() { return None; }
                    std::fs::create_dir_all(&path).ok()?;
                    self.downloads_dir = Some(path.clone());
                    content_requests::set_default_dir(Some(path));
                }
            }
            Command::Back => active.go_back(),
            Command::Forward => active.go_forward(),
            Command::Reload => asks::reload(&active),
            Command::Navigate { input } => {
                content_requests::user_acted(active.identifier());
                if asks::opening_app() { let _ = self.set_popover(None); }
                self.tabs_dirty.set(true);
                if reader_view::open_tab() == Some(active.identifier()) { reader_view::close(); }
                let trimmed = input.trim();
                // Home button: the start page is an internal browsella:// URL
                // that web_url (http/https only) would reject.
                if trimmed == START || trimmed == "browsella://start/" {
                    active.main_frame()?.load_url(Some(&CefString::from(START)));
                    // Start views clear to the artwork average (see view());
                    // a tab created for the web keeps CEF's white default,
                    // which flashes on resizes while showing the start page.
                    let bg = START_BG.load(Ordering::Relaxed);
                    self.tabs[self.active].set_background_color(bg);
                    if let Some(cell) = self.tab_bg_colours.get(self.active) { cell.set(bg); }
                    self.remember_tab(active.identifier());
                } else {
                    let url = web_url(trimmed).or_else(|| local_file_url(trimmed, false))?;
                    typed_url(active.identifier(), url.as_str());
                    if self.arriving.get().is_some_and(|(new, _)| new == active.identifier()) {
                        post_delayed_task(ThreadId::UI, Some(&mut LoadOnArrival::new(active.identifier(), url.into())), 16);
                        return self.state();
                    }
                    active.main_frame()?.load_url(Some(&url.as_str().into()));
                    // Web pages clear to opaque white (CEF default), matching
                    // a normal page background during loads/resizes.
                    self.tabs[self.active].set_background_color(0xffff_ffff);
                    if let Some(cell) = self.tab_bg_colours.get(self.active) { cell.set(0xffff_ffff); }
                    self.remember_tab(active.identifier());
                }
            }
            Command::Resize { height, overlay_height, sidebar_width, sidebar_right, sidebar_sliding } if height >= 20 => {
                let win_h = self.window.size().height;
                let header_h = height.min(win_h).max(36);
                let overlay_h = overlay_height.unwrap_or(header_h).min(win_h).max(header_h);
                let sidebar_w = sidebar_width.unwrap_or(0).clamp(0, 400);
                // The UI re-sends its measured size on most re-renders. Relayout
                // replaces the window layout manager and re-shows the chrome
                // overlay, which drops keyboard focus from the page (clicks and
                // typing in web content "unfocus" moments later). Only relayout
                // when the measured geometry actually changed.
                // CHROME_HEIGHT is deliberately excluded: the chrome overlay
                // is always full-height now, so an overlayHeight-only change
                // (sidebar unmount at close-end) must not fire a layout pass.
                let changed = HEADER_HEIGHT.load(Ordering::Relaxed) != header_h
                    || SIDEBAR_WIDTH.load(Ordering::Relaxed) != sidebar_w
                    || SIDEBAR_RIGHT.load(Ordering::Relaxed) != sidebar_right.unwrap_or(false);
                let sliding = sidebar_sliding.unwrap_or(false);
                let changed = SIDEBAR_SLIDING.swap(sliding, Ordering::Relaxed) != sliding || changed;
                SIDEBAR_RIGHT.store(sidebar_right.unwrap_or(false), Ordering::Relaxed);
                HEADER_HEIGHT.store(header_h, Ordering::Relaxed);
                CHROME_HEIGHT.store(overlay_h, Ordering::Relaxed);
                SIDEBAR_WIDTH.store(sidebar_w, Ordering::Relaxed);
                // Remember the collapsed toolbar bottom for popup anchoring;
                // full-height pages (header_h == win_h) and zen (38 at scale 1)
                // must not overwrite it.
                if f64::from(header_h) >= 60.0 * self.ui_scale() && header_h < win_h { TOOLBAR_BOTTOM.store(header_h, Ordering::Relaxed); }
                // Startup presentation: the first chrome Resize proves the
                // chrome renderer is mounted and the window mapped (the
                // state in which tab view bounds/visibility actually take).
                // Present from a posted task, outside this dispatch borrow.
                // In web-app mode the UI flips from browser chrome to the
                // slim app bar once its first state poll lands; present only
                // on a slim-bar Resize so the first layout already uses the
                // final inset (a post-present inset relayout loses the tab).
                if !self.presented.get() && (self.app_name.is_none() || height <= 64) { let _ = post_task(ThreadId::UI, Some(&mut PresentNow::new())); }
                if changed { self.layout_views(); }
                // fit() floods these on every render; skip the full state
                // build (and session save) — the bridge ignores "{}" replies.
                // Tab-mutation replies behind this flood were delayed ~1s.
                return Some("{}".into());
            }
            Command::Resize { .. } => return None,
            // Only an answer closes an open card: a menu it replaced reports its own close late.
            Command::Popover { kind: None } if asks::kind().is_some() => {}
            // A tab's hover card never replaces a question or an extension's pop-up.
            Command::Popover { kind: Some(kind) } if kind.starts_with("tabpreview:") && (asks::kind().is_some() || self.ext_popup.is_some()) => {}
            Command::Popover { kind: Some(kind) } if kind == "suggestions" && asks::just_opened() => {}
            Command::Popover { kind } => { self.set_popover(kind)?; }
            Command::Answer { id, ok, text, item, secret } => {
                asks::answer(id, ok.then_some(asks::Answer { text, item, secret }))?;
                // A waiting dialog (the other split half) took its place: closing now would cancel it.
                if asks::kind().is_none() { let _ = self.set_popover(None); }
            }
            Command::PopoverPainted => { if self.popover_shown.get() { self.uncover_popover(); } }
            Command::PopoverSize { width, height, scale: page_scale, clip } => {
                // The card's edges arrive in device pixels. CEF sizes a view
                // to round(DIP * scale) pixels: take the largest DIP size that
                // stays on the card, so its rim is neither cut nor followed by
                // a strip of view background.
                // Wayland: CEF's display says 1 under fractional scaling; the card's own pixel ratio is right.
                let page_scale = page_scale.filter(|s| window_shape::wayland() && s.is_finite() && *s >= 0.5);
                if let Some(s) = page_scale { window_shape::set_display_scale(s); }
                let scale = page_scale.unwrap_or_else(|| self.window.display().map_or(1.0, |d| d.device_scale_factor() as f64)).max(0.5);
                let to_dip = |px: i32| popover_dip(px, scale);
                let (width, height) = (to_dip(width), to_dip(height));
                let window = self.window.size();
                let size = (width.clamp(160, window.width.max(160)), height.clamp(48, window.height.max(48)));
                let clip = clip.map(|clip| to_dip(clip).clamp(1, size.1));
                if self.popover_clip_h.replace(clip) != clip { self.place_popover(); }
                let changed = size != self.popover_size;
                self.popover_size = size;
                self.popover_ready.set(true);
                if changed {
                    // Not shown yet: invalidate any pending first-show sample
                    // (the tail below re-posts at the new size). While shown,
                    // layout_views debounces the move (see ResamplePopover)
                    // instead of hiding on every report.
                    if !self.popover_shown.get() {
                        self.popover_gen.set(self.popover_gen.get() + 1);
                        self.popover_sample_pending.set(false);
                    }
                    self.layout_views();
                }
                // Sample+show from a delayed task (see SamplePopoverCorners):
                // sampling synchronously here reads the stale composite.
                // Dedupe duplicate reports (mount reports twice): only post
                // when no task is pending and the popover isn't shown yet.
                if self.popover_kind.is_some() && !self.popover_sample_pending.get() && !self.popover_shown.get() {
                    if !self.popover_low.get() { self.hide_popover_overlay(); }
                    self.popover_sample_pending.set(true);
                    // The wait is for a card hidden just now, maybe still in the composite (X11 reads it). Otherwise none.
                    let recent = self.popover_ghost.borrow().as_ref().is_some_and(|ghost| ghost.5.elapsed().as_millis() < 100);
                    let wait = if recent && !window_shape::wayland() { 30 } else { 0 };
                    post_delayed_task(ThreadId::UI, Some(&mut SamplePopoverCorners::new(self.popover_gen.get(), 0)), wait);
                }
            }
            Command::PopoverGone => {
                // An old exit animation can finish after another menu opens.
                // Only a closed menu can acknowledge its own unmount.
                if self.popover_kind.is_some() { return Some("{}".into()); }
                // Not its page's first load, parked below the tabs.
                if !self.popover_low.get() || self.popover_shown.get() { self.hide_popover_overlay(); }
                self.popover_up.set(false);
                self.popover_shown.set(false);
                self.popover_sample_pending.set(false);
                self.popover_ready.set(false);
                self.popover_gen.set(self.popover_gen.get() + 1);
            }
            Command::TabMenu { open } => { self.tab_menu_open.set(open); }
            Command::SetAppearanceVars { vars } => {
                let ok_key = |k: &str| (k.starts_with("--k-") || k.starts_with("--r-") || k.starts_with("--sp-")
                    || k.starts_with("--dur") || k.starts_with("--ease-")
                    || ["--ui-scale", "--tab-radius", "--btn-radius", "--sidebar-w", "--omnibox-h", "--radius-scale",
                        "--space-scale", "--density-scale", "--anim-scale",
                        "--accent", "--accent-soft", "--focus-edge", "--caret"].contains(&k)) && k.len() <= 40;
                let ok_val = |v: &str| !v.is_empty() && v.len() <= 80 && !v.bytes().any(|b| b";{}<>".contains(&b));
                self.appearance_vars = vars.into_iter().filter(|(k, v)| ok_key(k) && ok_val(v)).collect();
                self.apply_appearance_vars();
                layout::corner_look_changed();
                schedule_page_corners(active.identifier());
            }
            Command::PopoverPlace { x, width, y } => {
                // Sent per keystroke: skip the layout pass when nothing moved.
                if self.popover_x != Some(x) || self.popover_w != Some(width) || self.popover_y != y {
                    self.popover_x = Some(x);
                    self.popover_w = Some(width);
                    self.popover_y = y;
                    self.layout_views();
                }
            }
            Command::OmniQuery { query, open, index } => {
                self.omni_query = query;
                self.omni_open = open;
                self.omni_index = index;
                // The suggestions card polls state every 250ms: without a nudge
                // it trailed the typing and its rows jumped (the flicker).
                self.popover_event("omni");
            }
            Command::SuggestionRun { index } => {
                if let Some(frame) = self.chrome.browser().and_then(|browser| browser.main_frame()) {
                    let script = format!("dispatchEvent(new CustomEvent('browsella-suggestion-run', {{detail: {index}}}));");
                    let _ = frame.execute_java_script(Some(&script.as_str().into()), Some(&CHROME.into()), 0);
                }
            }
            Command::FocusFind => {
                // Find is itself a card: Ctrl+F while it is open must not close it first.
                if self.popover_kind.as_deref() != Some("find") { let _ = self.set_popover(None); }
                self.chrome_event("find")?;
            }
            Command::ToggleSidebar => { let _ = self.set_popover(None); self.chrome_event("sidebar")?; }
            Command::ChromeFocus { owned } => {
                let rising = owned && !self.chrome_focus;
                self.chrome_focus = owned;
                // Not on every pointerdown in an omnibox that already has the keys.
                if rising || (owned && self.chrome.window().is_some_and(|w| w.is_active() == 0)) { self.focus_chrome(); self.refocus(); }
                else if owned { self.chrome.request_focus(); }
            }
            Command::DefaultBrowser { .. } => return None, // async in Queries
            Command::OpenSettings { section } => {
                let _ = self.set_popover(None);
                let event = match section.as_deref() {
                    Some("extensions") => "settings-extensions",
                    Some("shortcuts") => "settings-shortcuts",
                    _ => "settings",
                };
                self.chrome_event(event)?;
            }
            Command::InstallWebStoreExtension { id } => {
                self.install_webstore_extension(&id)?;
            }
            Command::FocusPage { id } => {
                if id != active.identifier() { return self.state(); }
                self.chrome_focus = false;
                return self.dispatch(Command::Activate { id });
            }
            Command::Activate { id } => {
                // Also the tab on screen (`FocusPage`): its page gets the keyboard.
                let same = find(id)? == self.active;
                self.go_to(find(id)?); self.tabs_dirty.set(true); self.remember_tab(id); self.show_active();
                if same && !self.chrome_focus && self.window.is_active() != 0 && HEADER_HEIGHT.load(Ordering::Relaxed) < self.window.size().height { self.refocus(); }
            }
            Command::Close { id } => {
                leave::close_tab(&self.tabs[find(id)?].browser()?);
            }
            Command::CloseLeft => {
                // Pinned tabs sit first (as the UI draws them) and are kept.
                for (i, tab) in self.tabs.iter().enumerate().take(self.active) {
                    if self.workspace_at(i) != self.workspace.get() { continue; }
                    if let Some(browser) = tab.browser().filter(|b| !self.pinned.contains(&b.identifier())) { leave::close_tab(&browser); }
                }
            }
            Command::Cycle { direction } => {
                if self.tabs.len() < 2 { return None; }
                let active_id = self.tabs[self.active].browser()?.identifier();
                let mut mru: Vec<i32> = self.mru.clone();
                mru.retain(|id| self.tabs.iter().any(|t| t.browser().map(|b| b.identifier() == *id).unwrap_or(false)));
                for tab in self.tabs.iter() {
                    if let Some(browser) = tab.browser() {
                        let id = browser.identifier();
                        if !mru.contains(&id) { mru.push(id); }
                    }
                }
                // Only the workspace on screen.
                let here = self.workspace.get();
                mru.retain(|id| self.tab_workspace.get(id).copied().unwrap_or(0) == here);
                if mru.len() < 2 { return None; }
                let index = mru.iter().position(|id| *id == active_id).unwrap_or(0);
                let len = mru.len();
                let next_index = match direction.as_str() {
                    "next" => (index + 1) % len,
                    "prev" => (index + len - 1) % len,
                    _ => return None,
                };
                let next_id = mru[next_index];
                self.go_to(find(next_id)?);
                self.tabs_dirty.set(true);
                self.show_active();
            }
            Command::Pin { id, pinned } => {
                if find(id).is_none() { return None; }
                self.remember_tab(id);
                if pinned { self.set_group(id, None); self.pinned.insert(id); } else { self.pinned.remove(&id); }
                // Keep the shell's order the drawn one: pinned tabs first.
                let from = find_after(&self.tabs, id)?;
                let to = if pinned { self.pinned_count() - 1 } else { self.pinned_count() };
                self.move_tab(from, to.min(self.tabs.len() - 1));
                self.tabs_dirty.set(true);
            }
            Command::SetShortcuts { bindings } if valid_bindings(&bindings) => {
                let mut merged = default_shortcuts();
                merged.extend(bindings);
                self.shortcuts = merged;
                self.apply_accelerators();
            }
            Command::SetShortcuts { .. } => return None,
            Command::ToggleBookmark { url, title } => {
                let parsed = web_url(url.trim())?;
                let canonical = parsed.as_str().to_owned();
                if canonical.len() > 8192 { return None; }
                if let Some(pos) = self.bookmarks.iter().position(|b| b.url == canonical) {
                    self.bookmarks.remove(pos);
                } else {
                    if self.bookmarks.len() >= 5000 { return None; }
                    let label: String = title.as_deref().unwrap_or("").trim().chars().take(200).collect();
                    let label = if label.is_empty() {
                        parsed.host_str().unwrap_or(&canonical).to_owned()
                    } else {
                        label
                    };
                    self.bookmarks.push(session::Bookmark { url: canonical, title: label, ..Default::default() });
                }
            }
            Command::RemoveBookmark { url } => {
                let target = url.trim();
                self.bookmarks.retain(|b| b.url != target);
            }
            Command::EditBookmark { url, title, folder } => {
                let clean = |text: &str, max: usize| -> String { text.trim().chars().filter(|c| !c.is_control()).take(max).collect() };
                let bookmark = self.bookmarks.iter_mut().find(|b| b.url == url)?;
                if let Some(title) = title.map(|t| clean(&t, 200)).filter(|t| !t.is_empty()) { bookmark.title = title; }
                if let Some(folder) = folder { bookmark.folder = clean(&folder, 60); }
            }
            Command::MoveBookmark { url, by } => {
                let at = self.bookmarks.iter().position(|b| b.url == url)?;
                let folder = self.bookmarks[at].folder.clone();
                let same = |b: &session::Bookmark| b.folder == folder;
                let to = match by {
                    -1 => self.bookmarks[..at].iter().rposition(same)?,
                    1 => at + 1 + self.bookmarks[at + 1..].iter().position(same)?,
                    _ => return None,
                };
                self.bookmarks.swap(at, to);
            }
            Command::ReopenClosedTab => {
                if self.tabs.len() >= 128 { return None; }
                let (url, index, pinned, space) = self.closed_tabs.pop()?;
                // Back in the workspace it was closed in, if that still exists.
                if space == 0 || self.workspaces.iter().any(|w| w.id == space) { self.workspace.set(space); }
                let pins = self.pinned_count();
                let index = if pinned { index.min(pins) } else { index.clamp(pins, self.tabs.len()) };
                let tab = view(&url, ContentClient::new(), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                tab.set_visible(0);
                let overlay = self.adopt_tab(&tab, false);
                self.tabs.insert(index, tab);
                self.tab_overlays.insert(index, overlay);
                self.tab_visible.insert(index, std::cell::Cell::new(-1));
                self.tab_view_visible.insert(index, std::cell::Cell::new(-1));
                self.tab_rects.insert(index, std::cell::Cell::new(-1));
                self.tab_bg_colours.insert(index, std::cell::Cell::new(if url == START { current_start_bg() } else { 0xff444d59 }));
                self.active = index;
                if let Some(browser) = self.tabs[self.active].browser() {
                    if pinned { self.pinned.insert(browser.identifier()); } else { self.regroup_moved(browser.identifier()); }
                    self.remember_tab(browser.identifier());
                }
                self.tabs_dirty.set(true);
                self.show_active();
            }
            Command::MoveTab { id, to } => {
                let from = find(id)?;
                // Pinned tabs stay first.
                let pins = self.pinned_count();
                let to = if self.pinned.contains(&id) { to.min(pins - 1) } else { to.clamp(pins, self.tabs.len() - 1) };
                self.move_tab(from, to);
                self.regroup_moved(id);
            }
            Command::CloseActive => {
                let id = self.tabs.get(self.active)?.browser()?.identifier();
                if !self.pinned.contains(&id) { leave::close_tab(&self.tabs[self.active].browser()?); return self.state(); }
                // Pinned tabs are kept: go to the first other tab instead.
                let next = (0..self.tabs.len()).find(|&i| self.workspace_at(i) == self.workspace.get() && self.tabs[i].browser().is_some_and(|b| !self.pinned.contains(&b.identifier())));
                match next { Some(index) => { self.go_to(index); self.tabs_dirty.set(true); self.show_active(); } None => { self.dispatch(Command::NewTab); } }
            }
            Command::NewGroup { id } => { find(id)?; self.new_group(id)?; }
            Command::SetGroup { id, group } => { find(id)?; self.set_group(id, group); }
            Command::UpdateGroup { group, name, color, collapsed } => { self.update_group(group, name, color, collapsed)?; }
            Command::Ungroup { group } => self.ungroup(group),
            Command::CloseGroup { group } => {
                let members: Vec<Browser> = self.tabs.iter().filter_map(|t| t.browser())
                    .filter(|b| self.tab_group.get(&b.identifier()) == Some(&group)).collect();
                for browser in members { leave::close_tab(&browser); }
            }
            Command::MoveGroup { group, to } => self.move_group(group, to),
            Command::DuplicateTab { id } => {
                let index = find(id)?;
                if self.tabs.len() >= 128 { return None; }
                let url = tab_url(&self.tabs[index].browser()?)?;
                let target = if web_url(&url).is_some() { url.as_str() } else { START };
                let insert_at = (index + 1).min(self.tabs.len()).max(self.pinned_count());
                let tab = view(target, ContentClient::new(), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                tab.set_visible(0);
                let overlay = self.adopt_tab(&tab, false);
                self.tabs.insert(insert_at, tab);
                self.tab_overlays.insert(insert_at, overlay);
                self.tab_visible.insert(insert_at, std::cell::Cell::new(-1));
                self.tab_view_visible.insert(insert_at, std::cell::Cell::new(-1));
                self.tab_rects.insert(insert_at, std::cell::Cell::new(-1));
                self.tab_bg_colours.insert(insert_at, std::cell::Cell::new(if target == START { current_start_bg() } else { 0xff444d59 }));
                self.active = insert_at;
                if let Some(browser) = self.tabs[self.active].browser() {
                    self.remember_tab(browser.identifier());
                    if let Some(group) = self.tab_group.get(&id).copied() { self.tab_group.insert(browser.identifier(), group); }
                }
                self.show_active();
            }
            Command::CloseOthers { id } => {
                let here = self.workspace_at(find(id)?);
                for (i, browser) in self.tabs.iter().enumerate().filter_map(|(i, tab)| Some((i, tab.browser()?))) {
                    if self.workspace_at(i) != here { continue; }
                    if browser.identifier() != id && !self.pinned.contains(&browser.identifier()) { leave::close_tab(&browser); }
                }
            }
            Command::SetMuted { id, muted } => {
                let index = find(id)?;
                self.tabs[index].browser()?.host()?.set_audio_muted(muted as i32);
            }
            Command::EndTab { id } => {
                let index = find(id)?;
                let host = self.tabs[index].browser()?.host()?;
                host.execute_dev_tools_method(0, Some(&"Page.crash".into()), None);
            }
            Command::Print => {
                let _ = self.set_popover(None);
                active.host()?.print();
            }
            Command::SavePage | Command::Screenshot => {
                let _ = self.set_popover(None);
                let kind = if matches!(command, Command::SavePage) { page_save::Kind::Page } else { page_save::Kind::Screenshot };
                page_save::save(&active, kind)?;
            }
            Command::DevTools => {
                let _ = self.set_popover(None);
                devtools_dock::toggle_later(&active);
            }
            Command::OpenDownload { id } => {
                content_requests::open_download(id, false)?;
            }
            Command::RevealDownload { id } => {
                content_requests::open_download(id, true)?;
            }
            Command::ClearDownloads => {
                content_requests::clear_downloads();
            }
            Command::SetBlockingAllowed { allowed, site } => {
                let site = match site { Some(site) => site, None => {
                    let url = CefString::from(&self.tabs.get(self.active)?.browser()?.main_frame()?.url()).to_string();
                    url::Url::parse(&url).ok()?.host_str()?.to_owned()
                } };
                network_blocker::set_allowed(&site, allowed).ok()?;
                self.announce_rules();
                if let Some(browser) = self.tabs.get(self.active).and_then(|t| t.browser()) { asks::reload(&browser); }
            }
            Command::SetCustomFilters { text } => { network_blocker::set_custom_filters(&text).ok()?; self.announce_rules(); }
            Command::SetAskWhereToSave { enabled } => { content_requests::set_ask_where(enabled).ok()?; }
            Command::AddExtension { dir } => {
                let path = PathBuf::from(dir.trim());
                if !path.is_absolute() || !path.join("manifest.json").is_file() { return None; }
                let canonical = path.canonicalize().ok()?;
                let final_dir = if let Some(ext_root) = &self.extensions_dir {
                    if canonical.starts_with(ext_root) {
                        canonical
                    } else {
                        let name = canonical.file_name()?.to_string_lossy().into_owned();
                        let original_dest = ext_root.join(&name);
                        let original_canonical = original_dest.canonicalize().unwrap_or_else(|_| original_dest.clone());
                        let original_str = original_canonical.to_string_lossy().into_owned();
                        if original_dest.exists()
                            && self.extensions.iter().any(|dir| dir == &original_str || PathBuf::from(dir) == original_dest) {
                            original_canonical
                        } else if original_dest.exists() {
                            // Never overwrite an unrelated extension in the profile: copy
                            // this source to a fresh sibling directory instead. A prior
                            // failed add may already name `original_dest`, hence not
                            // checking `extensions` here.
                            let mut dest = original_dest.clone();
                            let mut suffix = 1;
                            while dest.exists() {
                                dest = ext_root.join(format!("{name}-{suffix}"));
                                suffix += 1;
                            }
                            copy_dir_all(&canonical, &dest).ok()?;
                            dest.canonicalize().ok().unwrap_or(dest)
                        } else {
                            let dest = original_dest;
                            copy_dir_all(&canonical, &dest).ok()?;
                            dest.canonicalize().ok().unwrap_or(dest)
                        }
                    }
                } else {
                    canonical
                };
                let final_str = final_dir.to_string_lossy().into_owned();
                if self.extensions.len() >= 64 { return None; }
                if !self.extensions.contains(&final_str) {
                    self.extensions.push(final_str);
                }
            }
            Command::RemoveExtension { dir } => {
                let target = dir.trim();
                // Its folder is deleted below: only ever one from the list, never a path made up of "..".
                if !self.extensions.iter().any(|d| d == target) { return None; }
                self.extensions.retain(|d| d != target);
                self.pinned_extensions.retain(|d| d != target);
                self.disabled_extensions.retain(|d| d != target);
                self.unapproved_extensions.retain(|d| d != target);
                if self.ext_popup_dir.as_deref() == Some(target) { self.close_ext_popup(); }
                if let Some(ext_root) = &self.extensions_dir {
                    let target_path = PathBuf::from(target);
                    if target_path.starts_with(ext_root) && target_path != *ext_root {
                        let _ = std::fs::remove_dir_all(&target_path);
                    }
                }
            }
            Command::SetExtensionEnabled { dir, enabled } => {
                let target = dir.trim().to_owned();
                if !self.extensions.contains(&target) { return None; }
                if enabled {
                    // A dismissed Web Store install was never approved at a
                    // permissions stage; enabling it here would load it
                    // without that review. Reinstall (and approve) or remove.
                    if self.unapproved_extensions.contains(&target) { return None; }
                    self.disabled_extensions.retain(|d| d != &target);
                } else {
                    if !self.disabled_extensions.contains(&target) {
                        self.disabled_extensions.push(target.clone());
                    }
                    if self.ext_popup_dir.as_deref() == Some(target.as_str()) { self.close_ext_popup(); }
                }
            }
            Command::OpenExtensionOptions { dir } => {
                let target = dir.trim();
                if self.disabled_extensions.iter().any(|d| d == target) || self.unapproved_extensions.iter().any(|d| d == target) || !self.loaded_extensions.contains(target) {
                    return None;
                }
                let meta = extensions::read_extension_meta(target);
                let options = meta.options?;
                let url = format!("chrome-extension://{}/{}", meta.id, options);
                if self.tabs.len() >= 128 { return None; }
                let index = (self.active + 1).max(self.pinned_count()).min(self.tabs.len());
                let tab = view(&url, ContentClient::new(), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                tab.set_visible(0);
                let overlay = self.adopt_tab(&tab, false);
                self.tabs.insert(index, tab);
                self.tab_overlays.insert(index, overlay);
                self.tab_visible.insert(index, std::cell::Cell::new(-1));
                self.tab_view_visible.insert(index, std::cell::Cell::new(-1));
                self.tab_rects.insert(index, std::cell::Cell::new(-1));
                self.tab_bg_colours.insert(index, std::cell::Cell::new(if url == START { current_start_bg() } else { 0xff444d59 }));
                self.active = index;
                if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); self.regroup_moved(browser.identifier()); }
                self.close_ext_popup();
                let _ = self.set_popover(None);
                self.show_active();
            }
            Command::OpenExtensionPopup { dir, x, y } => {
                self.open_ext_popup(dir.trim(), x, y)?;
            }
            Command::WarmExtensionPopup { dir } => {
                self.warm_ext_popup(dir.trim())?;
            }
            Command::CloseExtensionPopup => {
                self.close_ext_popup();
            }
            Command::CancelExtensionInstall => {
                extensions::cancel_install();
                self.popover_event("extension-progress");
                let _ = self.chrome_event("extension-progress");
            }
            Command::DismissExtensionInstall => {
                extensions::clear_install();
                self.popover_event("extension-progress");
                let _ = self.chrome_event("extension-progress");
            }
            Command::ApproveExtensionInstall { dir, restart } => {
                let target = dir.trim().to_owned();
                // Only the pending install, at its permissions stage and for
                // its own directory, may be approved. Previously any path
                // given here was silently removed from the disabled list,
                // enabling unreviewed extensions.
                let pending = extensions::current_install()
                    .filter(|p| p.stage == "permissions" && p.dir.as_deref() == Some(target.as_str()));
                if pending.is_some() && self.extensions.contains(&target) {
                    self.disabled_extensions.retain(|d| d != &target);
                    self.unapproved_extensions.retain(|d| d != &target);
                    extensions::mark_install_done();
                    self.popover_event("extension-progress");
                    let _ = self.chrome_event("extension-progress");
                    if restart == Some(true) {
                        if let Some(reply) = self.dispatch(Command::Restart) { return Some(reply); }
                    }
                }
            }
            Command::Restart => {
                if !leave::window_may_close(&self.tabs, leave::Closing::Restart) { return Some(r#"{"ok":true}"#.into()); }
                self.save_session(true);
                if self.session_path.is_none() { leave::stay(); return None; }
                // The running AppImage's mount disappears on exit. Start the
                // replacement from the stable package on disk.
                let exe = std::env::var_os("APPIMAGE").map(PathBuf::from)
                    .filter(|path| path.is_absolute() && path.is_file())
                    .or_else(|| std::env::current_exe().ok())?;
                let mut cmd = crate::command(exe);
                // A platform forced on the command line stays; otherwise the new process follows the setting
                // (this is how "Use native Wayland" applies), and a failed Wayland start gets another try.
                if let Some(platform) = window_shape::platform_arg().filter(|_| !window_shape::wayland_failed()) { cmd.arg(platform); }
                cmd.arg(format!("--browsella-relaunch-wait={}", std::process::id()));
                for arg in std::env::args().skip(1) {
                    if arg.starts_with("--user-data-dir=") || arg.starts_with("--remote-debugging-port=")
                        || arg == "--incognito" || arg == "--browsella-decorated"
                        || arg.starts_with("--browsella-style=") || arg == "--browsella-native-toolbar" {
                        cmd.arg(arg);
                    }
                }
                cmd.stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                if cmd.spawn().is_err() { leave::stay(); return None; }
                post_task(ThreadId::UI, Some(&mut PerformWindowAction::new(self.window.clone(), WindowAction::Close)));
                return Some(r#"{"ok":true}"#.into());
            }
            Command::OpenExtensionsDir => {
                let dir = self.extensions_dir.as_ref()?;
                let _ = std::fs::create_dir_all(dir);
                if !spawn_detached(crate::command("xdg-open").arg(dir)) { return None; }
            }
            Command::PinExtension { dir, pinned } => {
                let target = dir.trim().to_owned();
                if !self.extensions.contains(&target) { return None; }
                if pinned {
                    if !self.pinned_extensions.contains(&target) {
                        self.pinned_extensions.push(target);
                    }
                } else {
                    self.pinned_extensions.retain(|d| d != &target);
                }
            }
            Command::SplitView { id } => {
                let active_id = active.identifier();
                if let Some(target_id) = id {
                    if target_id == active_id || find(target_id).is_none() { return None; }
                    self.split_id = if self.split_id == Some(target_id) { None } else { Some(target_id) };
                } else if self.split_shown().is_some() {
                    self.split_id = None;
                } else if let Some(partner_idx) = {
                    // The next tab of this workspace, or the one before.
                    let here = |i: &usize| self.workspace_at(*i) == self.workspace.get();
                    (self.active + 1..self.tabs.len()).find(here).or_else(|| (0..self.active).rev().find(here))
                } {
                    self.split_id = self.tabs[partner_idx].browser().map(|b| b.identifier());
                } else {
                    let tab = view(START, ContentClient::new(), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                    tab.set_visible(0);
                    let overlay = self.adopt_tab(&tab, false);
                    let partner_id = tab.browser()?.identifier();
                    self.tabs.push(tab);
                    self.tab_overlays.push(overlay);
                    self.tab_visible.push(std::cell::Cell::new(-1));
                    self.tab_view_visible.push(std::cell::Cell::new(-1));
                    self.tab_rects.push(std::cell::Cell::new(-1));
                    self.tab_bg_colours.push(std::cell::Cell::new(current_start_bg()));
                    self.split_id = Some(partner_id);
                    self.split_left = Some(active_id);
                }
                if self.split_id.is_none() { self.split_left = None; }
                self.show_active();
            }
            Command::SwapSplit => {
                let partner_id = self.split_shown()?;
                let partner_idx = find(partner_id)?;
                let active_id = active.identifier();
                if partner_idx == self.active { return None; }
                // Tabs are overlays, not panel children: the visual swap is
                // purely split_left/active feeding layout geometry below.
                self.active = partner_idx;
                self.tabs_dirty.set(true);
                self.split_id = Some(active_id);
                self.split_left = Some(partner_id);
                self.show_active();
            }
            Command::SetSitePermission { kind, decision } => {
                if content_requests::permission_setting(&kind).is_none() { return None; }
                if !matches!(decision.as_deref(), None | Some("allow") | Some("deny")) { return None; }
                let url = CefString::from(&active.main_frame()?.url()).to_string();
                let origin = web_url(&url)?.origin().ascii_serialization();
                let key = format!("{origin}|{kind}");
                content_requests::set_chromium_permission(&active, &origin, &kind, decision.as_deref().map(|value| value == "allow"));
                if kind == "sound" {
                    for browser in self.tabs.iter().filter_map(|tab| tab.browser()) {
                        let here = browser.main_frame().and_then(|frame| web_url(&CefString::from(&frame.url()).to_string()));
                        if here.is_some_and(|url| url.origin().ascii_serialization() == origin) { content_requests::apply_sound(&browser, decision.as_deref() == Some("deny")); }
                    }
                }
                match decision {
                    Some(value) => self.keep_permission(key, value),
                    None => { self.site_permissions.remove(&key); }
                }
                self.save_session(false);
            }
            Command::SetRestoreTabs { enabled } => {
                self.restore_tabs = enabled;
                self.save_session(true);
            }
            Command::SetAutoUpdate { enabled } => {
                self.auto_update = enabled;
                self.save_session(true);
                if enabled && !self.private && APP_IDENTITY.get().is_none() { updater::spawn(); }
            }
            Command::SetNativeWayland { enabled } => { window_shape::choose_native_wayland(enabled)?; }
            Command::Lists => return Some(self.lists()),
            Command::SetPasswordManager { enabled } => { self.set_password_manager(enabled)?; }
            Command::ReopenVault { fresh } => {
                if !matches!(self.vault, Some(vault::Store::SessionOnly { .. })) { return None; }
                vault::reopen(self.session_path.as_ref()?.parent()?.to_path_buf(), fresh);
                return Some(self.password_list());
            }
            Command::ClearCopiedPassword => clipboard::clear_later(),
            Command::GetPasswords => return Some(self.password_list()),
            Command::RevealPassword { origin, username } => return self.reveal_password(&origin, &username),
            Command::TabPreview { id } => return Some(serde_json::json!({"image": tab_preview::picture(id)}).to_string()),
            Command::GetPerformance => {
                let tabs: Vec<_> = self.tabs.iter().filter_map(|t| t.browser()).map(|b| (b.identifier(), b.clone(), tab_freezer::is_frozen(b.identifier()))).collect();
                return Some(perf::reading(&tabs).to_string());
            }
            Command::EditPassword { origin, username, new_username, password } => {
                self.edit_password(&origin, &username, new_username, password)?;
                return Some(self.password_list());
            }
            Command::DeletePassword { origin, username } => { self.delete_password(&origin, &username)?; return Some(self.password_list()); }
            Command::AddPassword { site, username, password } => { self.add_password(&site, username, password)?; return Some(self.password_list()); }
            Command::ForgetNeverSave { origin } => { self.forget_never(&origin); return Some(self.password_list()); }
            Command::FillLogin { origin, username } => {
                let frame = active.main_frame().filter(|_| passwords::on())?;
                if login_origin(&frame).as_deref() != Some(origin.as_str()) { return None; }
                let login = self.passwords.iter().find(|p| p.origin == origin && p.username == username)?;
                content_requests::fill_login(&frame, login)?;
            }
            Command::InstallWebApp => { self.install_web_app()?; }
            Command::RemoveWebApp { slug } => { self.remove_web_app(&slug)?; }
            Command::NewPrivateWindow => {
                let exe = std::env::current_exe().ok()?;
                let mut cmd = crate::command(exe);
                if let Some(platform) = window_shape::platform_arg() { cmd.arg(platform); }
                cmd.arg("--incognito");
                if self.style == RuntimeStyle::CHROME { cmd.arg("--browsella-style=chrome"); }
                if !self.frameless { cmd.arg("--browsella-decorated"); }
                cmd.stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                spawn_detached(&mut cmd);
            }
            Command::ClearBrowsingData => {
                // What sites stored goes site by site: all at once would take Browsella's own settings along.
                let open = self.tabs.iter().filter_map(|tab| tab_url(&tab.browser()?));
                let origins: std::collections::BTreeSet<String> = self.history.iter().map(|v| v.url.clone()).chain(self.closed_tabs.iter().map(|c| c.0.clone())).chain(open)
                    .filter_map(|url| Some(web_url(&url)?.origin().ascii_serialization())).collect();
                if let Some(host) = active.host() {
                    for origin in origins {
                        let Some(mut params) = dictionary_value_create() else { break };
                        params.set_string(Some(&"origin".into()), Some(&origin.as_str().into()));
                        params.set_string(Some(&"storageTypes".into()), Some(&"all".into()));
                        host.execute_dev_tools_method(0, Some(&"Storage.clearDataForOrigin".into()), Some(&mut params));
                    }
                }
                if let Some(context) = request_context_get_global_context() { context.clear_http_cache(Some(&mut CacheCleared::new())); }
                let kept: Vec<_> = self.bookmarks.iter().chain(&self.start_shortcuts).filter_map(|b| Some(web_url(&b.url)?.host_str()?.to_owned())).collect();
                self.favicons.retain(|host, _| kept.contains(host));
                publish_favicons(&self.favicons);
                self.history.clear();
                self.forget_closed_tabs();
                refresh_top_sites(&self.history);
                if let Some(cookies) = cookie_manager_get_global_manager(None) {
                    cookies.delete_cookies(None, None, None);
                }
            }
            Command::SetTheme { theme } => {
                layout::corner_look_changed();
                let code = match theme.as_str() {
                    "light" => 0,
                    "sepia" => 1,
                    "gray" => 2,
                    "night" => 3,
                    // Aurora is a dark glass theme: the start page and
                    // reader use the midnight palette; popovers get "aurora".
                    "midnight" | "aurora" => 4,
                    _ => return None,
                };
                reader_view::set_theme(if theme == "aurora" { "midnight" } else { &theme });
                // A light theme asks sites for their light look too (and a light scrollbar); a dark one leaves that to the desktop.
                if let Some(context) = request_context_get_global_context() {
                    let wanted = if code <= 2 { ColorVariant::LIGHT } else { ColorVariant::SYSTEM };
                    if context.chrome_color_scheme_mode() != wanted { context.set_chrome_color_scheme(wanted, 0); }
                }
                // Seed the cleared surface even if the saved palette already matches.
                let changed = START_THEME.swap(code, Ordering::Relaxed) != code;
                let bg = self.start_appearance.as_ref().map(appearance_bg_color).unwrap_or_else(window_bg_color);
                START_BG.store(bg, Ordering::Relaxed);
                if let Some(popover) = &self.popover {
                    if let Some(frame) = popover.browser().and_then(|browser| browser.main_frame()) {
                        if let Ok(encoded) = serde_json::to_string(&theme) {
                            let script = format!(
                                "document.documentElement.dataset.theme = {encoded}; window.dispatchEvent(new Event('browsella-theme'));");
                            let _ = frame.execute_java_script(Some(&script.as_str().into()), None, 0);
                        }
                    }
                }
                if changed {
                    self.window.set_background_color(bg);
                    self.content_panel.set_background_color(bg);
                    self.apply_start_bg(bg);
                    // The palette is CSS-only. Preserve the current start document,
                    // its search input and the already decoded wallpaper.
                    for tab in &self.tabs {
                        if let Some(frame) = tab.browser().and_then(|b| b.main_frame()) {
                            if CefString::from(&frame.url()).to_string().starts_with(START) {
                                apply_start_theme(&frame);
                            }
                        }
                    }
                }
            }
            Command::SetStartAppearance { appearance } => {
                layout::corner_look_changed();
                let appearance = session::sanitize_start_appearance(appearance)?;
                if let Ok(mut slot) = START_APPEARANCE.lock() { *slot = Some(appearance.clone()); }
                let changed = self.start_appearance.as_ref() != Some(&appearance);
                self.start_appearance = Some(appearance);
                START_BG.store(self.start_appearance.as_ref().map(appearance_bg_color).unwrap_or_else(window_bg_color), Ordering::Relaxed);
                if changed {
                    let bg = self.start_appearance.as_ref().map(appearance_bg_color).unwrap_or_else(window_bg_color);
                    START_BG.store(bg, Ordering::Relaxed);
                    self.window.set_background_color(bg);
                    self.content_panel.set_background_color(bg);
                    self.apply_start_bg(bg);
                }
                self.save_session(false);
                if changed { self.reload_start_tabs(); }
            }
            Command::SetStartGeometry { size, position } => {
                let valid = |value: &str, lo: i32, hi: i32| {
                    let parts: Vec<&str> = value.split_whitespace().collect();
                    parts.len() == 2 && parts.iter().all(|part| {
                        part.strip_suffix("px").and_then(|n| n.parse::<i32>().ok())
                            .map(|n| (lo..=hi).contains(&n)).unwrap_or(false)
                    })
                };
                if !valid(&size, 1, 20000) || !valid(&position, -20000, 20000) { return None; }
                let pair = (size, position);
                let changed = START_GEOMETRY.lock().map(|value| value.as_ref() != Some(&pair)).unwrap_or(false);
                if changed {
                    if let Ok(mut slot) = START_GEOMETRY.lock() { *slot = Some(pair.clone()); }
                    if let (Ok(size_json), Ok(position_json)) = (serde_json::to_string(&pair.0), serde_json::to_string(&pair.1)) {
                        let script = format!(
                            "(()=>{{const i=document.querySelector('.start-bg-image'); if(i){{i.style.backgroundSize={size_json}; i.style.backgroundPosition={position_json};}}}})()");
                        for tab in &self.tabs {
                            if let Some(frame) = tab.browser().and_then(|browser| browser.main_frame()) {
                                let url = CefString::from(&frame.url()).to_string();
                                if url.starts_with("browsella://start") {
                                    let _ = frame.execute_java_script(Some(&script.as_str().into()), None, 0);
                                }
                            }
                        }
                    }
                }
            }
            Command::SetStartShortcuts { shortcuts } => {
                let mut clean: Vec<session::Bookmark> = Vec::new();
                for item in shortcuts.into_iter().take(12) {
                    let Some(url) = web_url(item.url.trim()) else { continue };
                    let canonical = url.to_string();
                    if clean.iter().any(|existing| existing.url == canonical) { continue; }
                    let title = item.title.trim();
                    let title = if title.is_empty() {
                        url.host_str().unwrap_or(&canonical).to_owned()
                    } else {
                        title.chars().take(60).collect()
                    };
                    clean.push(session::Bookmark { url: canonical, title, ..Default::default() });
                }
                publish_start_shortcuts(&clean);
                self.start_shortcuts = clean;
                self.save_session(false);
                self.reload_start_tabs();
            }
            Command::NewTabAt => {
                if self.tabs.len() >= 128 { return None; }
                let index = (self.active + 1).min(self.tabs.len()).max(self.pinned_count());
                let tab = view(START, ContentClient::new(), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                tab.set_visible(0);
                let overlay = self.adopt_tab(&tab, false);
                self.tabs.insert(index, tab);
                self.tab_overlays.insert(index, overlay);
                self.tab_visible.insert(index, std::cell::Cell::new(-1));
                self.tab_view_visible.insert(index, std::cell::Cell::new(-1));
                self.tab_rects.insert(index, std::cell::Cell::new(-1));
                self.tab_bg_colours.insert(index, std::cell::Cell::new(current_start_bg()));
                let leaving = std::mem::replace(&mut self.active, index);
                self.arrive_from(if leaving >= index { leaving + 1 } else { leaving });
                if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); self.regroup_moved(browser.identifier()); }
                self.show_active();
            }
            Command::NewTab => {
                if self.tabs.len() >= 128 { return None; }
                self.add_tab(START, RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                let leaving = std::mem::replace(&mut self.active, self.tabs.len() - 1);
                if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); }
                self.arrive_from(leaving);
                self.show_active();
            }
        }
        self.state()
    }

    fn announce_rules(&self) { network_blocker::announce_rules(self.tabs.iter().filter_map(|t| t.browser()?.main_frame())); }

    /// Writes on its own thread; `force` (closing, restarting) writes before it returns.
    fn save_session(&mut self, force: bool) {
        // can_close saved the final session while every tab was alive; a
        // later save (load end, delayed save) would drop closing tabs.
        if SESSION_FINAL.load(Ordering::Relaxed) { return; }
        let Some(path) = self.session_path.clone() else { return };
        if self.saving.as_ref().is_some_and(|write| force || write.is_finished()) {
            self.unsaved = !self.saving.take().is_some_and(|write| write.join().unwrap_or(false));
        }
        // Minimized, a window no longer says it is maximized: what it was before counts.
        let minimized = self.window.is_minimized() != 0;
        if !minimized { self.was_maximized.set(self.window.is_maximized() != 0); }
        let maximized = self.was_maximized.get();
        let size = self.window.size();
        // Maximized or fullscreen: keep the last normal size, not the screen's.
        let (width, height) = if maximized || minimized || self.window.is_fullscreen() != 0 {
            self.saved_session.as_ref().map_or((1080, 720), |s| (s.width, s.height))
        } else { (size.width, size.height) };
        // Saved tab urls for opt-in session restore (web tabs only).
        let mut saved_tab_urls: Vec<String> = Vec::new();
        let mut saved_active_tab = 0usize;
        let mut saved_from: Vec<usize> = Vec::new();
        let mut saved_split = None;
        let mut saved_pinned_tabs: Vec<usize> = Vec::new();
        let mut saved_tab_groups: Vec<Option<u32>> = Vec::new();
        let mut saved_tab_workspaces: Vec<Option<u32>> = Vec::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some(browser) = tab.browser() {
                if let Some(url) = tab_url(&browser) {
                    if web_url(&url).is_some() {
                        if i == self.active { saved_active_tab = saved_tab_urls.len(); }
                        if self.pinned.contains(&browser.identifier()) { saved_pinned_tabs.push(saved_tab_urls.len()); }
                        saved_tab_groups.push(self.tab_group.get(&browser.identifier()).copied());
                        saved_tab_workspaces.push(self.tab_workspace.get(&browser.identifier()).copied());
                        saved_tab_urls.push(url);
                        saved_from.push(i);
                    }
                }
            }
        }
        // On a start page, which is not saved: come back to the nearest saved tab of this workspace.
        if !saved_from.contains(&self.active) {
            saved_active_tab = (0..saved_from.len()).filter(|&k| saved_tab_workspaces[k].unwrap_or(0) == self.workspace.get())
                .min_by_key(|&k| saved_from[k].abs_diff(self.active)).unwrap_or(0);
        }
        else if let Some(partner) = self.split_shown().and_then(|id| self.tab_index(id)).and_then(|i| saved_from.iter().position(|&k| k == i)) {
            let active = self.tabs[self.active].browser().map(|b| b.identifier());
            // Without a chosen side, the earlier tab is on the left (see `layout_views`).
            saved_split = Some((partner, self.split_left.map_or(partner < saved_active_tab, |left| Some(left) != active)));
        }
        if saved_active_tab >= saved_tab_urls.len() { saved_active_tab = 0; }
        // Preserve the restore basis when this session never touched tabs
        // (e.g. a racing second instance that singleton-forwarded out).
        if !self.tabs_dirty.get() {
            if let Some(saved) = &self.saved_session {
                if !saved.saved_tab_urls.is_empty() {
                    saved_tab_urls = saved.saved_tab_urls.clone();
                    saved_active_tab = saved.saved_active_tab;
                    saved_pinned_tabs = saved.saved_pinned_tabs.clone();
                    saved_tab_groups = saved.saved_tab_groups.clone();
                    saved_tab_workspaces = saved.saved_tab_workspaces.clone();
                    saved_split = saved.saved_split;
                }
            }
        }
        let start_theme = Some(START_THEME.load(Ordering::Relaxed));
        // Unchanged? Compare by reference first — cloning history/bookmarks
        // on every dispatch (state polls run 4x/s) was measurable churn.
        if let Some(saved) = &self.saved_session {
            if saved.width == width && saved.height == height && saved.maximized == maximized
                && saved.history == self.history && saved.bookmarks == self.bookmarks
                && saved.extensions == self.extensions && saved.pinned_extensions == self.pinned_extensions
                && saved.disabled_extensions == self.disabled_extensions && saved.unapproved_extensions == self.unapproved_extensions
                && saved.downloads_dir == self.downloads_dir.as_ref().map(|p| p.to_string_lossy().into_owned())
                && saved.shortcuts == self.shortcuts && saved.start_theme == start_theme && saved.start_appearance == self.start_appearance
                && saved.favicons == self.favicons && saved.start_shortcuts == self.start_shortcuts
                && saved.web_apps == self.web_apps && saved.zoom_by_origin == self.zoom_by_origin
                && saved.site_permissions == self.site_permissions && saved.restore_tabs == self.restore_tabs && saved.auto_update == self.auto_update
                && saved.saved_tab_urls == saved_tab_urls && saved.saved_active_tab == saved_active_tab
                && saved.saved_pinned_tabs == saved_pinned_tabs && saved.saved_tab_groups == saved_tab_groups
                && saved.saved_tab_workspaces == saved_tab_workspaces && saved.saved_split == saved_split && saved.workspaces == self.workspaces
                && (saved.tab_groups == self.groups || !self.tabs_dirty.get()) && !self.unsaved {
                return;
            }
        }
        // Debounce writes (state polls during drags changed size each poll
        // and fsynced per poll): at most one write per 2s unless forced.
        if !force {
            let recent = self.last_session_write.get().is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(2));
            if recent || self.saving.is_some() {
                if !self.session_save_scheduled.replace(true) {
                    post_delayed_task(ThreadId::UI, Some(&mut SaveSessionDelayed::new()), 2000);
                }
                return;
            }
        }
        let next = Session { width, height, maximized,
            history: self.history.clone(), bookmarks: self.bookmarks.clone(),
            extensions: self.extensions.clone(), pinned_extensions: self.pinned_extensions.clone(),
            disabled_extensions: self.disabled_extensions.clone(),
            unapproved_extensions: self.unapproved_extensions.clone(),
            downloads_dir: self.downloads_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            shortcuts: self.shortcuts.clone(),
            start_theme, start_appearance: self.start_appearance.clone(),
            favicons: self.favicons.clone(),
            start_shortcuts: self.start_shortcuts.clone(),
            web_apps: self.web_apps.clone(),
            zoom_by_origin: self.zoom_by_origin.clone(),
            site_permissions: self.site_permissions.clone(),
            restore_tabs: self.restore_tabs,
            auto_update: self.auto_update,
            saved_tab_urls,
            saved_active_tab,
            saved_pinned_tabs,
            tab_groups: if self.tabs_dirty.get() { self.groups.clone() } else { self.saved_session.as_ref().map_or_else(Vec::new, |s| s.tab_groups.clone()) },
            saved_tab_groups, workspaces: self.workspaces.clone(), saved_tab_workspaces, saved_split };
        let write = { let next = next.clone(); move || next.save(&path).inspect_err(|error| eprintln!("Unable to save Browsella session: {error}")).is_ok() };
        if force { self.unsaved = !write(); } else { self.saving = Some(std::thread::spawn(write)); self.unsaved = false; }
        // After a failure (a full disk can clear) the stamp spaces the retries.
        self.saved_session = Some(next);
        self.last_session_write.set(Some(std::time::Instant::now()));
        self.session_save_scheduled.set(false);
        self.tabs_dirty.set(false);
    }
}

fn extension_manifest_ok(path: &std::path::Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path.join("manifest.json")) else { return false };
    let Ok(serde_json::Value::Object(manifest)) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    let nonempty_string = |key: &str| manifest.get(key).and_then(serde_json::Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    nonempty_string("name") && nonempty_string("version")
        && manifest.get("manifest_version").and_then(serde_json::Value::as_u64).is_some()
}

/// Extension folders on disk that the session never recorded (dropped in
/// by a download or another program): they load only after approval.
fn unknown_extensions(ext_root: &std::path::Path, known: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    discover_extensions(ext_root, &mut found);
    let canon = |d: &String| std::fs::canonicalize(d).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| d.clone());
    let known: Vec<String> = known.iter().map(canon).collect();
    found.retain(|d| !known.contains(d));
    found
}

fn discover_extensions(ext_root: &std::path::Path, list: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(ext_root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && extension_manifest_ok(&path) {
            if let Ok(canon) = path.canonicalize() {
                let s = canon.to_string_lossy().into_owned();
                if !list.contains(&s) && list.len() < 64 {
                    list.push(s);
                }
            }
        }
    }
}

/// Spawn detached and reap on exit: a dropped Child handle would leave a
/// zombie under this long-lived process, and a zombie pid makes Chromium's
/// profile singleton lock look alive to the next launch.
/// A new 0700 directory under the temp dir that did not exist before: the
/// browser import copies cookies and logins into it, so another local user
/// must not be able to pre-create it or plant symlinks in it.
fn private_temp_dir(tag: &str) -> Option<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    for attempt in 0..8u32 {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.subsec_nanos();
        let dir = std::env::temp_dir().join(format!("{tag}-{}-{nanos:x}{attempt}", std::process::id()));
        if std::fs::DirBuilder::new().mode(0o700).create(&dir).is_ok() { return Some(dir); }
    }
    None
}

/// Chromium's sockets and files (its DevTools port, for one) are not handed to a program we start:
/// a child that outlives us would keep them open. They close when it starts (close-on-exec), so a
/// failed start is still reported.
pub(crate) fn own_fds_only(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::unix::process::CommandExt;
    unsafe extern "C" { fn close_range(first: u32, last: u32, flags: i32) -> i32; }
    const CLOSE_RANGE_CLOEXEC: i32 = 4;
    // Safety: close_range is a single async-signal-safe system call; failing (old kernel) changes nothing.
    unsafe { cmd.pre_exec(|| { close_range(3, u32::MAX, CLOSE_RANGE_CLOEXEC); Ok(()) }) }
}

/// Every program Browsella starts goes through here, so none gets Chromium's files.
pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    own_fds_only(&mut cmd);
    cmd
}

pub(crate) fn spawn_detached(cmd: &mut std::process::Command) -> bool {
    match own_fds_only(cmd).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || { let _ = child.wait(); });
            true
        }
        Err(_) => false,
    }
}

/// Stop this process's Chromium helpers (descendants with `--type=`) before
/// exiting without CEF shutdown: helpers left tearing down after the browser
/// is gone fault (SIGBUS) once an AppImage unmounts its files. Detached
/// spawns (relaunch, xdg-open) carry no `--type=` and are left alone.
fn stop_helpers() {
    desktop::release_kwin_title_bars(); // every exit path comes here
    let Ok(dir) = std::fs::read_dir("/proc") else { return };
    let procs: Vec<(i32, i32)> = dir.flatten()
        .filter_map(|entry| entry.file_name().to_string_lossy().parse::<i32>().ok())
        .filter_map(|pid| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let ppid = stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()?;
            Some((pid, ppid))
        }).collect();
    let is_helper = |pid: i32| std::fs::read(format!("/proc/{pid}/cmdline"))
        .is_ok_and(|cmd| cmd.split(|b| *b == 0).any(|arg| arg.starts_with(b"--type=")));
    // Walk only through helpers: another Browsella window spawned from this
    // one is a child too, and its own helpers must keep running.
    let mut family = vec![std::process::id() as i32];
    let mut i = 0;
    while i < family.len() {
        let parent = family[i];
        family.extend(procs.iter().filter(|(pid, ppid)| *ppid == parent && is_helper(*pid)).map(|(pid, _)| *pid));
        i += 1;
    }
    stop_processes(&family[1..], std::time::Duration::from_millis(300));
}

/// SIGTERM, wait up to `grace` for exit, then SIGKILL whatever is left.
fn stop_processes(pids: &[i32], grace: std::time::Duration) {
    let alive = |pid: &i32| std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|stat| stat.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')));
    let signal = |sig: &str, pid: &i32| { let _ = crate::command("kill").args([sig, &pid.to_string()])
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status(); };
    pids.iter().filter(|p| alive(p)).for_each(|p| signal("-TERM", p));
    let deadline = std::time::Instant::now() + grace;
    while pids.iter().any(alive) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    pids.iter().filter(|p| alive(p)).for_each(|p| signal("-KILL", p));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while pids.iter().any(alive) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or("bad path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = path.with_extension("browsella-tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn web_url(input: &str) -> Option<Url> {
    let parsed = Url::parse(input).ok().filter(|url| matches!(url.scheme(), "http" | "https"));
    let url = if let Some(url) = parsed { url } else {
        // Another scheme (browsella://start/) is not a host: "https://browsella://…"
        // parses as host "browsella" with an empty port.
        if input.split_once("://").is_some_and(|(scheme, _)| scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))) { return None; }
        // Typed without a scheme: https, except plain http for localhost and IP addresses, as Chrome does.
        let mut url = Url::parse(&format!("https://{input}")).ok()?;
        let local = match url.host() {
            Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
            Some(_) => true,
            None => false,
        };
        if local { url.set_scheme("http").ok()?; }
        url
    };
    (matches!(url.scheme(), "http" | "https") && url.host().is_some() && url.username().is_empty() && url.password().is_none()).then_some(url)
}

const FREEZE_TICK_MS: i64 = 30_000;

/// A point in `view`, in main-window DIP (overlays sit in windows of their own).
fn in_window(view: &View, x: i32, y: i32) -> Option<(i32, i32)> {
    let origin = view.bounds_in_screen();
    let window = SHELL.with(|cell| cell.try_borrow().ok().and_then(|slot| slot.as_ref().map(|shell| shell.window.client_area_bounds_in_screen())))?;
    Some((origin.x - window.x + x, origin.y - window.y + y))
}

/// `tabmenu:<tab id>:<x>:<y>`: the tab context menu, drawn by the popover view at (x, y).
/// Where a tab menu or tab hover card (`tabmenu:` / `tabpreview:<tab>:<x>:<y>`) opens.
fn tab_menu_anchor(kind: &str) -> Option<(i32, i32)> {
    let mut parts = kind.strip_prefix("tabmenu:").or_else(|| kind.strip_prefix("tabpreview:"))?.split(':');
    parts.next()?.parse::<i32>().ok()?;
    let x = parts.next()?.parse().ok()?;
    let y = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((x, y))
}

wrap_task! {
    struct FreezeTick;
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                let Some(shell) = slot else { return; };
                for tab in &shell.tabs {
                    if let Some(browser) = tab.browser() {
                        // Pinned tabs and sites allowed to notify (mail, chat) keep running so they still notify.
                        let notifies = browser.main_frame()
                            .and_then(|f| web_url(&CefString::from(&f.url()).to_string()))
                            .is_some_and(|u| shell.site_permissions.get(&format!("{}|notifications", u.origin().ascii_serialization()))
                                .is_some_and(|v| v == "allow"));
                        // Calls: a site allowed the camera or microphone keeps running while hidden.
                        let calls = browser.main_frame()
                            .and_then(|f| web_url(&CefString::from(&f.url()).to_string()))
                            .is_some_and(|u| ["camera", "microphone"].iter().any(|kind| shell.site_permissions
                                .get(&format!("{}|{kind}", u.origin().ascii_serialization())).is_some_and(|v| v == "allow")));
                        let split = shell.split_id == Some(browser.identifier());
                        tab_freezer::consider(&browser, notifies || calls || split || pip::owns(browser.identifier()) || shell.pinned.contains(&browser.identifier()));
                    }
                }
            });
            let _ = post_delayed_task(ThreadId::UI, Some(&mut FreezeTick::new()), FREEZE_TICK_MS);
        }
    }
}

wrap_task! {
    // Ctrl+wheel zoom changes a page's level natively with no callback:
    // watch the active tab so the zoom badge and start background follow.
    struct ZoomWatch;
    impl Task {
        fn execute(&self) {
            thread_local! { static LAST: std::cell::Cell<(i32, i64)> = const { std::cell::Cell::new((-1, 0)) }; }
            SHELL.with(|cell| {
                let Ok(slot) = cell.try_borrow() else { return; };
                let Some(shell) = slot.as_ref() else { return; };
                let Some(browser) = shell.tabs.get(shell.active).and_then(|t| t.browser()) else { return; };
                let Some(host) = browser.host() else { return; };
                let key = (browser.identifier(), (host.zoom_level() * 1000.0).round() as i64);
                // The chrome refreshes its state on this event.
                if LAST.with(|c| c.replace(key)) != key { let _ = shell.chrome_event("extension-progress"); }
            });
            let _ = post_delayed_task(ThreadId::UI, Some(&mut ZoomWatch::new()), 120);
        }
    }
}

wrap_task! {
    struct LayoutViews;
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| {
                if let Some(shell) = slot { shell.layout_views(); }
            });
        }
    }
}

wrap_task! {
    struct SaveSessionDelayed;
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow_mut(|slot| {
                if let Some(shell) = slot.as_mut() {
                    shell.session_save_scheduled.set(false);
                    shell.last_session_write.set(None); // the wait is over
                    shell.save_session(false);
                }
            });
        }
    }
}

fn take_startup_link<T>(pending: &mut Option<T>, presented: bool, current: &str, fallback: bool) -> Option<T> {
    if !presented { return None; }
    match current {
        START | "browsella://start/" => pending.take(),
        "" | "about:blank" if fallback => pending.take(),
        "" | "about:blank" => None,
        _ => { *pending = None; None } // another navigation already won
    }
}

wrap_task! {
    struct OpenStartupLink { fallback: bool }
    impl Task {
        fn execute(&self) {
            // Bind to the original view even if another desktop launch or
            // a tab switch changed the active index. Release the shell borrow
            // before LoadURL, which can synchronously invoke client callbacks.
            let navigation = SHELL.with_borrow_mut(|slot| {
                let shell = slot.as_mut()?;
                let frame = shell.startup_link.as_ref()?.0.browser()?.main_frame()?;
                let current = CefString::from(&frame.url()).to_string();
                let (_, url) = take_startup_link(&mut shell.startup_link, shell.presented.get(), &current, self.fallback)?;
                Some((frame, url))
            });
            if let Some((frame, url)) = navigation {
                frame.load_url(Some(&url.as_str().into()));
            }
        }
    }
}

wrap_task! {
    struct Reshape;
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow(|slot| if let Some(shell) = slot { shell.shape_main_window(true); });
        }
    }
}

wrap_task! {
    // Re-showing the page's overlay takes the keyboard a moment after the
    // relayout that did it, and leaves neither view with it.
    // Also after a page's own dialog: the page was frozen when the keyboard came back.
    struct Refocus;
    impl Task {
        fn execute(&self) {
            SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() { if let Some(shell) = slot.as_ref() { shell.refocus(); } });
        }
    }
}

wrap_task! {
    struct PresentNow;
    impl Task {
        fn execute(&self) {
            SHELL.with_borrow_mut(|slot| if let Some(shell) = slot { shell.park_popover(); });
            SHELL.with_borrow(|slot| {
                if let Some(shell) = slot { shell.present(); }
            });
        }
    }
}

wrap_window_delegate! {
    struct WindowHost { style: RuntimeStyle, frameless: bool, toolbar: ChromeToolbarType, urls: Vec<String>, session_path: Option<PathBuf>, private: bool, loaded_extensions: std::collections::BTreeSet<String>, app_name: Option<String>, restored_session: Option<Session> }
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size { Size { width: 1080, height: 720 } }
        fn minimum_size(&self, _view: Option<&mut View>) -> Size { Size { width: 480, height: 360 } }
    }
    impl PanelDelegate {}
    impl WindowDelegate {
        fn linux_window_properties(&self, _window: Option<&mut Window>, properties: Option<&mut LinuxWindowProperties>) -> i32 {
            if let Some(p) = properties {
                // Web-app windows get their own WM_CLASS (matching the
                // desktop entry's StartupWMClass) so the taskbar/app grid
                // group and badge them with the site's icon, not ours.
                set_window_identity(p);
                1
            } else { 0 }
        }
        fn window_runtime_style(&self) -> RuntimeStyle { self.style }
        fn is_frameless(&self, _unused: Option<&mut Window>) -> i32 { self.frameless as i32 }
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 { 1 }
        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 { 1 }
        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 { 1 }
        fn can_close(&self, window: Option<&mut Window>) -> i32 {
            // Close every browser before the window, CEF's documented order.
            // Tearing the window down with browsers attached crashed in
            // Browser::~Browser (UnownedUserDataHost CHECK) on every quit:
            // a core dump, unflushed cookies, and Chromium crash-restore
            // windows on the next start. Save the session first, while the
            // tabs still have their URLs.
            let Some(window) = window else { return 1 };
            // The first tab's page closed itself (`window.close()`, or an extension did it): Chromium closes a
            // Chrome-style tab first, then asks for the whole window. Only that tab goes.
            if CLOSE_ATTEMPTS.load(Ordering::Relaxed) == 0 && APP_IDENTITY.get().is_none() {
                let ended = peek(|slot| slot.as_ref()?.tabs.iter().find(|tab| tab.runtime_style() == RuntimeStyle::CHROME)?
                    .browser().filter(|browser| browser.is_valid() == 0).map(|browser| browser.identifier()));
                if let Some(id) = ended { defer(Pending::TabEnded(id)); return 0; }
            }
            // A close can arrive while the shell is busy: try again shortly.
            let may_close = SHELL.with(|cell| cell.try_borrow().map(|slot| slot.as_ref().is_none_or(|shell| leave::window_may_close(&shell.tabs, leave::Closing::Window))));
            let Ok(may_close) = may_close else {
                post_delayed_task(ThreadId::UI, Some(&mut PerformWindowAction::new(window.clone(), WindowAction::Close)), 50);
                return 0;
            };
            if !may_close { return 0; }
            let attempt = CLOSE_ATTEMPTS.fetch_add(1, Ordering::Relaxed);
            let pending = SHELL.with_borrow_mut(|slot| {
                let Some(shell) = slot else { return false };
                if attempt == 0 {
                    reader_view::close();
                    shell.close_ext_popup();
                    let _ = shell.dispatch(Command::State);
                    shell.save_session(true);
                    SESSION_FINAL.store(true, Ordering::Relaxed);
                    // on_window_destroyed exits without CEF shutdown, so the
                    // cookie store must be on disk before the window goes.
                    match cookie_manager_get_global_manager(None) {
                        Some(cookies) if cookies.flush_store(Some(&mut CookiesFlushed::new())) != 0 => {}
                        _ => COOKIES_FLUSHED.store(true, Ordering::Relaxed),
                    }
                }
                let mut pending = !COOKIES_FLUSHED.load(Ordering::Relaxed);
                for view in shell.tabs.iter().chain(shell.popover.iter()).chain(std::iter::once(&shell.chrome)) {
                    if let Some(host) = view.browser().and_then(|b| b.host()) {
                        if host.try_close_browser() == 0 { pending = true; }
                    }
                }
                pending
            });
            drain_pending();
            // shortcut: a page that never finishes closing (hung unload) gets
            // the old immediate window close after ~5 s.
            if pending && attempt < 100 {
                post_delayed_task(ThreadId::UI, Some(&mut PerformWindowAction::new(window.clone(), WindowAction::Close)), 50);
                return 0;
            }
            1
        }
        // The first tab's hidden Chromium toolbar sends an arrow flying up the window's edge for each download.
        // Nothing switches it off, so it is drawn in no colour. Ids from cef_color_ids.h
        // (CEF_ColorDownloadToolbarButtonAnimationBackground, ...Foreground): they move between CEF versions.
        fn on_theme_colors_changed(&self, window: Option<&mut Window>, _chrome_theme: i32) {
            if let (Some(window), 158) = (window, cef::sys::CEF_VERSION_MAJOR) {
                for id in [715, 716] { window.set_theme_color(id, 0); }
            }
        }
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            // Web-app windows carry the site's icon (installed beside the
            // desktop entry); the browser itself keeps the umbrella logo.
            let app_icon_image = |host: &WindowHost| -> Option<Image> {
                if host.app_name.is_none() { return None; }
                // The installed icon under this app's identity, largest raster
                // first (icon_dir_size files a 192px icon under 128x128).
                let class = app_window_class();
                let icons = user_data_home()?.join("icons/hicolor");
                let bytes = web_app::ICON_SIZES.iter().rev()
                    .find_map(|s| std::fs::read(icons.join(format!("{s}x{s}/apps/{class}.png"))).ok())?;
                let image = image_create()?;
                let ok = if bytes.starts_with(b"\x89PNG") {
                    // X11 drops a 512px _NET_WM_ICON (the window had none): add
                    // it as the high-DPI form of a 128 DIP icon (IHDR width).
                    let width = bytes.get(16..20).map_or(128, |w| u32::from_be_bytes([w[0], w[1], w[2], w[3]]));
                    image.add_png((width as f32 / 128.0).max(1.0), Some(&bytes))
                } else {
                    image.add_jpeg(1.0, Some(&bytes))
                };
                (ok != 0).then_some(image)
            };
            if let Some(mut icon) = app_icon_image(self).or_else(window_icon_image) {
                window.set_window_icon(Some(&mut icon));
                window.set_window_app_icon(Some(&mut icon));
            }
            let restored = self.restored_session.as_ref();
            if let Some(appearance) = restored.and_then(|session| session.start_appearance.clone()) {
                START_BG.store(appearance_bg_color(&appearance), Ordering::Relaxed);
                if let Ok(mut slot) = START_APPEARANCE.lock() { *slot = Some(appearance); }
            }
            let router = BrowserSideRouter::new(MessageRouterConfig::default());
            router.add_handler(Arc::new(Queries), false);
            let chrome = chrome_view(CHROME, ChromeClient::new(router));
            chrome.set_id(1);
            let layout = window.set_to_box_layout(Some(&BoxLayoutSettings {
                horizontal: 0,
                cross_axis_alignment: cef::sys::cef_axis_alignment_t::CEF_AXIS_ALIGNMENT_STRETCH.into(),
                ..Default::default()
            })).unwrap();
            let content_panel = panel_create(None).unwrap();
            let content_layout = content_panel.set_to_box_layout(Some(&BoxLayoutSettings {
                horizontal: 1,
                between_child_spacing: 2,
                cross_axis_alignment: cef::sys::cef_axis_alignment_t::CEF_AXIS_ALIGNMENT_STRETCH.into(),
                ..Default::default()
            })).unwrap();
            window.add_child_view(Some(&mut View::from(&content_panel)));
            layout.set_flex_for_view(Some(&mut View::from(&content_panel)), 1);
            window.set_background_color(window_bg_color());
            content_panel.set_background_color(window_bg_color());
            // Window/panel cleared colour follows the restored start
            // appearance from the first frame (pre-presentation frames
            // blend with the artwork instead of showing theme slate).
            window.set_background_color(current_start_bg());
            content_panel.set_background_color(current_start_bg());
            if let Some(session) = restored {
                publish_favicons(&session.favicons);
                publish_start_shortcuts(&session.start_shortcuts);
            }
            let mut restored_pins: &[usize] = &[];
            let restores = restored.is_some_and(|s| !s.saved_tab_urls.is_empty()
                && (s.restore_tabs || std::env::args().any(|arg| arg.starts_with("--browsella-relaunch-wait="))));
            let (urls, active) = if restores {
                let saved = restored.unwrap();
                restored_pins = &saved.saved_pinned_tabs;
                let mut urls = saved.saved_tab_urls.clone();
                let mut active = saved.saved_active_tab.min(urls.len() - 1);
                // A link from another app joins the restored tabs, it doesn't replace them.
                let room = 128usize.saturating_sub(urls.len());
                if !self.urls.is_empty() && room > 0 {
                    active = urls.len();
                    urls.extend(self.urls.iter().take(room).cloned());
                }
                (urls, active)
            } else if !self.urls.is_empty() {
                (self.urls.clone(), 0)
            } else {
                (vec![START.into()], 0)
            };
            let downloads_dir = restored.and_then(|session| session.downloads_dir.as_deref())
                .map(PathBuf::from)
                // A new profile starts with the desktop's own folder; one that saved no folder asks each time.
                .or_else(|| if restored.is_none() { desktop::downloads_folder() } else { None })
                .filter(|path| path.is_absolute() && std::fs::create_dir_all(path).is_ok());
            content_requests::set_default_dir(downloads_dir.clone());
            // The keyring can ask to be unlocked: open the vault in the background.
            if !self.private && passwords::on() { if let Some(profile) = self.session_path.as_ref().and_then(|p| p.parent()) { vault::start(profile.to_path_buf()); } }
            let passwords = Vec::new();
            // Not reopened by themselves: "Reopen closed tab" brings last time's tabs back, first tab first.
            let closed_tabs = restored.filter(|_| !restores).map_or_else(Vec::new, |s| s.saved_tab_urls.iter().enumerate().take(25).rev().map(|(i, url)|
                (url.clone(), i, s.saved_pinned_tabs.contains(&i), s.saved_tab_workspaces.get(i).copied().flatten().unwrap_or(0))).collect());
            let mut shell = Shell { window: window.clone(), chrome, chrome_overlay: None,
                popover: None, popover_overlay: None, popover_clip: None, popover_clip_h: std::cell::Cell::new(None), popover_painted: std::cell::Cell::new(false), popover_low: std::cell::Cell::new(false), popover_kind: None, popover_size: (350, 320), popover_activatable: true,
                popover_rect: std::cell::Cell::new(-1), popover_room: std::cell::Cell::new(0), popover_gen: std::cell::Cell::new(0),
                popover_sample_pending: std::cell::Cell::new(false), popover_shown: std::cell::Cell::new(false), popover_ghost: RefCell::new(None), popover_up: std::cell::Cell::new(false), popover_ready: std::cell::Cell::new(false),
                tab_menu_open: std::cell::Cell::new(false), appearance_vars: std::collections::BTreeMap::new(),
                popover_x: None, popover_w: None, popover_y: None, omni_query: String::new(), omni_open: false, omni_index: -1,
                ext_popup: None, ext_popup_overlay: None, ext_popup_dir: None, ext_unfocused: None, ext_popup_x: 0, ext_popup_y: None, ext_photo: std::cell::Cell::new(None), ext_bounds_key: std::cell::Cell::new(-1),
                ext_anchor_right: std::cell::Cell::new(None), ext_opened_at: std::cell::Cell::new(None), popover_shown_at: std::cell::Cell::new(None), popover_quiet: std::cell::Cell::new(false), focused_for: std::cell::Cell::new(None), ext_had_focus: std::cell::Cell::new(false), ext_shown: std::cell::Cell::new(false), ext_early_photo: std::cell::Cell::new(None), ext_closed_at: std::cell::Cell::new(None), ext_loading: std::cell::Cell::new(false), ext_reported: std::cell::Cell::new(None), ext_size_known: std::cell::Cell::new(false), ext_size_key: String::new(), ext_sizes: std::collections::HashMap::new(), ext_gen: std::cell::Cell::new(0), ext_popup_height: EXT_POPUP_HEIGHT, ext_popup_width: EXT_POPUP_WIDTH,
                retired_ext_popups: Vec::new(), ext_warm: None, ext_warm_gen: 0,
                content_panel, content_layout,
                tabs: Vec::new(), tab_overlays: Vec::new(), active, split_id: None, split_left: None, private: self.private, style: self.style,
                frameless: self.frameless, session_path: self.session_path.clone(), saved_session: restored.cloned(),
                history: restored.map_or_else(Vec::new, |session| session.history.clone()),
                bookmarks: restored.map_or_else(Vec::new, |session| session.bookmarks.clone()),
                start_appearance: restored.and_then(|session| session.start_appearance.clone()),
                favicons: restored.map_or_else(BTreeMap::new, |session| session.favicons.clone()),
                start_shortcuts: restored.map_or_else(Vec::new, |session| session.start_shortcuts.clone()),
                app_name: self.app_name.clone(),
                web_apps: restored.map_or_else(Vec::new, |session| session.web_apps.clone()),
                web_app_status: None,
                passwords, never_save: Vec::new(), vault: None, pending_login: None,
                zoom_by_origin: restored.map_or_else(std::collections::BTreeMap::new, |session| session.zoom_by_origin.clone()),
                site_permissions: restored.map_or_else(std::collections::BTreeMap::new, |session| session.site_permissions.clone()),
                restore_tabs: restored.is_some_and(|session| session.restore_tabs),
                auto_update: restored.is_some_and(|session| session.auto_update),
                tabs_dirty: std::cell::Cell::new(false),
                chrome_focus: false, presented: std::cell::Cell::new(false), closing_tabs: Vec::new(), page_fullscreen: std::cell::Cell::new(None), startup_link: None,
                downloads_dir,
                pinned: std::collections::BTreeSet::new(), mru: Vec::new(), closed_tabs, openers: BTreeMap::new(),
                extensions: {
                    let mut list = restored.map_or_else(Vec::new, |session| session.extensions.clone());
                    if let Some(ext_dir) = self.session_path.as_ref().and_then(|p| p.parent()).map(|p| p.join("extensions")) {
                        let _ = std::fs::create_dir_all(&ext_dir);
                        discover_extensions(&ext_dir, &mut list);
                    }
                    list
                },
                pinned_extensions: restored.map_or_else(Vec::new, |session| session.pinned_extensions.clone()),
                disabled_extensions: restored.map_or_else(Vec::new, |session| session.disabled_extensions.clone()),
                unapproved_extensions: {
                    let mut list = restored.map_or_else(Vec::new, |session| session.unapproved_extensions.clone());
                    if let Some(ext_dir) = self.session_path.as_ref().and_then(|p| p.parent()).map(|p| p.join("extensions")) {
                        let known = restored.map_or_else(Vec::new, |session| session.extensions.clone());
                        list.extend(unknown_extensions(&ext_dir, &known).into_iter().filter(|d| !list.contains(d)).collect::<Vec<_>>());
                    }
                    list
                },
                import_result: None,
                loaded_extensions: self.loaded_extensions.clone(),
                ext_meta_cache: Vec::new(), told: std::cell::Cell::new(0), saving: None, unsaved: false, groups: restored.filter(|_| restores).map_or_else(Vec::new, |s| s.tab_groups.clone()), tab_group: BTreeMap::new(),
                workspaces: restored.map_or_else(Vec::new, |s| s.workspaces.clone()), tab_workspace: BTreeMap::new(), workspace: std::cell::Cell::new(0),
                import_sources_cache: None,
                // Keep the initial session fsync off the first presentation path.
                // Explicit saves on shutdown still flush immediately.
                last_session_write: std::cell::Cell::new(Some(std::time::Instant::now())),
                session_save_scheduled: std::cell::Cell::new(false),
                extensions_dir: self.session_path.as_ref().and_then(|p| p.parent()).map(|p| p.join("extensions")),
                shortcuts: {
                    let mut bindings = default_shortcuts();
                    if let Some(session) = restored {
                        for (action, combo) in &session.shortcuts {
                            if SHORTCUT_ACTIONS.contains(&action.as_str()) && accelerator(combo).is_some() {
                                bindings.insert(action.clone(), combo.clone());
                            }
                        }
                    }
                    bindings
                },
                chrome_rect: std::cell::Cell::new(-1),
                tab_visible: Vec::new(), tab_view_visible: Vec::new(),
                tab_rects: Vec::new(),
                tab_bg_colours: Vec::new(),
                layout_inset: std::cell::Cell::new(-1),
                layout_sidebar: std::cell::Cell::new(0), layout_right: std::cell::Cell::new(false), arriving: std::cell::Cell::new(None), was_maximized: Default::default(), shape_key: std::cell::Cell::new(-1) };
            refresh_top_sites(&shell.history);
            // Chrome-style first tab must precede any overlay view; every
            // later tab must follow the chrome overlay (see ensure_chrome_overlay).
            if shell.style == RuntimeStyle::ALLOY { shell.ensure_chrome_overlay(); }
            // A page asked for while an extension's blocking rules still load at startup never arrives (Chromium):
            // with such an extension every tab waits for the window, and `show_active` wakes the one on screen.
            let rules = shell.loaded_extensions.iter().any(|dir| extensions::read_extension_meta(dir).permissions.iter().any(|p| p.starts_with("declarativeNetRequest")));
            for (index, url) in urls.iter().enumerate() {
                if index == 1 { shell.ensure_chrome_overlay(); }
                let style = if index == 0 { shell.style } else { RuntimeStyle::ALLOY };
                let toolbar = if index == 0 { self.toolbar } else { ChromeToolbarType::NONE };
                // Only this view is detached and reattached before presentation.
                // Bootstrap it exactly like a normal launch, then use the same
                // main-frame navigation as the address bar on the live view.
                if index == 0 && style == RuntimeStyle::CHROME && !restores && !self.urls.is_empty() && self.app_name.is_none() {
                    shell.add_tab(START, style, toolbar);
                    shell.startup_link = Some((shell.tabs[0].clone(), url.clone()));
                } else {
                    if (restores && index != active && index < restored.map_or(0, |s| s.saved_tab_urls.len())) || (rules && index == active && web_url(url).is_some()) { shell.add_sleeping_tab(url, style, toolbar); }
                    else {
                        shell.add_tab(url, style, toolbar);
                        if let Some(browser) = shell.tabs.last().filter(|_| restores).and_then(|tab| tab.browser()) { opening_url(browser.identifier(), url); }
                    }
                }
            }
            for &i in restored_pins {
                if let Some(browser) = shell.tabs.get(i).and_then(|t| t.browser()) { shell.pinned.insert(browser.identifier()); }
            }
            for (i, group) in restored.filter(|_| restores).map_or(&[][..], |s| &s.saved_tab_groups[..]).iter().enumerate() {
                if let (Some(group), Some(browser)) = (group, shell.tabs.get(i).and_then(|t| t.browser())) { shell.tab_group.insert(browser.identifier(), *group); }
            }
            for (i, space) in restored.filter(|_| restores).map_or(&[][..], |s| &s.saved_tab_workspaces[..]).iter().enumerate() {
                if let (Some(space), Some(browser)) = (space, shell.tabs.get(i).and_then(|t| t.browser())) { shell.tab_workspace.insert(browser.identifier(), *space); }
            }
            if let Some((partner, left)) = restored.filter(|_| restores).and_then(|s| s.saved_split) {
                let id = |i: usize| shell.tabs.get(i).and_then(|t| t.browser()).map(|b| b.identifier());
                let (partner, active) = (id(partner), id(shell.active));
                if partner.is_some() && partner != active { (shell.split_id, shell.split_left) = (partner, if left { partner } else { active }); }
            }
            shell.prune_groups();
            shell.ensure_chrome_overlay();
            // Promote a panel-hosted (Chrome-style) first tab into an overlay
            // above the chrome surface, or a full-height chrome overlay in
            // sidebar mode would paint black over it.
            if shell.tab_overlays.first().is_some_and(|overlay| overlay.is_none()) {
                if let Some(first) = shell.tabs.first().cloned() {
                    shell.content_panel.remove_child_view(Some(&mut View::from(&first)));
                    let overlay = shell.adopt_tab(&first, false);
                    shell.tab_overlays[0] = overlay;
                    // NOTE: no bounds/visibility calls here or below until
                    // presentation: layout_views is gated by `presented`,
                    // and the first real show_active runs from present()
                    // at the first chrome Resize. Pre-show calls are
                    // dropped by CEF and stamping their guard cells would
                    // suppress every later real transition (black page).
                }
            }
            // The chrome overlay is added after the tabs so it is the
            // top-most activatable overlay: CEF gives keyboard focus to the
            // clicked overlay only when no other overlay sits above it.
            shell.ensure_chrome_overlay();
            // No layout_views() here: presentation is deferred (see
            // `presented`); the first Resize-driven present() lays out.
            shell.apply_accelerators();
            SHELL.with_borrow_mut(|slot| *slot = Some(shell));
            drain_pending(); // anything the toolbar sent before the shell existed (its drag areas)
            let size = restored.as_ref().map_or(Size { width: 1080, height: 720 },
                |session| Size { width: session.width, height: session.height });
            window.set_size(Some(&size));
            window.center_window(Some(&size));
            let window_title = self.app_name.clone().unwrap_or_else(|| "Browsella".to_owned());
            window.set_title(Some(&window_title.as_str().into()));
            // Final size/state before first map: no post-show bounds churn.
            if restored.is_some_and(|session| session.maximized) { window.maximize(); }
            window.show();
            drain_pending();
        }

        fn on_window_activation_changed(&self, _window: Option<&mut Window>, _active: i32) {
            // Posted: the shell's own activate() calls land here while it is
            // borrowed, and a second borrow aborted the whole browser.
            post_task(ThreadId::UI, Some(&mut Reshape::new()));
        }

        fn on_window_bounds_changed(&self, _window: Option<&mut Window>, _new_bounds: Option<&Rect>) {
            // Layout runs once from the posted task below (a synchronous
            // pass here duplicated it on every drag step).
            post_task(ThreadId::UI, Some(&mut LayoutViews::new()));
            post_task(ThreadId::UI, Some(&mut PageFullscreenCheck::new()));
        }

        fn on_accelerator(&self, _window: Option<&mut Window>, command: i32) -> i32 {
            // Ownership by focus context: when the chrome view itself is
            // focused, let its renderer handle Find/Reader (its toggles
            // differ from the shell's unconditional show/open); the shell
            // accelerator owns the chord only while a page has focus.
            if command == 1 || command == 2 {
                let chrome_focused = SHELL.with_borrow(|slot| slot.as_ref().is_some_and(|shell| {
                    let mut cv = View::from(&shell.chrome);
                    shell.window.focused_view().is_some_and(|f| f.is_same(Some(&mut cv)) != 0)
                }));
                if chrome_focused { return 0; }
            }
            if command == 2 {
                let result = SHELL.with_borrow_mut(|slot| slot.as_mut().and_then(|shell| shell.dispatch(Command::OpenReader)).is_some()) as i32;
                drain_pending();
                return result;
            }
            if command == 4 {
                SHELL.with_borrow_mut(|slot| {
                    if let Some(shell) = slot {
                        // Escape also leaves page (video) fullscreen; CEF's
                        // Alloy pages do not handle it themselves.
                        if let Some((id, _)) = shell.page_fullscreen.get() {
                            if let Some(host) = shell.tabs.iter().filter_map(|t| t.browser()).find(|b| b.identifier() == id).and_then(|b| b.host()) {
                                host.exit_fullscreen(1);
                            }
                            shell.set_page_fullscreen(id, false);
                        } else if shell.popover_kind.as_ref().is_some_and(|kind| kind.starts_with("ask:")) {
                            let _ = shell.set_popover(None); // the extension pop-up's own menu or dialog first
                        } else {
                            shell.close_ext_popup();
                        }
                    }
                });
                return 1;
            }
            if command == 3 {
                SHELL.with_borrow(|slot| {
                    if let Some(shell) = slot {
                        shell.focus_chrome();
                        if let Some(frame) = shell.chrome.browser().and_then(|b| b.main_frame()) {
                            frame.execute_java_script(Some(&"dispatchEvent(new Event('browsella-search'))".into()),
                                Some(&CHROME.into()), 0);
                        }
                    }
                });
                return 1;
            }
            if (40..=48).contains(&command) {
                SHELL.with_borrow_mut(|slot| {
                    let Some(shell) = slot.as_mut() else { return };
                    // Counted within the workspace on screen.
                    let here: Vec<usize> = (0..shell.tabs.len()).filter(|&i| shell.workspace_at(i) == shell.workspace.get()).collect();
                    let index = if command == 48 { here.last().copied() } else { here.get((command - 40) as usize).copied() };
                    let Some(id) = index.and_then(|i| shell.tabs.get(i)).and_then(|t| t.browser()).map(|b| b.identifier()) else { return };
                    let _ = shell.dispatch(Command::Activate { id });
                });
                drain_pending();
                return 1;
            }
            if command == 52 {
                let result = SHELL.with_borrow_mut(|slot| slot.as_mut().and_then(|shell| shell.dispatch(Command::SavePage)).is_some()) as i32;
                drain_pending();
                return result;
            }
            if command == 50 || command == 51 {
                let page = SHELL.with_borrow(|slot| slot.as_ref().and_then(|shell| shell.tabs.get(shell.active)?.browser()));
                if let Some(page) = page { devtools_dock::toggle(&page, None); }
                return 1;
            }
            if (30..=36).contains(&command) {
                // Same steps as the zoom pill (10%), whatever has focus.
                SHELL.with_borrow_mut(|slot| {
                    let Some(shell) = slot.as_mut() else { return };
                    let Some(level) = shell.tabs.get(shell.active).and_then(|t| t.browser()).and_then(|b| b.host()).map(|h| h.zoom_level()) else { return };
                    let current = (100.0 * 1.2_f64.powf(level)).round() as i32;
                    let percent = match command { 30..=32 => (current + 10).min(500), 33 | 34 => (current - 10).max(25), _ => 100 };
                    let _ = shell.dispatch(Command::SetZoom { percent: percent as u16 });
                });
                drain_pending();
                return 1;
            }
            if (10..=24).contains(&command) {
                // All other shortcut actions (ACCEL_TABLE): the chrome
                // renderer owns them while it is focused; otherwise the
                // shell handles the chord here. Returning 0 unhandled
                // would fall through to CEF's default window handling
                // (e.g. Ctrl+T spawning a stock Chromium window).
                let chrome_focused = SHELL.with_borrow(|slot| slot.as_ref().is_some_and(|shell| {
                    let mut cv = View::from(&shell.chrome);
                    shell.window.focused_view().is_some_and(|f| f.is_same(Some(&mut cv)) != 0)
                }));
                if chrome_focused { return 0; }
                let handled = SHELL.with_borrow_mut(|slot| {
                    let Some(shell) = slot.as_mut() else { return false };
                    match command {
                        10 => shell.dispatch(Command::NewTab).is_some(),
                        11 => shell.dispatch(Command::NewTabAt).is_some(),
                        12 => shell.dispatch(Command::CloseActive).is_some(),
                        13 => shell.dispatch(Command::CloseLeft).is_some(),
                        14 => shell.dispatch(Command::ReopenClosedTab).is_some(),
                        15 => shell.dispatch(Command::Cycle { direction: "next".into() }).is_some(),
                        16 => shell.dispatch(Command::Cycle { direction: "prev".into() }).is_some(),
                        17 => shell.dispatch(Command::Reload).is_some(),
                        18 => shell.chrome_event("history").is_some(),
                        19 => shell.chrome_event("downloads").is_some(),
                        20 => shell.chrome_event("bookmarks").is_some(),
                        21 => shell.chrome_event("sidebar").is_some(),
                        22 => shell.chrome_event("zen").is_some(),
                        23 => {
                            let Some(tab) = shell.tabs.get(shell.active) else { return false };
                            let Some(browser) = tab.browser() else { return false };
                            let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
                            let title = TITLES.with_borrow(|titles| titles.get(&browser.identifier()).cloned());
                            shell.dispatch(Command::ToggleBookmark { url, title }).is_some()
                        }
                        24 => shell.dispatch(Command::Print).is_some(),
                        _ => false,
                    }
                });
                drain_pending();
                return handled as i32;
            }
            if command != 1 { return 0; }
            SHELL.with_borrow(|slot| {
                if let Some(shell) = slot {
                    shell.focus_chrome();
                    if let Some(frame) = shell.chrome.browser().and_then(|b| b.main_frame()) {
                        frame.execute_java_script(Some(&"dispatchEvent(new Event('browsella-find'))".into()),
                            Some(&CHROME.into()), 0);
                    }
                }
            });
            1
        }

        fn on_window_closing(&self, _window: Option<&mut Window>) {
            reader_view::close();
            SHELL.with_borrow_mut(|slot| {
                // can_close already saved while the tabs were alive.
                if CLOSE_ATTEMPTS.load(Ordering::Relaxed) > 0 { return; }
                if let Some(shell) = slot {
                    shell.close_ext_popup();
                    let _ = shell.dispatch(Command::State);
                    shell.save_session(true);
                }
            });
            drain_pending();
        }

        fn on_window_destroyed(&self, _unused: Option<&mut Window>) {
            SHELL.with_borrow_mut(|slot| { slot.take(); });
            drain_pending();
            // Every browser is closed, the session saved and cookies flushed
            // (can_close). Exit now: the pinned CEF 156 next runs
            // BrowserManagerService::DeleteBrowser, whose Browser::~Browser
            // hits an UnownedUserDataHost CHECK (SIGTRAP, core dump) on
            // every Chrome-style window close.
            if CLOSE_ATTEMPTS.load(Ordering::Relaxed) > 0 {
                if let Some(dir) = PRIVATE_PROFILE.get() { let _ = std::fs::remove_dir_all(dir); }
                stop_helpers();
                std::process::exit(0);
            }
            quit_message_loop();
            // CEF shutdown() can hang indefinitely when an extension
            // service-worker browser outlives the window: the process then
            // lingers windowless holding the profile lock (and a pending
            // relaunch waits on it, then dies). Force-exit shortly after
            // destruction if graceful shutdown has not finished by then.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(2));
                stop_helpers();
                std::process::exit(0);
            });
        }
    }
}

// A desktop URL is already resolved by the launcher or search provider.
// Never interpret a switch, a file path or a private browser scheme as a URL.
/// WM_CLASS / Wayland app-id for this process's windows: the installed
/// app's desktop id (browsella-app-<slug>, same as its desktop file name
/// and StartupWMClass), else Browsella's own.
/// Fill a window's WM_CLASS / app-id / role with app_window_class().
/// cef-rs 156 writes struct out-params back to CEF only for borrowed
/// strings (string.rs `From<CefStringUtf16> for _cef_string_utf16_t`):
/// an owned CefString becomes empty, so every window had no WM_CLASS.
/// Hand CEF strings it allocated itself; it frees them with their dtor.
pub(crate) fn set_window_identity(p: &mut LinuxWindowProperties) {
    fn cef_allocated(s: &str) -> CefString {
        let mut raw: cef::sys::_cef_string_utf16_t = unsafe { std::mem::zeroed() };
        unsafe { cef::sys::cef_string_utf8_to_utf16(s.as_ptr().cast(), s.len(), &mut raw) };
        CefString::from(raw)
    }
    let class = app_window_class();
    p.wayland_app_id = cef_allocated(&class);
    p.wm_class_class = cef_allocated(&class);
    p.wm_class_name = cef_allocated(&class);
    p.wm_role_name = cef_allocated("browsella");
}

fn app_window_class() -> String {
    APP_IDENTITY.get().map_or_else(|| "browsella".to_owned(), |app| web_app::class_for(&app.slug))
}

fn desktop_urls(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter()
        .filter_map(|arg| {
            let web = arg.split_once("://").is_some_and(|(scheme, _)| {
                scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
            });
            if web { web_url(&arg) } else if arg.starts_with('-') { None } else { local_file_url(&arg, true) }
        })
        .map(|url| url.to_string())
        .take(128).collect()
}

/// A local file the user asked for (launch argument or typed address):
/// `file:///…`, an absolute path, `~/…`, or (`relative`) a path from the
/// current directory. Only existing files. Pages never reach this.
fn local_file_url(input: &str, relative: bool) -> Option<Url> {
    let path = if input.len() > 7 && input[..7].eq_ignore_ascii_case("file://") {
        Url::parse(input).ok()?.to_file_path().ok()?
    } else if let Some(rest) = input.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(rest)
    } else if input.starts_with('/') || (relative && !input.contains("://") && !input.starts_with("javascript:")) {
        PathBuf::from(input)
    } else {
        return None;
    };
    let path = path.canonicalize().ok().filter(|p| p.is_file())?;
    Url::from_file_path(path).ok()
}

// Browsers Chromium creates on its own (an extension's chrome.tabs.create,
// e.g. a welcome page; Chrome's own new-window paths) would open a stock
// Chromium window: move their first page into a Browsella tab instead.
wrap_client! {
    struct ForeignClient;
    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> { Some(ForeignNavigation::new()) }
    }
}

wrap_request_handler! {
    struct ForeignNavigation;
    impl RequestHandler {
        fn on_before_browse(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, r: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            let (Some(browser), Some(request)) = (b, r) else { return 0 };
            if !f.is_some_and(|f| f.is_main() != 0) { return 0; }
            let mut url = CefString::from(&request.url()).to_string();
            if let Some(query) = url.strip_prefix(DOWNLOAD_MARK) {
                let ask: std::collections::HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
                let get = |key: &str| ask.get(key).cloned().unwrap_or_default();
                defer(Pending::Download { url: get("u"), name: get("name"), ask: !get("ask").is_empty() });
                post_task(ThreadId::UI, Some(&mut CloseForeign::new(browser.clone())));
                drain_pending();
                return 1;
            }
            let marked = url.strip_prefix(POPUP_MARK).and_then(|query| url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == "u").map(|(_, u)| u.into_owned()));
            if let Some(real) = &marked { url.clone_from(real); }
            // DevTools and view-source windows also get this client: leave them.
            if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("chrome-extension://")) { return 0; }
            let popup = marked.is_some() || browser.host().is_some_and(|host| window_shape::is_popup_window(host.window_handle()));
            defer(if popup { Pending::OpenPopupCard(url) } else { Pending::OpenPopupTab { url, made: None, foreground: true, current: false, opener: -1 } });
            post_task(ThreadId::UI, Some(&mut CloseForeign::new(browser.clone())));
            drain_pending();
            1
        }
    }
}

wrap_task! {
    struct CloseForeign { browser: Browser }
    impl Task {
        fn execute(&self) { if let Some(host) = self.browser.host() { host.close_browser(1); } }
    }
}

thread_local! { static FULLSCREEN_REACHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

wrap_task! {
    // The window manager left fullscreen while a page was fullscreen: end the
    // page's fullscreen too, or the video kept covering the whole, now
    // smaller, window. (No CEF fullscreen callback fires for a WM change.)
    struct PageFullscreenCheck;
    impl Task {
        fn execute(&self) {
            let host = SHELL.with_borrow_mut(|slot| {
                let shell = slot.as_mut()?;
                let (id, _) = shell.page_fullscreen.get()?;
                // is_fullscreen() keeps answering 1 after a WM change on X11:
                // compare with the display, once the window got there.
                let (b, d) = (shell.window.bounds(), shell.window.display()?.bounds());
                if b.width >= d.width && b.height >= d.height { FULLSCREEN_REACHED.set(true); return None; }
                if !FULLSCREEN_REACHED.get() { return None; }
                shell.page_fullscreen.set(Some((id, true)));
                shell.set_page_fullscreen(id, false);
                shell.tabs.iter().filter_map(|t| t.browser()).find(|b| b.identifier() == id).and_then(|b| b.host())
            });
            if let Some(host) = host { host.exit_fullscreen(1); }
            drain_pending();
        }
    }
}

wrap_browser_process_handler! {
    struct Startup { root: PathBuf, style: RuntimeStyle, frameless: bool, toolbar: ChromeToolbarType, urls: Vec<String>, session_path: Option<PathBuf>, private: bool, loaded_extensions: std::collections::BTreeSet<String>, app_name: Option<String>, restored_session: Option<Session> }
    impl BrowserProcessHandler {
        fn on_already_running_app_relaunch(&self, command_line: Option<&mut CommandLine>, _cwd: Option<&CefString>) -> i32 {
            if APP_IDENTITY.get().is_some() {
                // An app window: focus it; a shortcut action names its URL.
                let url = command_line.and_then(|line| {
                    let value = CefString::from(&line.switch_value(Some(&"browsella-app-url".into()))).to_string();
                    web_url(&value).map(|u| u.to_string())
                });
                defer(Pending::AppRelaunch(url));
                return 1;
            }
            let mut args = CefStringList::new();
            if let Some(line) = command_line { line.arguments(Some(&mut args)); }
            defer(Pending::DesktopLaunch(desktop_urls(args)));
            1 // handled, suppress the default Chromium window
        }
        fn default_client(&self) -> Option<Client> { Some(ForeignClient::new()) }
        fn on_before_child_process_launch(&self, command_line: Option<&mut CommandLine>) {
            network_blocker::child_process_launch(command_line);
        }
        fn on_context_initialized(&self) {
            if let Some(context) = request_context_get_global_context() {
                privacy::apply_preferences(&PreferenceManager::from(&context));
            }
            for host in ["chrome", "reader", "start", "popover", "popup"] {
                register_scheme_handler_factory(Some(&"browsella".into()), Some(&host.into()), Some(&mut Assets::new(self.root.join("ui"))));
            }
            window_create_top_level(Some(&mut WindowHost::new(self.style, self.frameless, self.toolbar, self.urls.clone(), self.session_path.clone(), self.private, self.loaded_extensions.clone(), self.app_name.clone(), self.restored_session.clone())));
        }
    }
}

wrap_app! {
    struct AppShell { startup: BrowserProcessHandler, renderer: RenderProcessHandler, extensions: Vec<String> }
    impl App {
        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            if let Some(registrar) = registrar {
                registrar.add_custom_scheme(Some(&"browsella".into()),
                    (cef::sys::cef_scheme_options_t::CEF_SCHEME_OPTION_STANDARD as i32)
                    | (cef::sys::cef_scheme_options_t::CEF_SCHEME_OPTION_SECURE as i32)
                    | (cef::sys::cef_scheme_options_t::CEF_SCHEME_OPTION_DISPLAY_ISOLATED as i32)
                    | (cef::sys::cef_scheme_options_t::CEF_SCHEME_OPTION_FETCH_ENABLED as i32)
                    | (cef::sys::cef_scheme_options_t::CEF_SCHEME_OPTION_CORS_ENABLED as i32));
            }
        }
        fn on_before_command_line_processing(&self, kind: Option<&CefString>, command: Option<&mut CommandLine>) {
            if kind.is_none_or(|kind| kind.to_string().is_empty()) {
                if let Some(command) = command {
                    // On a Wayland session: native Wayland only when Settings chose it (or a flag did);
                    // otherwise XWayland, which works on every desktop.
                    if command.has_switch(Some(&"ozone-platform".into())) == 0 && window_shape::wayland_session() {
                        let platform = if window_shape::wayland() { "wayland" } else { "x11" };
                        command.append_switch_with_value(Some(&"ozone-platform".into()), Some(&platform.into()));
                    }
                    // Native Wayland: a covered view counts as occluded and draws nothing, so an extension pop-up waiting
                    // under the page (SettleExt) had no frame when raised and a cold one showed a flat square. Only
                    // occluded becomes visible: tabs hidden with set_visible(0) stay hidden.
                    if window_shape::wayland() { command.append_switch(Some(&"disable-backgrounding-occluded-windows".into())); }
                    // Without it only the first (Chrome-style) tab can print: the others silently do nothing.
                    command.append_switch(Some(&"enable-print-preview".into()));
                    privacy::apply(command);
                    let extensions: Vec<String> = self.extensions.iter()
                        .filter(|dir| extension_manifest_ok(std::path::Path::new(dir)))
                        .cloned()
                        .take(64)
                        .collect();
                    if !extensions.is_empty() {
                        let list = extensions.join(",");
                        command.append_switch_with_value(Some(&"load-extension".into()), Some(&list.as_str().into()));
                    }
                }
            }
        }
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> { Some(self.startup.clone()) }
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(self.renderer.clone())
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api = unsafe { cef::sys::cef_api_hash(cef::sys::CEF_API_VERSION_LAST, 0) };
    if api.is_null() { return Err("Prebuilt CEF does not support the pinned bindings API".into()); }
    let args = cef::args::Args::new();
    let root = std::env::current_exe()?.parent().unwrap().to_owned();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let subprocess = arguments.iter().any(|arg| arg.starts_with("--type="));
    // Pages run in renderers, copies of the zygote.
    if arguments.iter().any(|arg| arg == "--type=zygote" || arg == "--type=renderer") { network_blocker::load_page_rules(); }
    if subprocess { no_core_dump(); }
    if !subprocess && arguments.iter().any(|arg| {
        let name = arg.split('=').next().unwrap_or("");
        ["--no-sandbox", "--disable-web-security", "--single-process", "--no-zygote",
            "--host-resolver-rules", "--disable-site-isolation-trials", "--disable-features", "--enable-features",
            "--proxy-server", "--proxy-pac-url", "--ignore-certificate-errors",
            "--disable-site-isolation-for-policy", "--isolate-origins"].contains(&name)
            || name.starts_with("--disable-") && name.ends_with("-sandbox")
    }) { return Err("Unsupported security override".into()); }
    let style = if arguments.iter().any(|a| a == "--browsella-style=alloy") { RuntimeStyle::ALLOY } else { RuntimeStyle::CHROME };
    if !subprocess {
        if let Some(pid_str) = arguments.iter().find_map(|a| a.strip_prefix("--browsella-relaunch-wait=")) {
            if let Ok(pid) = pid_str.parse::<u32>() {
                let proc_path = PathBuf::from(format!("/proc/{pid}"));
                // Wait up to 30s for the old process to exit (it normally
                // exits immediately; the cap only matters if shutdown hangs).
                // Starting sooner risks two instances fighting over the
                // profile lock.
                for _ in 0..600 {
                    if !proc_path.exists() { break; }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
    }
    let frameless = !arguments.iter().any(|a| a == "--browsella-decorated");
    let toolbar = if arguments.iter().any(|a| a == "--browsella-native-toolbar") { ChromeToolbarType::NORMAL } else { ChromeToolbarType::NONE };
    let app_url = if subprocess { None } else {
        arguments.iter().find_map(|a| a.strip_prefix("--browsella-app-url="))
            .and_then(|u| web_url(u)).map(|u| u.to_string())
    };
    let app_name = if subprocess { None } else {
        arguments.iter().find_map(|a| a.strip_prefix("--browsella-app-name="))
            .map(|s| s.trim().chars().take(80).collect::<String>())
            .filter(|s| !s.is_empty())
    };
    // The app id names the profile, desktop entry and window class. Entries
    // written before ids existed carry only the URL: derive it as before.
    let app_slug = app_url.as_ref().map(|url| arguments.iter()
        .find_map(|a| a.strip_prefix("--browsella-app-id="))
        .filter(|s| web_app::valid_slug(s)).map(str::to_owned)
        .unwrap_or_else(|| web_app_slug(url)));
    if let (Some(url), Some(slug)) = (&app_url, &app_slug) {
        let scope = arguments.iter().find_map(|a| a.strip_prefix("--browsella-app-scope="))
            .filter(|scope| web_app::in_scope(scope, url)).map(str::to_owned)
            .unwrap_or_else(|| Url::parse(url).map(|u| format!("{}/", u.origin().ascii_serialization())).unwrap_or_default());
        let _ = APP_IDENTITY.set(AppIdentity { slug: slug.clone(), start_url: url.clone(), scope });
    }
    let urls: Vec<String> = match &app_url {
        Some(url) => vec![url.clone()],
        None => arguments.iter().filter(|a| !a.starts_with('-'))
            .filter_map(|a| local_file_url(a, true).or_else(|| web_url(a)).map(|u| u.to_string())).take(128).collect(),
    };
    let private = arguments.iter().any(|arg| arg == "--incognito");
    let mut main_profile = None;
    let profile = if subprocess { None } else {
        let config_root = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        // "Use native Wayland" is the main profile's choice: private and app windows follow it.
        window_shape::configure_platform(arguments.iter().find_map(|a| a.strip_prefix("--user-data-dir=")).map(PathBuf::from)
            .or_else(|| config_root.as_ref().map(|root| root.join("browsella"))));
        let profile = arguments.iter().find_map(|a| a.strip_prefix("--user-data-dir=")).map(PathBuf::from)
            .or_else(|| config_root.as_ref().map(|root| match &app_slug {
                Some(slug) => root.join("browsella-apps").join(slug),
                None => root.join("browsella"),
            }))
            .ok_or("Missing profile directory")?;
        let alive = |pid: u32| std::path::Path::new(&format!("/proc/{pid}")).exists();
        sweep_private_profiles(&profile, "private-", alive);
        sweep_private_profiles(std::path::Path::new(MEMORY), MEMORY_PROFILE, alive);
        // Chromium keeps the cache of a profile in ~/.config under ~/.cache: private windows of older versions left theirs.
        if let Some(cache) = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache"))) {
            sweep_private_profiles(&cache.join("browsella"), "private-", alive);
        }
        main_profile = Some(profile.clone());
        let profile = if private { memory_profile(std::path::Path::new(MEMORY)).unwrap_or_else(|| profile.join(format!("private-{}", std::process::id()))) } else { profile };
        std::fs::create_dir_all(&profile)?;
        // Other users of this computer have no business in it. A folder named on the command line keeps its own permissions.
        if !arguments.iter().any(|a| a.starts_with("--user-data-dir=")) {
            let _ = std::fs::set_permissions(&profile, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        }
        Some(profile.canonicalize()?)
    };
    let session_path = profile.as_ref().filter(|_| !private).map(|profile| profile.join("browsella-session.json"));
    let loaded_session = session_path.as_deref().filter(|_| !subprocess).and_then(Session::open);
    if let Some(code) = loaded_session.as_ref().and_then(|s| s.start_theme).filter(|code| *code <= 4) {
        START_THEME.store(code, Ordering::Relaxed);
    }
    let disabled_extensions = loaded_session.as_ref().map_or_else(Vec::new, |s| s.disabled_extensions.clone());
    let mut extensions = loaded_session.as_ref().map_or_else(Vec::new, |session| session.extensions.clone());
    let mut unknown = Vec::new();
    if let Some(ext_dir) = profile.as_ref().filter(|_| !private).map(|p| p.join("extensions")) {
        let _ = std::fs::create_dir_all(&ext_dir);
        unknown = unknown_extensions(&ext_dir, &extensions);
        discover_extensions(&ext_dir, &mut extensions);
    }
    let active_extensions: Vec<String> = extensions.into_iter()
        .filter(|dir| !disabled_extensions.contains(dir) && !unknown.contains(dir)
            && !loaded_session.as_ref().is_some_and(|s| s.unapproved_extensions.contains(dir))
            && extension_manifest_ok(std::path::Path::new(dir)))
        .take(64)
        .collect();
    let loaded_extensions: std::collections::BTreeSet<String> = active_extensions.iter().cloned().collect();
    // Only our copies in the profile, never a folder of the user's.
    if let Some(root) = session_path.as_ref().filter(|_| !subprocess).and_then(|path| path.parent()).map(|profile| profile.join("extensions")) {
        for dir in active_extensions.iter().map(std::path::Path::new).filter(|dir| dir.parent().is_some_and(|parent| parent == root || Some(parent) == root.canonicalize().ok().as_deref())) {
            let _ = extensions::ready_worker(dir);
        }
    }
    content_requests::WATCHED.store(active_extensions.iter().any(|dir| extensions::watches_requests(std::path::Path::new(dir))), Ordering::Relaxed);
    let mut app = AppShell::new(Startup::new(root, style, frameless, toolbar, urls, session_path, private, loaded_extensions, app_name.clone(), loaded_session),
        Renderer::new(RendererSideRouter::new(MessageRouterConfig::default())), active_extensions);
    let exit = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if exit >= 0 { std::process::exit(exit); }
    let profile = profile.ok_or("Missing browser profile")?;
    if private { if let Some(main) = main_profile { network_blocker::configure_read_only(main); } }
    if !private { network_blocker::configure(profile.clone()); tab_freezer::configure(profile.clone()); passwords::configure(&profile); content_requests::configure(profile.clone()); devtools_dock::configure(profile.clone()); }
    let settings = Settings {
        root_cache_path: profile.to_string_lossy().as_ref().into(),
        cache_path: if private { CefString::default() } else { profile.to_string_lossy().as_ref().into() },
        // Keep session-only cookies across restarts (as Chrome does with
        // session restore and for installed apps); without this, sites that
        // keep sign-in in a session cookie log out on every close.
        persist_session_cookies: (!private) as i32,
        no_sandbox: 0,
        // Fallback cleared colour for views that never set their own
        // (CEF's default is white): a slate close to the default theme's
        // dimmed-photo average, so cleared frames blend instead of flashing.
        background_color: 0xff444d59,
        ..Default::default()
    };
    if !private && app_slug.is_none() { list_updates::spawn(profile.clone()); }
    // Chosen by the setting, not a flag: a Wayland start that fails gets a second try on X11.
    let try_wayland = window_shape::wayland() && window_shape::platform_arg().is_none();
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) == 0 {
        if try_wayland && relaunch_on_x11() { std::process::exit(0); }
        std::process::exit(get_exit_code());
    }
    if try_wayland { post_delayed_task(ThreadId::UI, Some(&mut WaylandWatch::new()), 10_000); }
    if !private && app_slug.is_none() {
        if let Some(apps) = desktop::user_data_home().map(|home| home.join("applications")) {
            std::thread::spawn(move || if desktop::unforce_launchers(&apps) > 0 { desktop::refresh_desktop_databases(&apps.parent().map(PathBuf::from).unwrap_or_default()); });
        }
    }
    if private {
        let _ = PRIVATE_PROFILE.set(profile.clone());
    }
    if frameless { desktop::hide_kwin_title_bars(); }
    run_message_loop();
    shutdown();
    stop_helpers();
    if private {
        let _ = std::fs::remove_dir_all(&profile);
    }
    Ok(())
}

/// Native Wayland was chosen but did not start: the same window again on X11, which says why.
fn relaunch_on_x11() -> bool {
    let Some(exe) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file())
        .or_else(|| std::env::current_exe().ok()) else { return false };
    let mut cmd = crate::command(exe);
    cmd.arg("--ozone-platform=x11").arg(window_shape::WAYLAND_FAILED_ARG).arg(format!("--browsella-relaunch-wait={}", std::process::id()));
    cmd.args(std::env::args().skip(1).filter(|a| !a.starts_with("--ozone-platform") && !a.starts_with("--browsella-relaunch-wait=")));
    spawn_detached(&mut cmd)
}

wrap_task! {
    // shortcut: "presented" means the toolbar page reported its size, not that the compositor showed the window;
    // a Wayland window that loads but is never mapped would pass. Needs a frame-presented signal from CEF.
    struct WaylandWatch;
    impl Task {
        fn execute(&self) {
            let shown = SHELL.with(|cell| cell.try_borrow().map_or(true, |slot| slot.as_ref().is_some_and(|shell| shell.presented.get())));
            if !shown && relaunch_on_x11() { stop_helpers(); std::process::exit(0); }
        }
    }
}

wrap_task! {
    // This run is X11 because native Wayland did not start: say so once the window is up.
    struct WaylandNotice;
    impl Task {
        fn execute(&self) {
            SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() {
                let Some(active) = slot.as_ref().and_then(|shell| shell.tabs.get(shell.active)?.browser()) else { return };
                asks::notice(&active, "Native Wayland didn't start", "Browsella is using X11 (XWayland) this time. Use native Wayland stays on in Settings and is tried again at the next start.");
            });
            drain_pending();
        }
    }
}

/// Memory seen as files.
const MEMORY: &str = "/dev/shm";
const MEMORY_PROFILE: &str = "browsella-private-";

/// A new folder in memory for a private window's profile. CEF puts the global context on disk whatever
/// `cache_path` says, so the folder itself must not be on one. None when it can't be made (or is there already).
fn memory_profile(memory: &std::path::Path) -> Option<PathBuf> {
    let dir = memory.join(format!("{MEMORY_PROFILE}{}", std::process::id()));
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&dir).ok()?;
    Some(dir)
}

/// Delete private-window profiles (`<start><pid>`) left by processes that
/// are gone: a private window's cookies and cache must not outlive it, and
/// shutdown can be cut short by the exit watchdog. `alive` checks a pid.
fn sweep_private_profiles(root: &std::path::Path, start: &str, alive: impl Fn(u32) -> bool) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // A session or vault file half-written when Browsella died.
        if let Some(pid) = ["browsella-session.", "passwords."].iter().find_map(|start| name.strip_prefix(start)?.strip_suffix(".tmp")?.parse::<u32>().ok()) {
            if !alive(pid) && std::fs::remove_file(entry.path()).is_ok() { removed += 1; }
            continue;
        }
        let Some(pid) = name.strip_prefix(start).and_then(|p| p.parse::<u32>().ok()) else { continue };
        if !alive(pid) && entry.file_type().is_ok_and(|t| t.is_dir()) && std::fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod import_decrypt_tests {
    use super::*;

    #[test]
    fn started_programs_get_none_of_our_files() {
        unsafe extern "C" { fn fcntl(fd: i32, cmd: i32, ...) -> i32; }
        use std::os::fd::AsRawFd;
        let file = std::fs::File::open("/proc/self/exe").unwrap();
        // F_DUPFD drops close-on-exec, as Chromium's sockets lack it. A high number: a low one could be the
        // one `ls` opens for /proc/self/fd in the child, which read as a leak when tests ran in parallel.
        let open = unsafe { fcntl(file.as_raw_fd(), 0, 500) };
        assert!(open >= 500);
        let sees = |cmd: &mut std::process::Command| String::from_utf8(cmd.args(["-c", "ls /proc/self/fd"]).output().unwrap().stdout).unwrap()
            .split_whitespace().any(|fd| fd == open.to_string());
        assert!(sees(&mut std::process::Command::new("sh")));
        assert!(!sees(own_fds_only(&mut std::process::Command::new("sh"))));
        assert!(own_fds_only(&mut std::process::Command::new("/nonexistent-program")).spawn().is_err());
    }

    #[test]
    fn popup_address_keeps_the_end_of_the_host() {
        assert_eq!(popup_address("https://accounts.google.com/ServiceLogin?x=1", 30.0), "accounts.google.com");
        assert_eq!(popup_address("http://127.0.0.1:18765/a", 23.0), "Not secure · 127.0.0.1:18765");
        assert_eq!(popup_address("http://127.0.0.1:18765/a", 13.0), "127.0.0.1:18765");
        assert_eq!(popup_address("https://accounts.google.com.mmmmmmmmmmmmmmmmmmmm.evil.example/", 14.0), "…mmmm.evil.example");
        assert_eq!(popup_address("https://accounts.google.com@evil.example/", 30.0), "evil.example");
        assert_eq!(popup_address("https://g\u{43e}\u{43e}gle.com/", 30.0), "xn--ggle-55da.com");
        assert_eq!(popup_address("", 30.0), "about:blank");
        assert_eq!(popup_address("data:text/html,accounts.google.com", 30.0), "data: page");
    }
    #[test]
    fn popover_view_ends_on_the_cards_last_pixel() {
        // Measured at 1.2: card edges 385.00 / 165.74 / 486.02 CSS px.
        assert_eq!(popover_dip(462, 1.2), 385);
        assert_eq!(popover_dip(198, 1.2), 165);
        assert_eq!(popover_dip(583, 1.2), 486);
        for scale in [1.0, 1.1, 1.2, 1.25, 1.5, 2.0] {
            for px in 50..900 {
                let dip = popover_dip(px, scale);
                assert!(((dip as f64) * scale).round() as i32 <= px);
                assert!((((dip + 1) as f64) * scale).round() as i32 > px);
            }
        }
    }

    #[test]
    fn unrecorded_extension_folders_are_unknown() {
        let root = std::env::temp_dir().join(format!("browsella-ext-test-{}", std::process::id()));
        for name in ["known", "dropped"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("manifest.json"), r#"{"name":"x","version":"1","manifest_version":3}"#).unwrap();
        }
        // The session may store a non-canonical path for a known folder.
        let known = vec![format!("{}/./known", root.display())];
        let unknown = super::unknown_extensions(&root, &known);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(unknown.len(), 1);
        assert!(unknown[0].ends_with("dropped"));
    }

    #[test]
    fn imported_host_only_cookies_keep_no_domain() {
        assert_eq!(imported_cookie_domain("github.com"), "");
        assert_eq!(imported_cookie_domain(".github.com"), ".github.com");
    }

    #[test]
    fn stop_processes_waits_and_escalates() {
        use std::process::Command;
        let polite = Command::new("sleep").arg("30").spawn().unwrap();
        // Ignores SIGTERM: only the SIGKILL fallback stops it.
        let stubborn = Command::new("sh").args(["-c", "trap '' TERM; while :; do sleep 0.1; done"]).spawn().unwrap();
        let pids = [polite.id() as i32, stubborn.id() as i32];
        std::thread::sleep(std::time::Duration::from_millis(200));
        let start = std::time::Instant::now();
        super::stop_processes(&pids, std::time::Duration::from_millis(500));
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        for pid in pids {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            assert!(stat.is_empty() || stat.rsplit_once(") ").unwrap().1.starts_with('Z'), "{pid} still running");
        }
    }

    #[test]
    fn web_url_rejects_other_schemes() {
        assert!(web_url("browsella://start/").is_none());
        assert!(web_url("chrome-extension://abc/popup.html").is_none());
        assert_eq!(web_url("example.com").unwrap().as_str(), "https://example.com/");
        assert_eq!(web_url("localhost:3000").unwrap().as_str(), "http://localhost:3000/");
    }

    #[test]
    fn tab_menu_kind_parses_strictly() {
        assert_eq!(tab_menu_anchor("tabmenu:12:340:48"), Some((340, 48)));
        assert_eq!(tab_menu_anchor("tabmenu:12:340"), None);
        assert_eq!(tab_menu_anchor("tabmenu:x:1:2"), None);
        assert_eq!(tab_menu_anchor("more"), None);
        assert_eq!(tab_menu_anchor("tabpreview:3:10:20"), Some((10, 20)));
        assert!(passive_popover("tabpreview:3:10:20") && passive_popover("suggestions") && !passive_popover("tabmenu:3:10:20"));
    }

    #[test]
    fn typed_urls_keep_http_for_local_hosts() {
        assert_eq!(web_url("127.0.0.1:8765").unwrap().as_str(), "http://127.0.0.1:8765/");
        assert_eq!(web_url("localhost:3000/x").unwrap().as_str(), "http://localhost:3000/x");
        assert_eq!(web_url("example.com").unwrap().as_str(), "https://example.com/");
        assert_eq!(web_url("https://127.0.0.1/").unwrap().as_str(), "https://127.0.0.1/");
        assert!(web_url("user:pw@example.com").is_none());
        assert_eq!(web_url("web.archive.org/web/2020/https://example.com").unwrap().as_str(),
            "https://web.archive.org/web/2020/https://example.com");
    }

    #[test]
    fn os_crypt_key_peanuts_vector() {
        assert_eq!(chromium_os_crypt_key("peanuts").to_vec(), hex_decode("fd621fe5a2b402539dfa147ca9272778").unwrap());
    }

    #[test]
    fn decrypt_v10_password_blob() {
        let keys = vec![chromium_os_crypt_key("peanuts")];
        assert_eq!(
            chromium_decrypt_to_string(&keys, "76313036aca3f7b25f230e4b51d6bf0f0350f7c640f58fae23c6e5aeaa2abd4be98a6b").as_deref(),
            Some("test-password-123")
        );
    }

    #[test]
    fn decrypt_v11_cookie_blob_with_host_prefix() {
        let keys = vec![chromium_os_crypt_key("peanuts")];
        assert_eq!(
            chromium_decrypt_cookie_value(&keys, "7631311bb654833fa6f8a731528db92d657dc37c87544a81ba7875d0681273543b4e4fe2d2a358f43851864ec05c4eb95c9b799a4cc3c54c0de75d820c71d3bd5e0c4a", ".example.com").as_deref(),
            Some("cookie-value-abc")
        );
    }
}

#[cfg(test)]
mod desktop_tests {
    use super::*;

    #[test]
    fn stale_private_profiles_are_swept() {
        let root = std::env::temp_dir().join(format!("browsella-sweep-{}", std::process::id()));
        for d in ["private-11", "private-22", "privately", "Default"] { std::fs::create_dir_all(root.join(d).join("Cookies")).unwrap(); }
        assert_eq!(sweep_private_profiles(&root, "private-", |pid| pid == 22), 1);
        assert!(!root.join("private-11").exists() && root.join("private-22").exists());
        assert!(root.join("privately").exists() && root.join("Default").exists());
        // In memory: only its owner may look in, and a folder somebody else made first is not used.
        let dir = memory_profile(&root).unwrap();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&dir).unwrap().permissions()) & 0o777, 0o700);
        assert!(memory_profile(&root).is_none());
        assert_eq!(sweep_private_profiles(&root, MEMORY_PROFILE, |_| false), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn old_launchers_lose_only_the_forced_platform() {
        let dir = std::env::temp_dir().join(format!("browsella-unforce-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| dir.join(name);
        std::fs::write(file("browsella-app-a.desktop"), "[Desktop Entry]\nExec=/opt/B --ozone-platform=x11 --browsella-app-id=a\nX-Browsella-App-Id=a\n").unwrap();
        std::fs::write(file("browsella.desktop"), "[Desktop Entry]\nName=--ozone-platform=x11\nExec=/opt/B --ozone-platform=x11 %U\n").unwrap();
        std::fs::write(file("other.desktop"), "[Desktop Entry]\nExec=/opt/other --ozone-platform=x11\n").unwrap();
        assert_eq!(desktop::unforce_launchers(&dir), 2);
        let read = |name: &str| std::fs::read_to_string(file(name)).unwrap();
        assert_eq!(read("browsella-app-a.desktop"), "[Desktop Entry]\nExec=/opt/B --browsella-app-id=a\nX-Browsella-App-Id=a\n");
        assert_eq!(read("browsella.desktop"), "[Desktop Entry]\nName=--ozone-platform=x11\nExec=/opt/B %U\n");
        assert_eq!(read("other.desktop"), "[Desktop Entry]\nExec=/opt/other --ozone-platform=x11\n");
        assert_eq!(desktop::unforce_launchers(&dir), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn optional_command_fields_may_be_omitted_or_null() {
        let accept = |v: serde_json::Value| serde_json::from_value::<Command>(v.clone()).ok().is_some_and(|c| command_round_trips(&c, v));
        assert!(accept(json!({"type": "splitView"})));
        assert!(accept(json!({"type": "splitView", "id": 3})));
        assert!(accept(json!({"type": "toggleBookmark", "url": "https://a.example/"})));
        assert!(accept(json!({"type": "toggleBookmark", "url": "https://a.example/", "title": null})));
        assert!(accept(json!({"type": "toggleBookmark", "url": "https://a.example/", "title": "A"})));
        // A sign-in card's answer carries the password; other answers don't.
        assert!(accept(json!({"type": "answer", "id": 1, "ok": true, "text": "diver", "item": 0, "secret": "kelp"})));
        assert!(accept(json!({"type": "answer", "id": 1, "ok": false, "text": "", "item": 0})));
        // A whole scale arrives as `1` from JavaScript and serializes back as `1.0`: every card stayed 0x0.
        assert!(accept(json!({"type": "popoverSize", "width": 418, "height": 148, "scale": 1})));
        assert!(accept(json!({"type": "popoverSize", "width": 418, "height": 148, "scale": 1.25})));
        // Smuggled fields are still refused.
        assert!(!accept(json!({"type": "splitView", "id": 3, "evil": 1})));
        assert!(!accept(json!({"type": "splitView", "evil": null, "x": 1})));
    }

    #[test]
    fn app_scope_routing_keeps_sign_in_flows_inside_the_app() {
        let scope = "https://github.com/";
        // A clicked link to another site leaves for the browser.
        assert!(app_leaves_scope(scope, "https://github.com/x/y", "https://docs.github.com/en", true, false));
        // In-scope links, redirects (OAuth/IdP hops) and script navigations stay.
        assert!(!app_leaves_scope(scope, "https://github.com/x", "https://github.com/notifications", true, false));
        assert!(!app_leaves_scope(scope, "https://github.com/login", "https://accounts.example/oauth", true, true));
        assert!(!app_leaves_scope(scope, "https://github.com/login", "https://accounts.example/oauth", false, false));
        // Once outside scope (mid sign-in), clicks there stay in the window.
        assert!(!app_leaves_scope(scope, "https://accounts.example/consent", "https://accounts.example/next", true, false));
        // Non-web targets are not routed to the browser.
        assert!(!app_leaves_scope(scope, "https://github.com/", "mailto:a@b.example", true, false));
        // Sign-in links stay; sharing the app's address elsewhere is no sign-in.
        for to in ["https://accounts.example/auth?client_id=1&redirect_uri=https%3A%2F%2Fauth.example%2Fcb", "https://sso.example/?SAMLRequest=abc",
            "https://accounts.example/login?continue=https://github.com/x"] { assert!(!app_leaves_scope(scope, "https://github.com/x", to, true, false), "{to}"); }
        for to in ["https://share.example/?url=https://github.com/x", "https://accounts.example/login?next=https://other.example/", "https://a.example/?client_id=1"] {
            assert!(app_leaves_scope(scope, "https://github.com/x", to, true, false), "{to}");
        }
    }


    #[test]
    fn popup_fits_both_margins_and_recovers_on_resize() {
        assert_eq!(popup_width(EXT_POPUP_WIDTH, 1080), 472);
        assert_eq!(popup_width(EXT_POPUP_WIDTH, 480), 464);
        assert_eq!(popup_width(1200, 700), 684);
        assert_eq!(popup_width(1200, 1080), 800);
        assert_eq!(popup_width(365, 480), 365);
    }

    #[test]
    fn cold_search_waits_for_presentation_and_document_in_either_order() {
        let search = "https://duckduckgo.com/?q=two%20words&ia=web";
        for (visible, current) in [(false, START), (true, ""), (true, "about:blank")] {
            let mut pending = Some(search);
            assert_eq!(take_startup_link(&mut pending, visible, current, false), None);
            assert_eq!(take_startup_link(&mut pending, true, "browsella://start/", false), Some(search));
            assert_eq!(take_startup_link(&mut pending, true, START, true), None);
        }
        let mut pending = Some(search);
        assert_eq!(take_startup_link(&mut pending, true, "", true), Some(search));
        let mut pending = Some(search);
        assert_eq!(take_startup_link(&mut pending, true, "https://example.org/", true), None);
        assert!(pending.is_none());
    }

    #[test]
    fn desktop_relaunch_preserves_search_and_rejects_non_web_arguments() {
        let search = "https://duckduckgo.com/?q=one%20two&ia=web#results";
        let page = std::env::temp_dir().join(format!("browsella-test-{}.html", std::process::id()));
        std::fs::write(&page, "<p>hi").unwrap();
        let file = Url::from_file_path(page.canonicalize().unwrap()).unwrap().to_string();
        let args = ["--incognito", search, "file:///tmp/no-such-browsella-file", "javascript:alert(1)",
            "browsella://chrome/", "https://user@example.com/", "http://example.com/a", page.to_str().unwrap(), &file];
        assert_eq!(desktop_urls(args.map(str::to_owned)), [search, "http://example.com/a", &file, &file]);
        let _ = std::fs::remove_file(&page);
        assert!(desktop_urls(Vec::new()).is_empty());
    }

    #[test]
    fn kde_uses_native_cache_and_verifies_both_services() {
        let calls = RefCell::new(Vec::new());
        let result = desktop_default(true, true, |tool, args| {
            calls.borrow_mut().push(format!("{} {}", tool, args.join(" ")));
            Some(if args == ["--get"] { "browsella.desktop\nbrowsella.desktop".into() } else { String::new() })
        });
        assert_eq!(result, "default");
        let calls = calls.into_inner();
        assert_eq!(calls[1], "browsella-kde --set");
        assert_eq!(calls[2], "xdg-mime default browsella.desktop text/html");
        assert!(calls[3].contains("--notify browsella.desktop"));
        assert_eq!(calls[4], "kbuildsycoca6 --noincremental");
        assert_eq!(calls[5], "browsella-kde --get");
        assert_eq!(desktop_default(false, true, |tool, args| {
            assert_eq!((tool, args), ("browsella-kde", &["--get"][..]));
            Some("other.desktop\nbrowsella.desktop".into())
        }), "other");
        assert_eq!(desktop_default(true, true, |_, _| Some("other.desktop".into())), "unverified");
        assert_eq!(desktop_default(false, true, |tool, _| (tool == "xdg-mime").then(|| BROWSER_ENTRY.into())), "default");
    }

    #[test]
    fn reads_both_handlers_without_changing_defaults() {
        let result = browser_default(false, |tool, args| {
            assert_eq!(tool, "xdg-mime");
            assert_eq!(&args[..2], &["query", "default"]);
            Some(if args[2] == WEB_SCHEMES[0] { BROWSER_ENTRY } else { "other.desktop" }.into())
        });
        assert_eq!(result, "other");
    }

    #[test]
    fn verifies_defaults_and_handles_missing_desktop_tools() {
        assert_eq!(browser_default(true, |_, _| None), "unverified");
        assert_eq!(browser_default(true, |_, _| Some("other.desktop".into())), "unverified");
        for backend in ["gio", "xdg-mime", "xdg-settings"] {
            let changed = RefCell::new(Vec::new());
            let result = browser_default(true, |tool, args| {
                if tool != backend { return None; }
                let name = args.iter().find(|arg| arg.starts_with("x-scheme-handler/")).unwrap_or(&"web").to_string();
                if args.contains(&BROWSER_ENTRY) {
                    changed.borrow_mut().push(name);
                    return Some(String::new());
                }
                let id = if changed.borrow().contains(&name) { BROWSER_ENTRY } else { "other.desktop" };
                Some(if tool == "gio" { format!("Default application for {name}: {id}\n") } else { id.into() })
            });
            assert_eq!(result, "default", "{backend}");
        }
    }

    #[test]
    fn desktop_entry_quotes_executable_and_accepts_links() {
        let simple = browser_entry(std::path::Path::new("/opt/Browsella-0.1.AppImage")).unwrap();
        assert!(simple.contains("Exec=/opt/Browsella-0.1.AppImage %U"));
        assert!(!simple.contains("StartupWMClass") && simple.contains("\nIcon=browsella\n"));
        // The generated entry must pass desktop-file-validate like the packaged one.
        if std::process::Command::new("desktop-file-validate").arg("--help").output().is_ok_and(|o| o.status.success()) {
            for exe in ["/opt/Browsella-0.1.AppImage", "/opt/My Browser/App%1"] {
                let file = std::env::temp_dir().join(format!("browsella-{}-{}.desktop", std::process::id(), exe.len()));
                std::fs::write(&file, browser_entry(std::path::Path::new(exe)).unwrap()).unwrap();
                let out = std::process::Command::new("desktop-file-validate").arg(&file).output().unwrap();
                let _ = std::fs::remove_file(&file);
                assert!(out.status.success() && out.stdout.is_empty(), "{}", String::from_utf8_lossy(&out.stdout));
            }
        }
        let entry = browser_entry(std::path::Path::new("/opt/My Browser/App%1")).unwrap();
        assert!(entry.contains("Exec=\"/opt/My Browser/App%%1\" %U\n"));
        assert!(browser_entry(std::path::Path::new("/opt/bad\nName=Bad")).is_none());
        let cmd = serde_json::json!({"type": "defaultBrowser", "set": true});
        let parsed: Command = serde_json::from_value(cmd.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), cmd);
    }

    #[test]
    fn page_and_popup_geometry_round_trips() {
        for (x, y, w, h) in [(0,99,1080,1770), (751,89,319,441), (235,99,845,1770)] {
            assert_eq!(unpack_rect(rect_key(x,y,w,h)), (x,y,w,h));
        }
    }
}
