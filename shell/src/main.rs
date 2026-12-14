// SPDX-License-Identifier: GPL-3.0-or-later
#![recursion_limit = "256"] // the state message is one long json!
mod privacy;
mod updater;
mod reader_view;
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
const POPOVER_KINDS: [&str; 7] = ["more", "extensions", "bookmarks", "history", "downloads", "suggestions", "siteinfo"];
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

/// Most-visited hosts, published for the scheme handler (which runs off the
/// UI thread and cannot borrow `SHELL`).
#[derive(Clone)]
#[derive(Serialize)]
struct TopSite { url: String, title: String, host: String, count: u32 }
static TOP_SITES: Mutex<Vec<TopSite>> = Mutex::new(Vec::new());
/// Host -> favicon, published for the start page (which runs off the UI thread).
static HOST_FAVICONS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
// Match the chrome renderer's default before it can read local storage.
static START_THEME: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(4);

fn start_theme_name() -> &'static str {
    match START_THEME.load(Ordering::Relaxed) {
        1 => "sepia",
        2 => "gray",
        3 => "night",
        4 => "midnight",
        _ => "light",
    }
}

fn apply_start_theme(frame: &Frame) {
    let script = format!("if (location.hostname === 'start' && location.protocol === 'browsella:') document.documentElement.dataset.theme = '{}';", start_theme_name());
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
}

fn publish_favicons(favicons: &BTreeMap<String, String>) {
    if let Ok(mut slot) = HOST_FAVICONS.lock() { *slot = favicons.clone(); }
}
/// The start page's background and search form, published by the chrome view
/// and injected into start.html (which runs no script of its own).
static START_APPEARANCE: Mutex<Option<StartAppearance>> = Mutex::new(None);
/// Opaque cleared-surface colour for start views (per-wallpaper average;
/// see appearance_bg_color), kept in step with appearance/theme changes.
static START_BG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xff444d59);
/// Explicit settled start-photo geometry (background-size/position px)
/// published by the chrome view; applied live to start tabs and injected
/// on load, so the photo layer does not re-raster on sidebar toggles.
static START_GEOMETRY: Mutex<Option<(String, String)>> = Mutex::new(None);
/// Device scale (x1000) of the window, for the start page's zoom rules.
static START_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// CSS that sets the start background's counter-zoom from the page's
/// resolution (device scale x page zoom) in the same frame as the zoom;
/// a shell-side --page-zoom update lands a few frames later (the jump).
fn start_zoom_rules(scale: f64) -> String {
    if scale <= 0.0 { return String::new(); }
    let mut levels: Vec<u32> = (3..=50).map(|n| n * 10).collect();
    levels.extend([25, 33, 67, 75, 125, 175, 250]);
    levels.sort_unstable();
    levels.dedup();
    let mut css = String::from("<style>");
    for (i, level) in levels.iter().enumerate() {
        let lo = if i == 0 { 0.0 } else { f64::from(levels[i - 1] + level) / 200.0 };
        let hi = levels.get(i + 1).map_or(99.0, |next| f64::from(level + next) / 200.0);
        css.push_str(&format!("@media (min-resolution:{:.4}dppx) and (max-resolution:{:.4}dppx){{.start-bg{{--css-zoom:{}}}}}",
            lo * scale, hi * scale, f64::from(*level) / 100.0));
    }
    css.push_str("</style>");
    css
}
static START_SHORTCUTS: Mutex<Vec<session::Bookmark>> = Mutex::new(Vec::new());
/// Last rendered start page (key -> bytes): re-rendering re-read template +
/// rebuilt markup + wrote a temp file on every start load/reload sweep.
static START_CACHE: Mutex<Option<(String, Vec<u8>)>> = Mutex::new(None);

fn publish_start_shortcuts(items: &[session::Bookmark]) {
    if let Ok(mut slot) = START_SHORTCUTS.lock() { *slot = items.to_vec(); }
}

fn escape_html(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&#39;")
}

fn refresh_top_sites(history: &[Visit]) {
    let mut hosts: BTreeMap<String, (String, String, u32)> = BTreeMap::new();
    for visit in history {
        let Ok(url) = Url::parse(&visit.url) else { continue };
        let Some(host) = url.host_str() else { continue };
        if host.is_empty() { continue; }
        let entry = hosts.entry(host.to_owned())
            .or_insert_with(|| (visit.url.clone(), visit.title.clone().unwrap_or_else(|| host.to_owned()), 0));
        entry.2 = entry.2.saturating_add(visit.count.max(1));
    }
    let mut sites: Vec<TopSite> = hosts.into_iter()
        .map(|(host, (url, title, count))| TopSite { url, title, host, count })
        .collect();
    sites.sort_by(|left, right| right.count.cmp(&left.count));
    sites.truncate(8);
    if let Ok(mut slot) = TOP_SITES.lock() { *slot = sites; }
}

/// Render the static start page with the most-visited hosts injected.
/// Renders are cached by (theme, appearance, geometry, sites, shortcuts,
/// favicon signature) and streamed from memory.
fn start_stream(root: &std::path::Path) -> Option<StreamReader> {
    static TEMPLATE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let template = TEMPLATE.get_or_init(|| std::fs::read_to_string(root.join("start.html")).unwrap_or_default());
    if template.is_empty() { return None; }
    let sites = TOP_SITES.lock().ok().map(|sites| sites.clone()).unwrap_or_default();
    let pinned = START_SHORTCUTS.lock().ok().map(|items| items.clone()).unwrap_or_default();
    let theme = start_theme_name();
    let appearance = START_APPEARANCE.lock().ok().and_then(|value| value.clone()).unwrap_or_default();
    let image = if appearance.image.is_empty() { "none".to_owned() } else { appearance.image.clone() };
    let filter = if appearance.filter.is_empty() { "none".to_owned() } else { appearance.filter.clone() };
    let (geom_size, geom_position) = START_GEOMETRY.lock().ok().and_then(|value| value.clone())
        .map(|(size, position)| (size, position))
        .unwrap_or_else(|| (appearance.size.clone(), appearance.position.clone()));
    let favicon_sig = HOST_FAVICONS.lock().map(|m| (m.len(), m.values().map(|v| v.len()).sum::<usize>())).unwrap_or_default();
    let scale_milli = START_SCALE.load(Ordering::Relaxed);
    let cache_key = serde_json::to_string(&(theme, &appearance, &geom_size, &geom_position, &sites, &pinned, favicon_sig, scale_milli)).unwrap_or_default();
    if let Ok(slot) = START_CACHE.lock() {
        if let Some((key, bytes)) = slot.as_ref() {
            if *key == cache_key {
                let mut handler = ByteReadHandler::new(Arc::new(Mutex::new(ByteStream::new(bytes.clone()))));
                return stream_reader_create_for_handler(Some(&mut handler));
            }
        }
    }
    let mut picks: Vec<(String, String, String)> = pinned.into_iter().map(|item| {
        let host = Url::parse(&item.url).ok().and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        (item.url, item.title, host)
    }).collect();
    for site in sites {
        if picks.len() >= 8 { break; }
        // Internal pages (the start page itself) are not destinations.
        if web_url(&site.url).is_none() || picks.iter().any(|(url, _, _)| url == &site.url) { continue; }
        picks.push((site.url, site.title, site.host));
    }
    let recents = if picks.is_empty() {
        "<p class=\"empty\">Sites you visit will appear here. To keep a site here, add it under Settings → Start Page.</p>".to_owned()
    } else {
        let mut markup = String::from("<h2 class=\"recents-title\">Jump back in</h2><div class=\"sites\">");
        for (url, title, raw_host) in picks {
            let host = escape_html(&raw_host);
            let title = escape_html(&title);
            let url = escape_html(&url);
            let initial = title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
            let icon = HOST_FAVICONS.lock().ok().and_then(|map| map.get(&raw_host).cloned());
            let mark = match icon {
                Some(source) if source.starts_with("data:image/") =>
                    format!("<img class=\"favicon\" src=\"{}\" alt=\"\" />", escape_html(&source)),
                _ => format!("<span class=\"badge\" aria-hidden=\"true\">{initial}</span>"),
            };
            markup.push_str(&format!(
                "<a class=\"site\" href=\"{url}\" title=\"{title}\">{mark}\
                 <span class=\"meta\"><span class=\"site-title\">{title}</span><span class=\"site-host\">{host}</span></span></a>"
            ));
        }
        markup.push_str("</div>");
        markup
    };
    // The chrome draws the same photo inside its toolbar/sidebar strips, offset
    // to the page's origin, so the glass there blurs exactly what the page shows.
    let background = if appearance.background != "transparent" || image != "none" {
        format!(
            "{rules}<style>::-webkit-scrollbar-track{{background:#{track:06x}}}</style><div class=\"start-bg{art}\" aria-hidden=\"true\"><div class=\"start-bg-image\" style=\"background-color:{colour};background-image:{image};background-size:{size};background-position:{position};filter:{filter}\"></div><div class=\"start-bg-dim\" style=\"opacity:{dim}\"></div></div>",
            rules = start_zoom_rules(f64::from(scale_milli) / 1000.0),
            track = START_BG.load(Ordering::Relaxed) & 0xff_ffff, // the photo ends at the scrollbar: white showed there
            art = if image == "none" { "" } else { " has-image" },
            colour = escape_html(&appearance.background),
            // Quotes in url("...") would end the attribute if left raw.
            image = escape_html(&image),
            filter = escape_html(&filter),
            size = escape_html(&geom_size),
            position = escape_html(&geom_position),
            dim = f64::from(appearance.overlay) / 100.0,
        )
    } else {
        String::new()
    };
    let search = if appearance.search_action.is_empty() {
        "<p class=\"start-hint\">Type in the address bar to search or open a site.</p>".to_owned()
    } else {
        format!(
            "<form class=\"search\" action=\"{action}\" method=\"get\" role=\"search\">\
             <svg class=\"search-icon\" viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"11\" cy=\"11\" r=\"7\"/><path d=\"m20 20-4-4\"/></svg>\
             <input type=\"search\" name=\"{param}\" placeholder=\"Search the web\" aria-label=\"Search the web\" autocomplete=\"off\" spellcheck=\"false\" required />\
             <button type=\"submit\" aria-label=\"Search\"><svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M5 12h13m-6-6 6 6-6 6\"/></svg></button>\
             </form><p class=\"start-hint\">Search from here or the address bar above.</p>",
            action = escape_html(&appearance.search_action),
            param = escape_html(&appearance.search_param),
        )
    };
    let tone_attr = if appearance.tone.is_empty() { String::new() } else { format!(" data-tone=\"{}\"", escape_html(&appearance.tone)) };
    let accent_style = if appearance.accent.is_empty() { String::new() } else { format!("<style>:root{{--accent:{};}}</style>", escape_html(&appearance.accent)) };
    // Preload the wallpaper so its decode lands before first paint on
    // tab create/switch (otherwise the cleared average colour flashes).
    let preload = image.strip_prefix("url(\"").and_then(|s| s.strip_suffix("\")"))
        .filter(|p| p.starts_with("media/") || p.starts_with("/media/"))
        .map(|p| format!("<link rel=\"preload\" as=\"image\" href=\"{}\">", escape_html(p)))
        .unwrap_or_default();
    let html = template
        .replace("<html lang=\"en\">", &format!("<html lang=\"en\" data-theme=\"{theme}\"{tone_attr}>"))
        .replace("</head>", &format!("{accent_style}{preload}</head>"))
        .replace("<!-- start-bg -->", &background)
        .replace("<!-- start-search -->", &search)
        .replace("<!-- most-used -->", &recents);
    let bytes = html.into_bytes();
    if let Ok(mut slot) = START_CACHE.lock() { *slot = Some((cache_key, bytes.clone())); }
    let mut handler = ByteReadHandler::new(Arc::new(Mutex::new(ByteStream::new(bytes))));
    stream_reader_create_for_handler(Some(&mut handler))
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

/// Work queued by CEF callbacks that need `&mut Shell`.
///
/// CEF can invoke load/find/title handlers re-entrantly from inside a CEF API
/// call made while `dispatch()` already holds `SHELL` (for example a new tab
/// starting to load during layout). Mutating the shell
/// directly there would panic with "RefCell already borrowed". Queue the
/// mutation and apply it once no borrow is active.
thread_local! {
    /// Browser ids of tabs the user closed. Their DoClose must not fall
    /// through to the window close handler (that would close the app).
    pub(crate) static CLOSING_TABS: RefCell<std::collections::BTreeSet<i32>> = RefCell::new(std::collections::BTreeSet::new());
}

pub(crate) enum Pending {
    DesktopLaunch(Vec<String>),
    ShowDownloads,
    PopoverLoaded,
    /// Show the card `asks` just queued.
    Ask(String),
    /// A tab dropped its dialogs (it navigated).
    AskGone(i32),
    /// A tab's main frame started loading: match its cleared colour to it.
    PageBase(i32, bool),
    TabClosed(i32),
    /// The page agreed (or the user did): close this tab.
    CloseTab(i32),
    /// Show "Leave this page?" for a tab.
    AskLeave(i32, leave::Closing),
    /// Every page agreed to the window closing, or one was just let go.
    CloseWindow(leave::Closing),
    /// A tab shows another address: the saved tabs are out of date.
    TabsChanged,
    Visit { tab: i32, url: String, title: Option<String> },
    /// The store page's install button.
    InstallExtension(String),
    CloseExtPopup(i32),
    ResizeExtPopup(i32, i32, i32),
    ExtPopupLoaded(i32),
    /// A `window.open` popup whose native window was cancelled; open as a tab.
    OpenPopupTab { url: String, foreground: bool, current: bool, opener: i32 },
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

/// The header above a pop-up's page, with the page's last committed URL.
struct PopupAddress { popup: BrowserView, bar: BrowserView, overlay: OverlayController, height: i32, scale: f64, controls: bool, url: String }
/// Browser ids of those headers: pages are served on the IO thread.
static POPUP_BARS: Mutex<std::collections::BTreeSet<i32>> = Mutex::new(std::collections::BTreeSet::new());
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

/// True for a browser in a pop-up window rather than a tab.
fn is_popup(id: i32) -> bool {
    POPUP_ADDRESSES.with_borrow(|all| all.iter().any(|entry| entry.popup.browser().is_some_and(|b| b.identifier() == id)))
}

/// Redraws the header of every pop-up `pick` accepts; `pick` may update its URL.
fn refresh_popup_addresses(pick: impl Fn(&mut PopupAddress) -> bool) {
    let vars = SHELL.with(|cell| cell.try_borrow().ok().and_then(|slot| slot.as_ref().map(|shell| shell.appearance_vars.clone()))).unwrap_or_default();
    let background = START_APPEARANCE.lock().ok().and_then(|slot| slot.clone());
    POPUP_ADDRESSES.with(|cell| if let Ok(mut all) = cell.try_borrow_mut() { for entry in all.iter_mut() {
        if !pick(entry) { continue; }
        let Some(window) = entry.popup.window() else { continue };
        let Some(frame) = entry.bar.browser().and_then(|b| b.main_frame()) else { continue };
        let width = window.client_area_bounds_in_screen().width.max(1);
        entry.overlay.set_bounds(Some(&Rect { x: 0, y: 0, width, height: entry.height }));
        // What the logo, shield, padding and window buttons leave for the name.
        // A narrow window keeps only Close (see .popup-bar in style.css).
        let wide = f64::from(width) / entry.scale;
        let room = wide - if !entry.controls { 100.0 } else if wide < 340.0 { 142.0 } else { 206.0 };
        let detail = json!({
            "site": popup_address(&entry.url, room / 13.0), "secure": entry.url.starts_with("https://"),
            "maximized": window.is_maximized() != 0, "controls": entry.controls, "narrow": wide < 340.0, "theme": start_theme_name(), "vars": vars,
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
            let action = match url.strip_prefix(POPUP_BAR) {
                Some("") => return 0,
                Some("minimize") => WindowAction::Minimize,
                Some("maximize") => WindowAction::ToggleMaximize,
                Some("close") => WindowAction::Close,
                _ => return 1,
            };
            if let Some(window) = self.popup.window() { post_task(ThreadId::UI, Some(&mut PerformWindowAction::new(window, action))); }
            1
        }
    }
}

wrap_drag_handler! {
    struct PopupBarDrag { popup: BrowserView }
    impl DragHandler {
        fn on_draggable_regions_changed(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, regions: Option<&[DraggableRegion]>) {
            if let Some(window) = self.popup.window() { window.set_draggable_regions(regions); }
        }
    }
}

wrap_client! {
    struct PopupBarClient { popup: BrowserView }
    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(PopupBarLife::new()) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(PopupBarLoad::new(self.popup.clone())) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(PopupBarNavigation::new(self.popup.clone())) }
        fn drag_handler(&self) -> Option<DragHandler> { Some(PopupBarDrag::new(self.popup.clone())) }
    }
}

wrap_window_delegate! {
    struct PopupWindow { popup: BrowserView, width: i32, height: i32, frameless: bool }
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size { Size { width: self.width, height: self.height } }
    }
    impl PanelDelegate {}
    impl WindowDelegate {
        fn linux_window_properties(&self, _w: Option<&mut Window>, properties: Option<&mut LinuxWindowProperties>) -> i32 {
            // Browsella's taskbar entry and logo, not Chromium's.
            let Some(properties) = properties else { return 0 };
            set_window_identity(properties);
            1
        }
        fn is_frameless(&self, _w: Option<&mut Window>) -> i32 { self.frameless as i32 }
        fn can_resize(&self, _w: Option<&mut Window>) -> i32 { 1 }
        fn can_close(&self, _w: Option<&mut Window>) -> i32 { 1 }
        fn can_minimize(&self, _w: Option<&mut Window>) -> i32 { 1 }
        fn can_maximize(&self, _w: Option<&mut Window>) -> i32 { 1 }
        fn on_window_bounds_changed(&self, _w: Option<&mut Window>, _bounds: Option<&Rect>) {
            refresh_popup_addresses(|entry| entry.popup.is_same(Some(&mut View::from(&self.popup))) != 0);
        }
        fn on_window_destroyed(&self, _w: Option<&mut Window>) {
            POPUP_ADDRESSES.with_borrow_mut(|all| all.retain(|entry| entry.popup.is_same(Some(&mut View::from(&self.popup))) == 0));
        }
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            if let Some(mut icon) = window_icon_image() {
                window.set_window_icon(Some(&mut icon));
                window.set_window_app_icon(Some(&mut icon));
            }
            let (parent, scale) = peek(|slot| slot.as_ref().map(|sh| (sh.window.bounds(), sh.ui_scale()))).unzip();
            let scale = scale.unwrap_or(1.1);
            // Who the page belongs to, in a view of its own the page cannot draw over.
            let strip = (44.0 * scale).round() as i32;
            let layout = window.set_to_box_layout(Some(&BoxLayoutSettings {
                horizontal: 0,
                cross_axis_alignment: cef::sys::cef_axis_alignment_t::CEF_AXIS_ALIGNMENT_STRETCH.into(),
                inside_border_insets: Insets { top: strip, ..Default::default() },
                ..Default::default()
            }));
            window.set_background_color(window_bg_color());
            let popup = self.popup.clone();
            window.add_child_view(Some(&mut View::from(&popup)));
            if let Some(layout) = layout { layout.set_flex_for_view(Some(&mut View::from(&popup)), 1); }
            window.set_title(Some(&"Browsella".into()));
            // Centre on the browser window; the page keeps the size it asked for.
            // Never so narrow that the site's name would not fit.
            let (w, h) = (self.width.max((240.0 * scale) as i32), self.height + strip);
            match parent {
                Some(p) if p.width > 0 && p.height > 0 =>
                    window.set_bounds(Some(&Rect { x: p.x + (p.width - w) / 2, y: p.y + (p.height - h) / 2, width: w, height: h })),
                _ => window.center_window(Some(&Size { width: w, height: h })),
            }
            // Not activatable: the page keeps the keyboard.
            let bar = chrome_view(POPUP_BAR, PopupBarClient::new(popup.clone()));
            if let Some(overlay) = window.add_overlay_view(Some(&mut View::from(&bar)), DockingMode::CUSTOM, 0) {
                let url = popup.browser().and_then(|b| b.main_frame()).map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
                overlay.set_visible(1);
                POPUP_ADDRESSES.with_borrow_mut(|all| all.push(PopupAddress { popup: popup.clone(), bar, overlay, height: strip, scale, controls: self.frameless, url }));
            }
            window.show();
            refresh_popup_addresses(|entry| entry.popup.is_same(Some(&mut View::from(&self.popup))) != 0);
            popup.request_focus();
        }
    }
}

/// Largest DIP length whose device size, round(dip * scale) as CEF sizes
/// views, does not pass `px` device pixels.
fn popover_dip(px: i32, scale: f64) -> i32 {
    let mut dip = (px as f64 / scale).ceil() as i32;
    while dip > 1 && ((dip as f64) * scale).round() as i32 > px { dip -= 1; }
    dip.max(1)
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
    // Sign-in buttons often open a blank pop-up, then send it to the provider.
    if disposition == WindowOpenDisposition::NEW_POPUP && matches!(url.as_str(), "" | "about:blank") { return 0; }
    if url.is_empty() || url.len() > 8192 { return 1; }
    if !url.starts_with("https://") && !url.starts_with("http://") && !url.starts_with("chrome-extension://") {
        return 1;
    }
    // Scripted popups (window.open with size features: sign-in, payment)
    // need a real window so the page keeps its handle (window.opener,
    // postMessage, popup.closed). Let CEF create it.
    if disposition == WindowOpenDisposition::NEW_POPUP && !url.starts_with("chrome-extension://") { return 0; }
    // CEF can report one window.open twice (popup creation plus its first
    // navigation); collapse same-URL reports arriving together.
    let duplicate = LAST_POPUP.with_borrow(|last| {
        matches!(last.as_ref(), Some((at, previous)) if previous == &url
            && at.elapsed() < std::time::Duration::from_millis(750))
    });
    if duplicate { return 1; }
    LAST_POPUP.with_borrow_mut(|last| *last = Some((std::time::Instant::now(), url.clone())));
    defer(Pending::OpenPopupTab { url, foreground, current, opener });
    1
}

/// Strict command check: the command must re-serialize to exactly what the
/// UI sent (no smuggled fields), treating an omitted optional field and an
/// explicit null alike. Without that, `{"type":"splitView"}` was rejected
/// because `SplitView { id: None }` serializes as `"id":null`.
fn command_round_trips(command: &Command, sent: serde_json::Value) -> bool {
    fn strip(value: serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => serde_json::Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).collect()),
            other => other,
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
/// (and their redirects back) complete inside the app.
fn app_leaves_scope(scope: &str, from: &str, to: &str, gesture: bool, redirect: bool) -> bool {
    gesture && !redirect && web_url(to).is_some()
        && (from.is_empty() || web_app::in_scope(scope, from))
        && !web_app::in_scope(scope, to)
}

/// Open a URL in the main Browsella profile: a running instance takes it
/// as a new tab (on_already_running_app_relaunch), otherwise it starts.
fn open_in_browser(url: &str) -> bool {
    let Some(exe) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file())
        .or_else(|| std::env::current_exe().ok()) else { return false };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--ozone-platform=x11").arg(url)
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
            for event in events { apply_pending(shell, event); }
        }
    });
}

fn apply_pending(shell: &mut Shell, event: Pending) {
    match event {
        Pending::Ask(kind) => {
            // Refused (fullscreen, or already replaced): the page must not wait for it.
            if asks::kind().as_ref() == Some(&kind) && shell.set_popover(Some(kind)).is_none() { asks::cancel(); }
        }
        Pending::AskGone(tab) => {
            if asks::tab() == Some(tab) { let _ = shell.set_popover(None); }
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
                shell.site_permissions.insert(format!("{origin}|{kind}"), if allow { "allow" } else { "deny" }.to_owned());
            }
            while shell.site_permissions.len() > 200 { shell.site_permissions.pop_first(); }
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
            CLOSING_TABS.with_borrow_mut(|ids| { ids.remove(&id); });
            if let Some(pos) = shell.closing_tabs.iter().position(|(tab, _, _)| *tab == id) {
                let (_, view, overlay) = shell.closing_tabs.remove(pos);
                match overlay {
                    Some(overlay) => overlay.destroy(),
                    None => shell.content_panel.remove_child_view(Some(&mut View::from(&view))),
                }
            }
        }
        Pending::CloseTab(id) => {
            if let Some(index) = shell.tab_index(id) {
                let _ = shell.close_tab(index);
                let _ = shell.chrome_event("state"); // don't wait for the next poll
            }
        }
        Pending::AskLeave(id, closing) => {
            let Some(index) = shell.tab_index(id) else { return };
            // shortcut: one question at a time. Closing many tabs leaves the
            // other unsaved ones open, upgrade to a queue if that annoys.
            if asks::leaving() { return; }
            if index != shell.active {
                shell.active = index;
                shell.remember_tab(id);
                shell.show_active();
            }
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
            // Frame (re)loaded: corner vars set pre-navigation are gone and
            // patches were just injected: take the photo and lay out again.
            if shell.ext_popup.as_ref().and_then(|v| v.browser()).map(|b| b.identifier()) == Some(browser_id) {
                shell.ext_photo.set(None);
                shell.ext_bounds_key.set(-1);
                shell.layout_views();
                shell.sample_ext_photo();
                // Normally its first size report settles it sooner.
                shell.settle_ext(400);
            }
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
                shell.settle_ext(if late { 0 } else { 70 });
            }
            // Store the preferred size. Only layout clamps it to the current
            // window so widening the window restores the full popup.
            let width = width.clamp(25, 800);
            let height = height.clamp(25, 600);
            // Content measurement feeds the view size and vice versa: ignore
            // sub-pixel jitter so the popup cannot creep or oscillate.
            if width.abs_diff(shell.ext_popup_width) <= 2 && height.abs_diff(shell.ext_popup_height) <= 2 { return; }
            shell.ext_popup_width = width;
            shell.ext_popup_height = height;
            shell.layout_views();
        }
        Pending::OpenPopupTab { url, foreground, current, opener } => {
            if url.starts_with("chrome-extension://") {
                let id = url["chrome-extension://".len()..].split('/').next().unwrap_or("");
                if id.is_empty() || !shell.extensions.iter().any(|dir| extensions::read_extension_meta(dir).id == id) {
                    return;
                }
            } else if web_url(&url).is_none() {
                return;
            }
            if current {
                if let Some(frame) = shell.tabs.get(shell.active).and_then(|t| t.browser()).and_then(|b| b.main_frame()) {
                    frame.load_url(Some(&url.as_str().into()));
                }
                return;
            }
            if shell.tabs.len() >= 128 { return; }
            shell.add_tab(&url, RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
            let mut index = shell.tabs.len() - 1;
            // Like Chrome: right after the opener and the tabs it opened before.
            if let Some(from) = find_after(&shell.tabs, opener) {
                let opened_by = |t: &BrowserView| t.browser().is_some_and(|b| shell.openers.get(&b.identifier()) == Some(&opener));
                let mut to = from + 1;
                while to < index && opened_by(&shell.tabs[to]) { to += 1; }
                let to = to.max(shell.pinned_count());
                if let Some(id) = shell.tabs[index].browser().map(|b| b.identifier()) { shell.openers.insert(id, opener); }
                shell.move_tab(index, to);
                index = to;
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

fn favicon_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { Some("image/png") }
    else if bytes.starts_with(b"\xff\xd8\xff") { Some("image/jpeg") }
    else if bytes.starts_with(b"GIF8") { Some("image/gif") }
    else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" { Some("image/webp") }
    else if bytes.starts_with(b"\x00\x00\x01\x00") { Some("image/x-icon") }
    else if std::str::from_utf8(&bytes[..bytes.len().min(512)]).is_ok_and(|s| s.contains("<svg")) { Some("image/svg+xml") }
    else { None }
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

wrap_render_process_handler! {
    struct Renderer { router: Arc<RendererSideRouter> }
    impl RenderProcessHandler {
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
            if f.as_deref().is_some_and(ui_frame) {
                self.router.on_context_created(b.cloned(), f.cloned(), c.cloned());
            }
        }
        fn on_context_released(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, c: Option<&mut V8Context>) {
            self.router.on_context_released(b.cloned(), f.cloned(), c.cloned());
        }
        fn on_process_message_received(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, source: ProcessId, m: Option<&mut ProcessMessage>) -> i32 {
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
            SHELL.with(|cell| if let Ok(state) = cell.try_borrow() {
                if let Some(shell) = state.as_ref() {
                    if shell.frameless { shell.window.set_draggable_regions(regions); }
                }
            });
            drain_pending();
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

wrap_load_handler! {
    struct ExtPopupLoad;
    impl LoadHandler {
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            if !frame.as_ref().is_some_and(|f| f.is_main() != 0) { return; }
            if let Some(b) = browser.as_ref() { defer(Pending::ExtPopupLoaded(b.identifier())); }
            if let Some(frame) = frame {
                let prefix = serde_json::to_string(EXT_POPUP_HEIGHT_PREFIX).unwrap_or_else(|_| "\"\"".to_string());
                let script = include_str!("extension_popup.js")
                    .replace("__PREFERRED_WIDTH__", &EXT_POPUP_WIDTH.to_string())
                    .replace("__REPORT_PREFIX__", &prefix);
                frame.execute_java_script(Some(&CefString::from(script.as_str())), None, 0);
                let vars: Vec<(String, String)> = SHELL.with(|slot| slot.try_borrow().ok()
                    .and_then(|s| s.as_ref().map(|sh| sh.appearance_vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
                    .unwrap_or_default());
                if !vars.is_empty() {
                    let mut vs = String::new();
                    for (k, v) in &vars {
                        vs.push_str(&format!("document.documentElement.style.setProperty({}, {});",
                            serde_json::to_string(k).unwrap_or_default(), serde_json::to_string(v).unwrap_or_default()));
                    }
                    frame.execute_java_script(Some(&CefString::from(vs.as_str())), None, 0);
                }
            }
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
            // Re-entered from our own exit_fullscreen call: state is already set.
            SHELL.with(|cell| if let Ok(mut slot) = cell.try_borrow_mut() {
                if let Some(shell) = slot.as_mut() { shell.set_page_fullscreen(id, fullscreen != 0); }
            });
        }
        fn on_address_change(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            let (Some(browser), Some(frame), Some(url)) = (browser, frame, url) else { return };
            if frame.is_main() == 0 { return; }
            popup_went_to(browser.identifier(), &url.to_string());
            defer(Pending::TabsChanged); // in-page navigation has no load end
        }
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let (Some(browser), Some(title)) = (browser, title) {
                let title = title.to_string().chars().take(200).collect();
                TITLES.with_borrow_mut(|titles| { titles.insert(browser.identifier(), title); });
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
            }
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
    Navigate { input: String },
    Resize { height: i32, #[serde(default, skip_serializing_if = "Option::is_none")] overlay_height: Option<i32>, #[serde(default, skip_serializing_if = "Option::is_none")] sidebar_width: Option<i32> },
    /// The user's answer to the open card (see asks).
    Answer { id: u64, ok: bool, text: String, item: i32 },
    /// Show one chrome popover in its own size-to-content view (`None` hides).
    Popover { kind: Option<String> },
    /// The popover view measured its card; position and show the view at it.
    PopoverSize { width: i32, height: i32 },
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
    ImportFromBrowser { source: String },
    OpenPage { page: String },
    OpenReader,
    SetBlocking { enabled: bool },
    SetTabFreezing { minutes: u32 },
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
    ReopenClosedTab,
    DuplicateTab { id: i32 },
    /// Drag-reorder: move tab `id` to position `to` (clamped).
    MoveTab { id: i32, to: usize },
    CloseOthers { id: i32 },
    SetMuted { id: i32, muted: bool },
    Print,
    OpenDownload { id: u32 },
    RevealDownload { id: u32 },
    ClearDownloads,
    AddExtension { dir: String },
    RemoveExtension { dir: String },
    PinExtension { dir: String, pinned: bool },
    SetExtensionEnabled { dir: String, enabled: bool },
    OpenExtensionOptions { dir: String },
    OpenExtensionPopup { dir: String, #[serde(default, skip_serializing_if = "Option::is_none")] x: Option<i32>, #[serde(default, skip_serializing_if = "Option::is_none")] y: Option<i32> },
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
    SetSitePermission { kind: String, decision: Option<String> },
    SetRestoreTabs { enabled: bool },
    SetAutoUpdate { enabled: bool },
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
                    if self.attempt < 12 && shell.composite_shows_ghost() {
                        shell.popover_sample_pending.set(true);
                        post_delayed_task(ThreadId::UI, Some(&mut SamplePopoverCorners::new(self.generation, self.attempt + 1)), 25);
                        return;
                    }
                    shell.popover_ghost.replace(None);
                    shell.sample_corners();
                    let (was_active, in_page) = (shell.window.is_active() != 0, shell.tab_focused());
                    if let Some(view) = &shell.popover { view.set_visible(1); }
                    if let Some(overlay) = &shell.popover_overlay { overlay.set_visible(1); }
                    shell.popover_shown.set(true);
                    shell.popover_up.set(true);
                    shell.popover_shown_at.set(Some(std::time::Instant::now()));
                    if shell.popover_kind.as_deref() == Some("suggestions") && shell.chrome_focus {
                        shell.focus_chrome();
                    } else if shell.popover_quiet.get() {
                        // Showing the card took the keyboard: hand it back, unless
                        // another program has it.
                        if was_active {
                            // The page already counts as focused, so asking again
                            // changes nothing: go through the empty panel behind it
                            // (through the toolbar, the address bar reopened).
                            if in_page {
                                shell.content_panel.set_focusable(1);
                                shell.content_panel.request_focus();
                                shell.content_panel.set_focusable(0);
                            }
                            shell.give_keyboard(!in_page);
                        }
                    } else if let Some(view) = &shell.popover {
                        // Menus and dialogs take keyboard focus so arrows and Escape work.
                        if let Some(window) = view.window() { window.activate(); }
                        view.request_focus();
                        if let Some(host) = view.browser().and_then(|b| b.host()) { host.set_focus(1); }
                    }
                }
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
                    if let Some(overlay) = &shell.popover_overlay { overlay.set_visible(0); }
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
                        if let Some(overlay) = &shell.popover_overlay { overlay.set_visible(0); }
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
        let result = command.and_then(|command| SHELL.with_borrow_mut(|state| state.as_mut()?.dispatch(command)));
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
        fn on_popup_browser_view_created(&self, _view: Option<&mut BrowserView>, popup: Option<&mut BrowserView>, is_devtools: i32) -> i32 {
            // Our own window, which shows the site's address; CEF's default
            // one (DevTools) does not.
            let (Some(popup), 0) = (popup, is_devtools) else { return 0 };
            let (width, height) = POPUP_SIZE.with(|cell| cell.take()).unwrap_or((800, 600));
            let frameless = SHELL.with(|cell| cell.try_borrow().ok().and_then(|slot| slot.as_ref().map(|shell| shell.frameless))).unwrap_or(true);
            window_create_top_level(Some(&mut PopupWindow::new(popup.clone(), width, height, frameless)));
            1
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

/// Cleared-surface colour matched to the start page's current background:
/// the dimmed average of the chosen artwork (builtin averages measured
/// from the shipped files), the solid colour in solid mode, else the
/// theme fallback. A cleared frame during a resize then blends with the
/// dimmed photo instead of flashing white/black.
fn appearance_bg_color(appearance: &StartAppearance) -> u32 {
    let image = appearance.image.as_str();
    let id = image.strip_prefix("url(\"media/backgrounds/")
        .or_else(|| image.strip_prefix("url(\"/media/backgrounds/"))
        .and_then(|rest| rest.strip_suffix(".webp\")"));
    if let Some(id) = id {
        let avg: Option<(u32, u32, u32)> = match id {
            "alpine" => Some((0x7f, 0x95, 0xaa)),
            "aurora" => Some((0x42, 0x61, 0x55)),
            "deep-space" => Some((0x58, 0x45, 0x4c)),
            "foggy-forest" => Some((0x6d, 0x60, 0x42)),
            "glass-waves" => Some((0x34, 0x65, 0x74)),
            "japanese-night" => Some((0x6c, 0x74, 0x88)),
            "midnight-blue" => Some((0x09, 0x02, 0x09)),
            "mountain-sunset" => Some((0x71, 0x7c, 0x80)),
            "nebula" => Some((0x80, 0x6f, 0x59)),
            "ocean" => Some((0x57, 0x5b, 0x5c)),
            _ => None,
        };
        if let Some((r, g, b)) = avg {
            let d = f64::from(appearance.overlay) / 100.0;
            let mix = |c: u32, dim: u32| ((c as f64 * (1.0 - d)) + (dim as f64 * d)).round() as u32;
            return 0xff00_0000 | (mix(r, 5) << 16) | (mix(g, 7) << 8) | mix(b, 13);
        }
    }
    let solid = appearance.background.as_str();
    if solid.len() == 7 && solid.starts_with('#') {
        if let Ok(rgb) = u32::from_str_radix(&solid[1..], 16) {
            return 0xff00_0000 | rgb;
        }
    }
    window_bg_color()
}

/// Current start cleared colour from the published appearance (restored
/// from the session before startup tabs are created), else theme fallback.
fn current_start_bg() -> u32 {
    START_APPEARANCE.lock().ok().and_then(|value| value.clone())
        .map(|appearance| appearance_bg_color(&appearance))
        .unwrap_or_else(window_bg_color)
}

/// Pack a rect into one i64 for equality guards (values are window DIP
/// coordinates, well under 2^16 each in practice; mask to be safe).
// A DevTools clip can temporarily resize the live CEF surface. Concurrent
// clips may restore each other's tiny bounds. Capture the unmodified chrome
// viewport once and crop locally. Only corner pixels may enter a web page.
struct CornerCapture {
    tab: i32,
    rect: i64,
    generation: u64,
    window: (i32, i32),
    wanted: [bool; 4],
}
thread_local! {
    static SNAPS: RefCell<BTreeMap<i32, CornerCapture>> = const { RefCell::new(BTreeMap::new()) };
    static SNAP_OBSERVER: RefCell<Option<Registration>> = const { RefCell::new(None) };
    static CORNER_GENERATIONS: RefCell<BTreeMap<i32, u64>> = const { RefCell::new(BTreeMap::new()) };
}

fn bitmap_png(pixels: &[u8], w: i32, h: i32) -> Option<String> {
    let image = image_create()?;
    if image.add_bitmap(1.0, w, h, ColorType::RGBA_8888, AlphaType::OPAQUE, Some(pixels)) == 0 { return None; }
    let (mut width, mut height) = (0, 0);
    let png = image.as_png(1.0, 0, Some(&mut width), Some(&mut height))?;
    let mut bytes = vec![0; png.size()];
    if png.data(Some(&mut bytes), 0) != bytes.len() { return None; }
    Some(CefString::from(&base64_encode(Some(&bytes))).to_string())
}

wrap_dev_tools_message_observer! {
    struct SnapObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, _browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(job) = SNAPS.with_borrow_mut(|m| m.remove(&message_id)) else { return; };
            if success == 0 || !current_corners(job.tab, job.generation) { return; }
            let Some(data) = result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())
                .and_then(|v| v.get("data").and_then(|d| d.as_str()).map(str::to_owned)) else { return; };
            SHELL.with(|cell| if let Ok(slot) = cell.try_borrow() { if let Some(shell) = slot.as_ref() { shell.paint_corners(job, &data); } });
        }
    }
}

fn current_corners(id: i32, generation: u64) -> bool {
    CORNER_GENERATIONS.with_borrow(|m| m.get(&id) == Some(&generation))
}

fn find_after(tabs: &[BrowserView], id: i32) -> Option<usize> {
    tabs.iter().position(|t| t.browser().is_some_and(|b| b.identifier() == id))
}
fn unpack_rect(k: i64) -> (i32, i32, i32, i32) {
    (((k >> 48) & 0xffff) as i32, ((k >> 32) & 0xffff) as i32, ((k >> 16) & 0xffff) as i32, (k & 0xffff) as i32)
}
fn rect_key(x: i32, y: i32, w: i32, h: i32) -> i64 {
    ((x as i64 & 0xffff) << 48) | ((y as i64 & 0xffff) << 32) | ((w as i64 & 0xffff) << 16) | (h as i64 & 0xffff)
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
fn schedule_page_corners(id: i32) {
    let generation = CORNER_GENERATIONS.with_borrow_mut(|m| {
        let value = m.entry(id).or_default();
        *value += 1;
        *value
    });
    post_delayed_task(ThreadId::UI, Some(&mut PageCorners::new(id, generation)), 160);
}
const PAGE_CORNER_RADIUS: i32 = 12;
/// Script that (re)draws corner masks in `colors` (tl,tr,bl,br; empty = square).
/// Fixed, click-through, in a shadow root; styles via CSSOM so page CSP allows it.
fn page_corner_script(colors: &[String; 4]) -> String {
    let spec = serde_json::to_string(colors).unwrap_or_else(|_| "[]".into());
    format!("(()=>{{const s={spec},r={PAGE_CORNER_RADIUS};let h=document.getElementById('__browsella_corners');\
if(!s.some(Boolean)){{if(h)h.remove();return}}\
if(!h){{h=document.createElement('div');h.id='__browsella_corners';h.attachShadow({{mode:'open'}});document.documentElement.appendChild(h)}}\
h.style.cssText='all:initial;position:fixed;inset:0;pointer-events:none;z-index:2147483647;contain:strict';\
const p=[['top:0;left:0','100% 100%'],['top:0;right:0','0 100%'],['bottom:0;left:0','100% 0'],['bottom:0;right:0','0 0']];\
h.shadowRoot.replaceChildren(...s.map((c,i)=>{{const d=document.createElement('div');if(c)d.style.cssText='position:absolute;width:'+r+'px;height:'+r+'px;'+p[i][0]+';background:radial-gradient(circle at '+p[i][1]+',transparent '+(r-.75)+'px,'+c+' '+r+'px)';return d}}))}})()")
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

fn chrome_view(url: &str, mut client: Client) -> BrowserView {
    let settings = BrowserSettings { background_color: 0, ..Default::default() };
    let view = browser_view_create(Some(&mut client), Some(&url.into()), Some(&settings),
        None, None, Some(&mut ViewStyle::new(RuntimeStyle::ALLOY, ChromeToolbarType::NONE)))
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
    popover_kind: Option<String>,
    popover_size: (i32, i32),
    /// Rect-key guard for popover overlay bounds: a same-rect set_bounds
    /// still resizes/repaints the surface and presents a cleared frame.
    popover_rect: std::cell::Cell<i64>,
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
    ext_had_focus: std::cell::Cell<bool>,
    /// A ResizeExtPopup content report has arrived for the current popup
    /// (its page exists and has measured itself); never show before it.
    ext_shown: std::cell::Cell<bool>,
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
    mru: Vec<i32>,
    /// Recently closed web tabs: (url, index, pinned).
    closed_tabs: Vec<(String, usize, bool)>,
    /// Tab id -> id of the tab whose link opened it.
    openers: BTreeMap<i32, i32>,
    extensions: Vec<String>,
    pinned_extensions: Vec<String>,
    disabled_extensions: Vec<String>,
    unapproved_extensions: Vec<String>,
    import_result: Option<String>,
    loaded_extensions: std::collections::BTreeSet<String>,
    ext_meta_cache: Vec<(String, extensions::ExtensionMeta)>,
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
    passwords_path: Option<PathBuf>,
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
    /// Attach a freshly created tab view and return its overlay controller.
    /// ALLOY tabs become overlay views added after the chrome overlay, so
    /// their surface composites above the chrome view: a windowed chrome
    /// BrowserView cannot be per-pixel transparent, so a full-height chrome
    /// overlay (sidebar mode) would otherwise paint black over the page.
    /// Chrome-style tabs keep the legacy content-panel path.
    fn adopt_tab(&mut self, tab: &BrowserView, chrome_style: bool) -> Option<OverlayController> {
        if chrome_style {
            self.content_panel.add_child_view(Some(&mut View::from(tab)));
            self.content_layout.set_flex_for_view(Some(&mut View::from(tab)), 1);
            None
        } else {
            self.window.add_overlay_view(Some(&mut View::from(tab)), DockingMode::CUSTOM, 1)
        }
    }

    /// Add the chrome overlay view if not yet added. Ordering matters: tab
    /// overlays must be added after it (to composite above the chrome
    /// surface), but a Chrome-style tab view must be added before any
    /// overlay exists (CEF refuses it afterwards).
    fn ensure_chrome_overlay(&mut self) {
        if self.chrome_overlay.is_none() {
            let window = self.window.clone();
            self.chrome_overlay = window.add_overlay_view(
                Some(&mut View::from(&self.chrome)),
                DockingMode::CUSTOM,
                1,
            );
        }
    }

    fn add_tab(&mut self, url: &str, style: RuntimeStyle, toolbar: ChromeToolbarType) {
        let tab = view(url, ContentClient::new(), style, toolbar);
        tab.set_visible(0);
        let overlay = self.adopt_tab(&tab, style == RuntimeStyle::CHROME);
        if let Some(mut toolbar_view) = tab.chrome_toolbar() {
            self.window.add_child_view_at(Some(&mut toolbar_view), 0);
            toolbar_view.set_visible(1);
        }
        self.tabs.push(tab);
        self.tab_overlays.push(overlay);
        self.tab_visible.push(std::cell::Cell::new(-1));
        self.tab_view_visible.push(std::cell::Cell::new(-1));
        self.tab_rects.push(std::cell::Cell::new(-1));
        self.tab_bg_colours.push(std::cell::Cell::new(if url == START { current_start_bg() } else { 0xff444d59 }));
        self.tabs_dirty.set(true);
    }

    fn tab_index(&self, id: i32) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.browser().is_some_and(|browser| browser.identifier() == id))
    }

    fn pinned_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.browser().is_some_and(|b| self.pinned.contains(&b.identifier()))).count()
    }

    fn move_tab(&mut self, from: usize, to: usize) {
        if from == to { return; }
        let active_id = self.tabs.get(self.active).and_then(|t| t.browser()).map(|b| b.identifier());
        fn shift<T>(v: &mut Vec<T>, from: usize, to: usize) { if from < v.len() && to < v.len() { let x = v.remove(from); v.insert(to, x); } }
        shift(&mut self.tabs, from, to);
        shift(&mut self.tab_overlays, from, to);
        shift(&mut self.tab_visible, from, to);
        shift(&mut self.tab_view_visible, from, to);
        shift(&mut self.tab_rects, from, to);
        shift(&mut self.tab_bg_colours, from, to);
        if let Some(a) = active_id.and_then(|a| find_after(&self.tabs, a)) { self.active = a; }
        self.tabs_dirty.set(true);
    }

    fn close_tab(&mut self, index: usize) -> Option<()> {
        self.tabs_dirty.set(true);
        if self.tabs.len() == 1 { self.add_tab(START, RuntimeStyle::ALLOY, ChromeToolbarType::NONE); }
        let view = self.tabs.remove(index);
        if self.startup_link.as_ref().is_some_and(|(tab, _)| tab.is_same(Some(&mut View::from(&view))) != 0) {
            self.startup_link = None;
        }
        let tab_overlay = if index < self.tab_overlays.len() { self.tab_overlays.remove(index) } else { None };
        if index < self.tab_visible.len() { self.tab_visible.remove(index); }
        if index < self.tab_view_visible.len() { self.tab_view_visible.remove(index); }
        if index < self.tab_rects.len() { self.tab_rects.remove(index); }
        if index < self.tab_bg_colours.len() { self.tab_bg_colours.remove(index); }
        let browser = view.browser()?;
        let id = browser.identifier();
        if reader_view::open_tab() == Some(id) { reader_view::close(); }
        LOAD_FAILED.with_borrow_mut(|failed| { failed.remove(&id); });
        content_requests::clear_error(id);
        content_requests::clear_crashed(id);
        network_blocker::clear_blocked(id);
        if let Some(frame) = browser.main_frame() {
            let url = CefString::from(&frame.url()).to_string();
            if web_url(&url).is_some() {
                self.closed_tabs.push((url, index, self.pinned.contains(&id)));
                if self.closed_tabs.len() > 25 {
                    let excess = self.closed_tabs.len() - 25;
                    self.closed_tabs.drain(0..excess);
                }
            }
        }
        self.forget_tab(id);
        CORNER_GENERATIONS.with_borrow_mut(|m| { m.remove(&id); });
        TITLES.with_borrow_mut(|titles| titles.remove(&id));
        clear_favicon(id);
        MATCHES.with_borrow_mut(|results| results.remove(&id));
        if let Some(mut toolbar) = view.chrome_toolbar() { self.window.remove_child_view(Some(&mut toolbar)); }
        // Hiding the view left the page running (a closed video kept
        // playing, then crashed CEF later). Silence it and close the browser.
        if let Some(host) = browser.host() { host.set_audio_muted(1); }
        if view.runtime_style() == RuntimeStyle::CHROME {
            // CEF allows one Chrome-style BrowserView per window for the
            // window's lifetime: after this view closes, creating another
            // Chrome-style view is refused (browser_view_impl.cc:324) and
            // kills the process, even once this browser has fully closed.
            // So no later tab can be promoted; retire this view hidden and
            // drop our reference. (Navigating it to about:blank segfaults
            // CEF's LocationBarView, and keeping the wrapper alive crashed
            // in BrowserView::FrameColorsChanged on the next window
            // activation — its widget is gone but CEF still recolours it.
            // Dropping the reference lets CEF tear it down.) chrome.tabs
            // then sees only this dead tab until restart (see
            // docs/helium-parity.md).
            // Keep its overlay alive, only hidden: destroying it deletes the
            // ChromeBrowserView while its Chrome Browser lives on, and the
            // next window activation (FrameColorsChanged) or per-tab memory
            // update (GetAccessibleTabLabel -> tab_strip_view) then segfaults.
            view.set_visible(0);
            if let Some(overlay) = tab_overlay { overlay.set_visible(0); }
            // Free the page (memory, timers, media) while the view lives on.
            // Only without the native toolbar: there, about:blank segfaulted
            // its LocationBarView.
            if view.chrome_toolbar().is_none() {
                if let Some(frame) = browser.main_frame() { frame.load_url(Some(&"about:blank".into())); }
            }
            drop(view);
        } else {
            // Tear the view down only once CEF reports the browser closed
            // (Pending::TabClosed), like the extension popup.
            if let Some(overlay) = &tab_overlay { overlay.set_visible(0); }
            CLOSING_TABS.with_borrow_mut(|ids| { ids.insert(id); });
            self.closing_tabs.push((id, view, tab_overlay));
            if let Some(host) = browser.host() { host.close_browser(1); }
        }
        if self.split_id == Some(id) { self.split_id = None; self.split_left = None; }
        if index < self.active { self.active -= 1; }
        else if self.active >= self.tabs.len() { self.active = self.tabs.len() - 1; }
        self.show_active();
        Some(())
    }

    fn remember_tab(&mut self, id: i32) {
        self.mru.retain(|t| *t != id);
        self.mru.insert(0, id);
    }

    fn forget_tab(&mut self, id: i32) {
        tab_freezer::forget(id);
        page_traits::forget(id);
        leave::forget(id);
        self.pinned.remove(&id);
        self.openers.remove(&id);
        self.mru.retain(|t| *t != id);
        if self.split_id == Some(id) { self.split_id = None; self.split_left = None; }
    }

    fn show_active(&self) {
        self.end_page_fullscreen_if_inactive();
        if self.ext_shown.get() { self.ext_photo.set(None); }
        let active_id = self.tabs.get(self.active).and_then(|t| t.browser()).map(|b| b.identifier());
        for (index, tab) in self.tabs.iter().enumerate() {
            let id = tab.browser().map(|b| b.identifier());
            let visible = index == self.active || (self.split_id.is_some() && id == self.split_id && id != active_id);
            let vis = visible as i32;
            if let Some(browser) = tab.browser() {
                if visible { tab_freezer::shown(&browser); } else { tab_freezer::hidden(browser.identifier()); }
            }
            if self.tab_view_visible.get(index).map_or(true, |c| c.get() != vis) {
                tab.set_visible(vis);
                if let Some(cell) = self.tab_view_visible.get(index) { cell.set(vis); }
            }
        }
        self.layout_views();
        // Activating a web tab by click/keyboard must move keyboard focus to
        // its BrowserView; otherwise focus stays in the chrome view and page
        // clicks/typing land in the wrong view. Start/internal pages keep
        // chrome focus so the address bar remains typeable.
        if let Some(tab) = self.tabs.get(self.active) {
            let web = tab.browser().and_then(|b| b.main_frame())
                .map(|f| CefString::from(&f.url()).to_string())
                .is_some_and(|url| web_url(&url).is_some());
            if web && !self.chrome_focus { tab.request_focus(); }
        }
    }

    /// Apply a new start cleared colour to every tab currently showing the
    /// start page (and its tracked colour cell), so a later layout sync
    /// does not need to re-apply it.
    fn apply_start_bg(&self, bg: u32) {
        for (i, tab) in self.tabs.iter().enumerate() {
            let is_start = tab.browser().and_then(|browser| browser.main_frame())
                .map(|frame| CefString::from(&frame.url()).to_string())
                .map(|url| url.starts_with("browsella://start"))
                .unwrap_or(false);
            if is_start {
                tab.set_background_color(bg);
                if let Some(cell) = self.tab_bg_colours.get(i) { cell.set(bg); }
            }
        }
    }

    /// First real presentation: open the startup gate, then the normal
    /// post-show path applies tab bounds/visibility for real (all guard
    /// cells are still -1, so every transition genuinely happens).
    fn present(&self) {
        if self.presented.replace(true) { return; }
        let _ = post_delayed_task(ThreadId::UI, Some(&mut FreezeTick::new()), FREEZE_TICK_MS);
        let _ = post_delayed_task(ThreadId::UI, Some(&mut ZoomWatch::new()), 120);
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
        let card = self.popover_shown.get() && !self.popover_quiet.get() && self.popover_kind.as_deref() != Some("suggestions");
        if self.ext_popup.is_some() || card || self.window.is_active() == 0 { return; }
        // A full page (Settings, History) covers the tab.
        if HEADER_HEIGHT.load(Ordering::Relaxed) >= self.window.size().height { return; }
        self.give_keyboard(self.chrome_focus);
    }

    fn give_keyboard(&self, toolbar: bool) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        tab.request_focus();
        if let Some(win) = tab.window() { win.activate(); }
        // Through the page on purpose: the toolbar already counts as focused,
        // so asking for it directly changes nothing.
        if toolbar { self.focus_chrome(); }
    }

    fn layout_views(&self) {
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
        let relayout = self.layout_inset.get() != header_h;
        if relayout {
            let layout = self.window.set_to_box_layout(Some(&BoxLayoutSettings {
                horizontal: 0,
                cross_axis_alignment: cef::sys::cef_axis_alignment_t::CEF_AXIS_ALIGNMENT_STRETCH.into(),
                inside_border_insets: Insets { top: header_h, left: sidebar_w, ..Default::default() },
                ..Default::default()
            })).unwrap();
            layout.set_flex_for_view(Some(&mut View::from(&self.content_panel)), 1);
            self.window.invalidate_layout();
            self.window.layout();
            // Relayout drops keyboard focus; the omnibox may be mid-typing.
            if self.chrome_focus && self.ext_popup.is_none() { self.chrome.request_focus(); }
            self.layout_inset.set(header_h);
            self.layout_sidebar.set(sidebar_w);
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
        let cw = (win_w - sidebar_w).max(1);
        let ch = win_h.saturating_sub(header_h).max(1);
        let tab_id = |tab: &BrowserView| tab.browser().map(|b| b.identifier());
        let active_id = self.tabs.get(self.active).and_then(|t| tab_id(t));
        let split_on = !page_full && self.split_id.is_some() && self.split_id != active_id;
        let mut visible_idx: Vec<usize> = Vec::new();
        if !covered {
            for (i, tab) in self.tabs.iter().enumerate() {
                let is_split = split_on && tab_id(tab) == self.split_id && tab_id(tab) != active_id;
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
            if !visible_idx.contains(&i) && self.tab_visible.get(i).map_or(true, |c| c.get() != 0) {
                overlay.set_visible(0);
                if let Some(cell) = self.tab_visible.get(i) { cell.set(0); }
            }
        }
        for (i, overlay) in self.tab_overlays.iter().enumerate() {
            let Some(overlay) = overlay else { continue };
            let visible = visible_idx.contains(&i);
            if visible {
                let (x, w) = if split_two && i != left_idx {
                    let left_w = (cw.saturating_sub(2)) / 2;
                    (sidebar_w + left_w + 2, cw - left_w - 2)
                } else if split_two {
                    (sidebar_w, (cw.saturating_sub(2)) / 2)
                } else {
                    (sidebar_w, cw)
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
                let key = rect_key(x, header_h, w, ch);
                let prev = self.tab_rects.get(i).map(|cell| cell.get());
                // Deadband: never resize the native surface for a <=1px
                // x/w delta. A 1px final tick at animation end otherwise
                // presents a cleared frame until the (area-proportional)
                // repaint lands — visible at large window sizes, sub-frame
                // at small ones. On tolerance-hit the stored key stays, so
                // accumulated steps still apply every 2px during animation.
                let one_px = prev.is_some_and(|k| k >= 0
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
        if relayout {
            if self.popover_shown.get() { if let Some(o) = &self.popover_overlay { o.set_visible(1); } }
            if self.ext_shown.get() { if let Some(o) = &self.ext_popup_overlay { o.set_visible(1); } }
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
        if let (Some(overlay), Some(_popover)) = (&self.popover_overlay, &self.popover) {
            if self.popover_kind.is_some() {
                let (mut width, height) = self.popover_size;
                let mut x = (win_w - width - 10).max(0);
                let mut y = toolbar_bottom;
                if self.popover_kind.as_deref() == Some("suggestions") {
                    if let (Some(px), Some(pw)) = (self.popover_x, self.popover_w) {
                        width = pw.clamp(160, win_w.max(160));
                        x = px.clamp(0, (win_w - width).max(0));
                    }
                    if let Some(py) = self.popover_y {
                        y = py.clamp(1, win_h.saturating_sub(1).max(1));
                    }
                } else if self.popover_kind.as_deref() == Some("siteinfo") {
                    // Under the shield at the omnibox's left end, not the toolbar's right.
                    if let Some(px) = self.popover_x { x = px.clamp(0, (win_w - width).max(0)); }
                    if let Some(py) = self.popover_y { y = py.clamp(1, (win_h - height).max(1)); }
                } else if self.popover_kind.as_ref().is_some_and(|kind| kind.starts_with("ask:") && asks::anchor(kind).is_none()) {
                    x = ((win_w - width) / 2).max(0);
                    y = (toolbar_bottom + 24).min((win_h - height).max(1));
                } else if let Some((px, py)) = self.popover_kind.as_deref().and_then(|kind| tab_menu_anchor(kind).or_else(|| asks::anchor(kind))) {
                    x = px.clamp(0, (win_w - width).max(0));
                    y = py.clamp(1, (win_h - height).max(1));
                }
                // popover_size is already fitted to the card's device pixels
                // (see Command::PopoverSize); suggestions use the omnibox width.
                let bw = width.min(win_w).max(1);
                let bh = height.min(win_h.saturating_sub(y)).max(1);
                let key = rect_key(x, y, bw, bh);
                if self.popover_rect.get() != key {
                    let was_shown = self.popover_shown.get();
                    let old = (self.popover_rect.get() >= 0).then(|| unpack_rect(self.popover_rect.get()));
                    if was_shown && old.is_some_and(|(ox, oy, ow, _)| (ox, oy, ow) == (x, y, bw)) {
                        // Only taller or shorter: the photo behind the card already
                        // covers the new rows, so it resizes in place, never hiding.
                        overlay.set_bounds(Some(&Rect { x, y, width: bw, height: bh }));
                        self.popover_rect.set(key);
                    } else if was_shown {
                        // Moved/resized while shown: debounced settle — keep
                        // the card visible at its old rect and only
                        // hide->bounds->resample once changes stop for
                        // 120ms (per-report hide/show blinked black).
                        self.popover_gen.set(self.popover_gen.get() + 1);
                        self.popover_sample_pending.set(false);
                        post_delayed_task(ThreadId::UI, Some(&mut ResamplePopover::new(self.popover_gen.get())), 120);
                    } else {
                        overlay.set_bounds(Some(&Rect { x, y, width: bw, height: bh }));
                        self.popover_rect.set(key);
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

    // Use the adjacent colour only while the lossless capture is pending.
    fn apply_page_corners(&self, id: i32, generation: u64) {
        let Some(i) = self.tabs.iter().position(|t| t.browser().is_some_and(|b| b.identifier() == id)) else { return };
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
        let Some(host) = self.chrome.browser().and_then(|b| b.host()) else { return };
        SNAP_OBSERVER.with_borrow_mut(|observer| {
            if observer.is_none() { *observer = host.add_dev_tools_message_observer(Some(&mut SnapObserver::new())); }
        });
        let Some(mut params) = dictionary_value_create() else { return };
        params.set_string(Some(&"format".into()), Some(&"png".into()));
        params.set_bool(Some(&"optimizeForSpeed".into()), 1);
        let message = host.execute_dev_tools_method(0, Some(&"Page.captureScreenshot".into()), Some(&mut params));
        if message != 0 {
            SNAPS.with_borrow_mut(|m| {
                m.insert(message, CornerCapture { tab: id, rect: k, generation, window: (win.width, win.height), wanted });
            });
        }
    }

    fn paint_corners(&self, job: CornerCapture, data: &str) -> Option<()> {
        let i = find_after(&self.tabs, job.tab)?;
        if self.tab_rects.get(i)?.get() != job.rect || self.tab_visible.get(i)?.get() == 0 { return None; }
        let frame = self.tabs[i].browser()?.main_frame()?;
        let png = base64_decode(Some(&data.into()))?;
        let mut bytes = vec![0; png.size()];
        if png.data(Some(&mut bytes), 0) != bytes.len() { return None; }
        let image = image_create()?;
        if image.add_png(1.0, Some(&bytes)) == 0 { return None; }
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
            let data = bitmap_png(&pixels, size, size)?;
            let (cx, cy) = [(1, 1), (0, 1), (1, 0), (0, 0)][n.min(3)];
            let script = format!("(()=>{{const h=document.getElementById('__browsella_corners');const d=h&&h.shadowRoot&&h.shadowRoot.children[{n}];if(!d||!d.style.background)return;\
const b=atob('{data}'),u=new Uint8Array(b.length);for(let i=0;i<b.length;i++)u[i]=b.charCodeAt(i);\
createImageBitmap(new Blob([u],{{type:'image/png'}})).then(img=>{{const r={PAGE_CORNER_RADIUS},s=devicePixelRatio,c=document.createElement('canvas');c.width=Math.round(r*s);c.height=Math.round(r*s);\
c.style.cssText='position:absolute;inset:0;width:100%;height:100%';const x=c.getContext('2d');x.drawImage(img,0,0,c.width,c.height);\
x.globalCompositeOperation='destination-out';x.beginPath();x.arc({cx}*c.width,{cy}*c.height,c.width,0,Math.PI*2);x.fill();d.style.background='none';d.replaceChildren(c)}}).catch(()=>{{}})}})()");
            frame.execute_java_script(Some(&script.as_str().into()), None, 0);
        }
        Some(())
    }

    fn shape_main_window(&self, force: bool) {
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

    fn popover_frame(&self) -> Option<Frame> {
        self.popover.as_ref()?.browser()?.main_frame()
    }

    // The overlay is hidden during sampling. Read only the four notches of
    // the final composite, including any boundary between header and tab.
    fn sample_corners(&self) {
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

    /// Cards are Glisse glass, but live in their own overlay view and cannot
    /// see the page. Give them the real pixels behind them (taken while hidden)
    /// as a marked backdrop to frost and bend. Taller than the card so added
    /// rows stay covered, and sharp: around the card it stands in for the page.
    /// shortcut: a still picture, so a video behind an open card looks paused; needs a live layer from CEF.
    fn sample_under_photo(&self, frame: &Frame, x: i32, y: i32, w: i32) {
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
        let photo = window_shape::rect_rgba(handle, px(x), px(y), pw, ph).and_then(|pixels| bitmap_png(&pixels, pw, ph));
        let script = match photo {
            Some(png) => format!("{{const r=document.documentElement;r.style.setProperty('--under-photo','url(data:image/png;base64,{png})');\
                r.style.setProperty('--under-w','{w}px');r.style.setProperty('--under-h','{h}px');r.setAttribute('data-under-photo','');}}"), // braces: a second top-level const would throw
            None => clear.to_owned(),
        };
        frame.execute_java_script(Some(&script.as_str().into()), None, 0);
    }

    /// Remember the card's on-screen pixels before it is hidden, if it is
    /// (or, closing, may still be) visible.
    fn capture_popover_ghost(&self) {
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

    /// True while a corner square of the new card still reads exactly the
    /// old card's pixels: the composite has not presented the hide yet.
    fn composite_shows_ghost(&self) -> bool {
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

    /// (corner crop layers, flat fallback colour) for an overlay rect.
    fn corner_layers(&self, x: i32, y: i32, w: i32, h: i32) -> (String, String) {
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
    fn corner_colors_at(&self, points: [(i32, i32); 4]) -> [String; 4] {
        let window = self.window.size();
        let handle = self.window.window_handle();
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

    /// Showing a shown overlay only puts it on top.
    fn raise_tabs(&self) {
        for (overlay, visible) in self.tab_overlays.iter().zip(&self.tab_visible) {
            if let (Some(overlay), true) = (overlay, visible.get() != 0) { overlay.set_visible(1); }
        }
    }

    fn settle_ext(&self, delay: i64) {
        self.ext_gen.set(self.ext_gen.get() + 1);
        post_delayed_task(ThreadId::UI, Some(&mut SettleExt::new(self.ext_gen.get())), delay);
    }

    fn ext_photo_current(&self) -> bool {
        let size = self.window.size();
        self.ext_photo.get().is_some_and(|(_, w, h)| (w, h) == (size.width, size.height))
    }

    /// The page pixels anywhere the popup can reach, for outside its rounded
    /// corners at any size. Not while a closing card is still on screen.
    fn sample_ext_photo(&self) {
        let waited = self.ext_opened_at.get().is_some_and(|t| t.elapsed().as_millis() > 500);
        if !waited && (self.popover_up.get() || self.composite_shows_ghost()) { return; }
        let Some(frame) = self.ext_popup.as_ref().and_then(|v| v.browser()).and_then(|b| b.main_frame()) else { return };
        let size = self.window.size();
        let y = self.ext_popup_y.unwrap_or(TOOLBAR_BOTTOM.load(Ordering::Relaxed)).clamp(1, (size.height - 1).max(1));
        let w = 800.min(size.width);
        let h = 600.min(size.height - y).max(1);
        let center = self.ext_anchor_right.get().map_or(self.ext_popup_x, |off| size.width - off);
        let x = (center - w / 2).clamp(0, size.width - w);
        let handle = self.window.window_handle();
        let scale = window_shape::scale_for(handle, size.width);
        let px = |v: i32| (f64::from(v) * scale).round() as i32;
        let photo = window_shape::rect_rgba(handle, px(x), px(y), px(w), px(h)).and_then(|pixels| bitmap_png(&pixels, px(w), px(h)));
        let flat = format!("#{:06x}", window_bg_color() & 0xffffff);
        let layer = photo.map_or(String::new(), |png| format!("url(data:image/png;base64,{png}) var(--browsella-x, 0px) 0 / {}px {}px no-repeat fixed, ", f64::from(px(w)) / scale, f64::from(px(h)) / scale));
        let script = format!("{{const s=document.documentElement.style;s.setProperty('--browsella-under','{flat}');s.setProperty('--browsella-x','{}px');s.setProperty('background','{layer}color-mix(in srgb, var(--accent, transparent) 30%, {flat})','important');}}", x - unpack_rect(self.ext_bounds_key.get().max(0)).0);
        frame.execute_java_script(Some(&script.as_str().into()), None, 0);
        self.ext_photo.set(Some((x, size.width, size.height)));
    }

    /// Push the chrome appearance variables (glass knobs) into the popover
    /// surface and ext-popup frames so they match the chrome's material.
    /// Interface scale (Settings), 0.8 to 1.5.
    fn ui_scale(&self) -> f64 {
        self.appearance_vars.get("--ui-scale").and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.1).clamp(0.8, 1.5)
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

    fn close_ext_popup(&mut self) {
        self.window.remove_accelerator(4);
        // Hide and force-close the browser now, but destroy the overlay/view
        // only once the browser has closed (destroy_closed_ext_popup, fed by
        // on_before_close): destroying the view while the browser is still
        // tearing down aborts CEF (CHECK) for slower popups (Dark Reader).
        if let Some(overlay) = &self.ext_popup_overlay {
            overlay.set_visible(0);
        }
        let view = self.ext_popup.take();
        let overlay = self.ext_popup_overlay.take();
        self.ext_popup_dir = None;
        self.ext_popup_y = None;
        self.ext_photo.set(None);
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
        }
    }

    /// Destroy overlay/view for a popup browser that has now closed.
    fn destroy_closed_ext_popup(&mut self, browser_id: i32) {
        if self.ext_popup.as_ref().and_then(|view| view.browser()).map(|b| b.identifier()) == Some(browser_id) {
            if let Some(overlay) = self.ext_popup_overlay.take() {
                overlay.set_visible(0);
                overlay.destroy();
            }
            self.ext_popup.take();
            self.ext_popup_dir = None;
            self.window.remove_accelerator(4);
            self.ext_popup_y = None;
            self.ext_photo.set(None);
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

    fn open_ext_popup(&mut self, dir: &str, x: Option<i32>, y: Option<i32>) -> Option<()> {
        if self.page_fullscreen.get().is_some() { return None; }
        // A popup whose browser already went away must not eat the next click
        // as a toggle: clean it up and open a fresh one instead.
        let alive = self.ext_popup.as_ref().is_some_and(|view| view.browser().is_some());
        if self.ext_popup_dir.as_deref() == Some(dir) && alive {
            self.close_ext_popup();
            return Some(());
        }
        if self.disabled_extensions.iter().any(|d| d == dir)
            || self.unapproved_extensions.iter().any(|d| d == dir)
            || !self.loaded_extensions.contains(dir) {
            return None;
        }
        // Pressing its button moves focus, which can close the popup before the
        // click arrives: that click meant close, not open again.
        if self.ext_unfocused.take().is_some_and(|(last, at)| last == dir && at.elapsed().as_millis() < 400) { return Some(()); }
        if self.ext_popup.is_some() { self.close_ext_popup(); }
        let meta = extensions::read_extension_meta(dir);
        let popup = meta.popup?;
        let url = format!("chrome-extension://{}/{}", meta.id, popup);
        self.close_ext_popup();
        let _ = self.set_popover(None);
        // Transparent-background view (like the popover) so extension pages
        // with rounded/transparent edges composite over the page instead of
        // painting an opaque square behind them.
        let view = chrome_view(&url, ExtensionPopupClient::new());
        view.set_visible(0);
        let overlay = self.window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 1)?;
        self.ext_popup_x = x.unwrap_or(self.window.size().width - 120);
        self.ext_anchor_right.set(x.map(|cx| self.window.size().width - cx));
        self.ext_opened_at.set(Some(std::time::Instant::now()));
        self.ext_had_focus.set(false);
        self.ext_shown.set(false);
        self.ext_gen.set(self.ext_gen.get() + 1);
        self.ext_popup_y = y;
        self.ext_popup_height = EXT_POPUP_HEIGHT;
        self.ext_popup_width = EXT_POPUP_WIDTH;
        self.ext_popup = Some(view);
        self.ext_popup_overlay = Some(overlay);
        self.ext_popup_dir = Some(dir.to_owned());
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

    /// Install the active tab's site as a web app. The plan comes from the
    /// manifest Chromium itself fetched from the page's `<link rel=manifest>`
    /// (page_traits), falling back to page metadata. Icon download, desktop
    /// entry and icon files run on a worker thread; the record, session and
    /// app launch happen back on the UI thread (Pending::WebAppInstalled).
    fn install_web_app(&mut self) -> Option<()> {
        if self.web_app_status.as_ref().is_some_and(|(state, _)| state == "installing") { return Some(()); }
        let tab = self.tabs.get(self.active)?.clone();
        let browser = tab.browser()?;
        let url = CefString::from(&browser.main_frame()?.url()).to_string();
        if web_url(&url).is_none() {
            self.web_app_status = Some(("error".into(), "Only web pages can be installed as apps.".into()));
            return None;
        }
        // "Open app window" (the UI matches installed apps by scope, as here):
        // open the installed app instead of installing a second one.
        if let Some(app) = self.web_apps.iter().find(|a| web_app::in_scope(&app_scope(a), &url)).cloned() {
            let scope = app_scope(&app);
            self.web_app_status = Some(if self.launch_web_app(&app.slug, &app.url, &scope, &app.name) {
                ("installed".into(), app.name)
            } else {
                ("error".into(), format!("Couldn’t open {}. Open it from your app launcher.", app.name))
            });
            return Some(());
        }
        let (manifest_raw, mut meta) = page_traits::install_info(&browser).unwrap_or_default();
        if meta.title.trim().is_empty() {
            meta.title = TITLES.with_borrow(|titles| titles.get(&browser.identifier()).cloned()).unwrap_or_default();
        }
        let manifest = manifest_raw.as_ref().and_then(|(murl, data)| web_app::parse_manifest(murl, &url, data));
        let Some(mut plan) = web_app::plan(&url, manifest.as_ref(), &meta) else { return None };
        // Reinstalling an app recorded under an older slug keeps that slug
        // (and with it the signed-in profile and pinned launcher).
        // A different app that happens to share the slug gets its own.
        if let Some(existing) = self.web_apps.iter().find(|a| a.url == plan.start_url) {
            plan.slug = existing.slug.clone();
        } else if self.web_apps.iter().any(|a| a.slug == plan.slug && app_scope(a) != plan.scope) {
            plan.slug = web_app::distinct_slug(&plan.slug, &plan.start_url);
        }
        if REMOVING_APPS.lock().is_ok_and(|r| r.contains(&plan.slug)) {
            self.web_app_status = Some(("error".into(), format!("{} is still being removed. Try again in a moment.", plan.name)));
            return None;
        }
        if !self.web_apps.iter().any(|a| a.slug == plan.slug) && self.web_apps.len() >= 64 {
            self.web_app_status = Some(("error".into(), "You have 64 apps installed. Remove one to install another.".into()));
            return None;
        }
        // Desktop-entry executable: the AppImage path when running from one
        // (current_exe would be the volatile mount copy).
        let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file())
            .or_else(|| std::env::current_exe().ok())?;
        let favicon = favicon_for(browser.identifier());
        let Some(data_home) = user_data_home() else {
            self.web_app_status = Some(("error".into(), "No home directory to install apps into.".into()));
            return None;
        };
        self.web_app_status = Some(("installing".into(), plan.name.clone()));
        std::thread::spawn(move || {
            // A panic here must still report back, or "installing" never clears.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                write_web_app_files(&data_home, &exe, &plan, favicon.as_deref())
            })).unwrap_or_else(|_| Err("the installer stopped unexpectedly".into()));
            let (ok, note, error) = match outcome { Ok(note) => (true, note, None), Err(e) => (false, None, Some(e)) };
            let payload = json!({
                "ok": ok, "error": error.unwrap_or_default(), "note": note.unwrap_or_default(),
                "slug": plan.slug, "name": plan.name, "url": plan.start_url, "scope": plan.scope,
                "exe": exe.to_string_lossy(),
                "shortcuts": plan.shortcuts.iter().map(|(n, u)| json!({"name": n, "url": u})).collect::<Vec<_>>(),
            }).to_string();
            post_task(ThreadId::UI, Some(&mut WebAppInstalled::new(payload)));
        });
        Some(())
    }

    /// Launch (or, if it is already running, focus) an app window: the
    /// app's own profile turns a second launch into an activation.
    fn launch_web_app(&self, slug: &str, url: &str, scope: &str, name: &str) -> bool {
        // The AppImage itself when running from one (not its mount copy).
        let Some(exe) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file())
            .or_else(|| std::env::current_exe().ok()) else { return false };
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--ozone-platform=x11")
            .arg(format!("--browsella-app-id={slug}"))
            .arg(format!("--browsella-app-url={url}"))
            .arg(format!("--browsella-app-scope={scope}"))
            .arg(format!("--browsella-app-name={name}"));
        if self.style == RuntimeStyle::CHROME { cmd.arg("--browsella-style=chrome"); }
        if !self.frameless { cmd.arg("--browsella-decorated"); }
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        spawn_detached(&mut cmd)
    }

    /// Worker result for install_web_app (UI thread).
    fn finish_web_app_install(&mut self, payload: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) else { return };
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
        let (slug, name, url, scope) = (text("slug"), text("name"), text("url"), text("scope"));
        if v.get("ok").and_then(|x| x.as_bool()) != Some(true) || !web_app::valid_slug(&slug) {
            self.web_app_status = Some(("error".into(), format!("Couldn’t install {name}: {}", text("error"))));
            return;
        }
        let shortcuts: Vec<session::WebAppShortcut> = v.get("shortcuts").and_then(|s| s.as_array()).into_iter().flatten()
            .filter_map(|s| Some(session::WebAppShortcut { name: s.get("name")?.as_str()?.to_owned(), url: s.get("url")?.as_str()?.to_owned() }))
            .collect();
        if let Some(existing) = self.web_apps.iter_mut().find(|a| a.slug == slug) {
            existing.name = name.clone();
            existing.url = url.clone();
            existing.shortcuts = shortcuts;
            existing.scope = scope.clone();
        } else {
            self.web_apps.push(session::WebApp { slug: slug.clone(), name: name.clone(), url: url.clone(), shortcuts, scope: scope.clone() });
        }
        self.save_session(false);
        // Launch (or, if it is already running, focus) the app window: the
        // app's own profile turns a second launch into an activation.
        let note = text("note");
        self.web_app_status = Some(if self.launch_web_app(&slug, &url, &scope, &name) {
            if note.is_empty() { ("installed".into(), name) } else { ("warning".into(), format!("{name} is installed. {note}")) }
        } else {
            ("error".into(), format!("{name} was installed but its window couldn’t be opened. Open it from your app launcher."))
        });
    }

    /// Remove an installed web app: stop its running window, delete its
    /// desktop entry, icons, and per-app profile storage, drop the record.
    fn remove_web_app(&mut self, slug: &str) -> Option<()> {
        if !web_app::valid_slug(slug) { return None; }
        let record = self.web_apps.iter().find(|a| a.slug == slug)?.clone();
        let pids = web_app_pids(slug, &record.url);
        if let Ok(mut removing) = REMOVING_APPS.lock() { removing.push(slug.to_owned()); }
        let slug_owned = slug.to_owned();
        // Off the UI thread: the app must have exited before its profile is
        // deleted, or the dying process writes it back as an orphan.
        std::thread::spawn(move || {
            stop_processes(&pids, std::time::Duration::from_secs(5));
            if let Some(data_home) = user_data_home() {
                remove_web_app_files(&data_home, &slug_owned);
                refresh_desktop_databases(&data_home);
            }
            let config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
            if let Some(root) = config_home {
                let _ = std::fs::remove_dir_all(root.join("browsella-apps").join(&slug_owned));
            }
            if let Ok(mut removing) = REMOVING_APPS.lock() { removing.retain(|s| *s != slug_owned); }
        });
        self.web_apps.retain(|a| a.slug != slug);
        self.save_session(false);
        Some(())
    }

    /// Open (or switch) the popover view, or hide it when `kind` is `None`.
    /// The main chrome view renders no popovers in native mode; it only sends
    /// the kind and mirrors the pressed state we echo back.
    fn set_popover(&mut self, kind: Option<String>) -> Option<()> {
        // Nothing opens over a fullscreen video.
        if kind.is_some() && self.page_fullscreen.get().is_some() { return None; }
        if kind.as_ref().is_some_and(|name| !POPOVER_KINDS.contains(&name.as_str()) && tab_menu_anchor(name).is_none()
            && asks::kind().as_ref() != Some(name)) { return None; }
        let was_ask = self.popover_kind.as_ref().is_some_and(|name| name.starts_with("ask:"));
        if asks::kind() != kind { asks::cancel(); }
        if self.popover_kind.as_deref() != kind.as_deref() {
            self.capture_popover_ghost();
            self.popover_gen.set(self.popover_gen.get() + 1);
            self.popover_sample_pending.set(false);
            self.popover_shown.set(false);
            self.popover_ready.set(false);
            self.popover_quiet.set(false);
        }
        if kind.is_some() { self.close_ext_popup(); }
        match &kind {
            None => {
                // Closing a focused popover (Escape, a menu item) hands focus back to the chrome.
                if was_ask { self.refocus(); }
                else if self.popover.as_ref().is_some_and(|view| View::from(view).has_focus() != 0) {
                    self.chrome.request_focus();
                }
                if let Some(frame) = self.popover_frame() {
                    let _ = frame.execute_java_script(Some(&"location.hash = '';".into()), None, 0);
                }
                // The surface retracts the overlay via PopoverGone when its
                // card unmounts; this delayed hide is only a backstop.
                if self.popover.is_some() {
                    post_delayed_task(ThreadId::UI, Some(&mut HidePopover::new()), 170);
                }
            }
            Some(name) => {
                if self.popover.is_none() {
                    let url = format!("{POPOVER}#{name}");
                    let router = BrowserSideRouter::new(MessageRouterConfig::default());
                    router.add_handler(Arc::new(Queries), false);
                    let view = chrome_view(&url, PopoverClient::new(router));
                    view.set_visible(0);
                    // While showing the omnibox suggestions the popover view
                    // must never take keyboard focus: showing a focusable
                    // BrowserView steals it from the omnibox and the first
                    // keystrokes land in the popover view instead.
                    View::from(&view).set_focusable(if name == "suggestions" { 0 } else { 1 });
                    // Suggestions must never activate (can_activate=0): an
                    // activatable overlay steals host focus when shown,
                    // stopping omnibox typing after the first character.
                    // Other popovers keep activation for their inputs.
                    let activatable = name != "suggestions";
                    let overlay = self.window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM,
                        if activatable { 1 } else { 0 })?;
                    let (width, height) = self.popover_size;
                    overlay.set_bounds(Some(&Rect { x: 0, y: 0, width, height }));
                    overlay.set_visible(0);
                    self.popover_rect.set(-1); self.popover_activatable = activatable;
                    self.popover = Some(view);
                    self.popover_overlay = Some(overlay);
                } else if self.popover_kind.as_deref() != Some(name.as_str()) {
                    // Hide until the new card's size arrives and its corners
                    // have been sampled from the page pixels beneath.
                    if let Some(overlay) = &self.popover_overlay { overlay.set_visible(0); }
                    self.popover_up.set(false);
                    // Activation must match the new kind (see creation): a
                    // reused activatable overlay steals omnibox host focus
                    // when switching to suggestions, so destroy+re-add the
                    // overlay controller with the right can_activate flag.
                    let needed = name != "suggestions";
                    if needed != self.popover_activatable {
                        if let Some(view) = self.popover.clone() {
                            let window = self.window.clone();
                            if let Some(old) = self.popover_overlay.take() { old.destroy(); }
                            if let Some(overlay) = window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, if needed { 1 } else { 0 }) {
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
                    View::from(view).set_focusable(if name == "suggestions" { 0 } else { 1 });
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
            // A size report may already have arrived while kind was None
            // (surface mount race): kick the sample cycle now that a kind
            // is set, or the card would stay hidden at initial bounds.
            if let Some(overlay) = &self.popover_overlay { overlay.set_visible(0); }
            self.popover_sample_pending.set(true);
            post_delayed_task(ThreadId::UI, Some(&mut SamplePopoverCorners::new(self.popover_gen.get(), 0)), 30);
        }
        // Suggestions: the popover view is non-focusable (see set_focusable
        // above), but showing its activatable overlay still steals host
        // focus in practice; PopoverSize re-asserts chrome host focus for
        // suggestions after showing it (see there).
        Some(())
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

    fn chrome_event(&self, name: &str) -> Option<()> {
        let frame = self.chrome.browser()?.main_frame()?;
        let script = format!("dispatchEvent(new Event({}));", serde_json::to_string(&format!("browsella-{name}")).ok()?);
        frame.execute_java_script(Some(&script.as_str().into()), Some(&CHROME.into()), 0);
        Some(())
    }

    /// Report install results to the popover view too: in native mode the
    /// Extensions card (and its form) live there, not in the header view.
    fn popover_event(&self, name: &str) {
        let Some(frame) = self.popover_frame() else { return };
        let Ok(encoded) = serde_json::to_string(&format!("browsella-{name}")) else { return };
        let script = format!("dispatchEvent(new Event({encoded}));");
        let _ = frame.execute_java_script(Some(&script.as_str().into()), None, 0);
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
    }

    /// True when an ext popup is open but keyboard focus has moved to a
    /// view outside it (a tab page, the chrome, or the popover surface).
    /// CEF Views has no window mouse-down callback, so page clicks (which
    /// never reach the chrome view's pointerdown handler) are detected by
    /// the resulting focus change on the next bridge poll (<=250ms).
    fn ext_outside_focused(&self) -> bool {
        let Some(ext) = &self.ext_popup else { return false };
        if !self.ext_shown.get() { return false; }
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

    /// Page video fullscreen follows the page: the window enters fullscreen
    /// with it and leaves it again on exit (unless it was fullscreen before).
    fn set_page_fullscreen(&mut self, id: i32, on: bool) {
        match (on, self.page_fullscreen.get()) {
            (true, None) => {
                self.close_ext_popup();
                let _ = self.set_popover(None);
                self.page_fullscreen.set(Some((id, self.window.is_fullscreen() != 0)));
                FULLSCREEN_REACHED.set(false);
                self.window.set_fullscreen(1);
                self.window.set_accelerator(4, 0x1B, 0, 0, 0, 1);
            }
            (false, Some((current, was_full))) if current == id => {
                self.page_fullscreen.set(None);
                if !was_full { self.window.set_fullscreen(0); }
                self.window.remove_accelerator(4);
            }
            _ => return,
        }
        self.layout_views();
    }

    /// Leaving the fullscreen tab (switch/close) ends its page fullscreen.
    fn end_page_fullscreen_if_inactive(&self) {
        let Some((id, was_full)) = self.page_fullscreen.get() else { return };
        let active = self.tabs.get(self.active).and_then(|t| t.browser()).map(|b| b.identifier());
        if active == Some(id) { return; }
        self.page_fullscreen.set(None);
        if !was_full { self.window.set_fullscreen(0); }
        self.window.remove_accelerator(4);
        if let Some(host) = self.tabs.iter().filter_map(|t| t.browser()).find(|b| b.identifier() == id).and_then(|b| b.host()) {
            host.exit_fullscreen(1);
        }
    }

    fn tab_focused(&self) -> bool {
        let Some(focused) = self.window.focused_view() else { return false };
        self.tabs.iter().any(|t| { let mut v = View::from(t); focused.is_same(Some(&mut v)) != 0 })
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
            else if self.popover_shown_at.get().is_some_and(|t| t.elapsed().as_secs() >= 6) { let _ = self.set_popover(None); }
        }
        if !matches!(command, Command::Popover { .. }) && self.popover_shown.get() && !self.popover_quiet.get()
            && self.popover_kind.as_ref().is_some_and(|kind| !kind.starts_with("ask:") || asks::anchor(kind).is_some()) && self.tab_focused()
            && !self.popover_shown_at.get().is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400)) {
            let _ = self.set_popover(None);
        }
        if self.tab_menu_open.get() && self.tab_focused() {
            self.tab_menu_open.set(false);
            self.chrome_event("close-tab-menu");
        }
        let active = self.tabs.get(self.active)?.browser()?;
        asks::ACTIVE_TAB.store(active.identifier(), Ordering::Relaxed);
        if asks::tab().is_some_and(|tab| tab != active.identifier()) { let _ = self.set_popover(None); }
        if matches!(command, Command::Navigate { .. } | Command::Stop | Command::Back | Command::Forward | Command::Reload)
            && self.startup_link.as_ref().and_then(|(tab, _)| tab.browser()).is_some_and(|b| b.identifier() == active.identifier()) {
            self.startup_link = None;
        }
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
                refresh_top_sites(&self.history);
            }
            Command::DeleteHistory { urls } => {
                if urls.len() > 160 { return None; }
                self.history.retain(|visit| !urls.iter().any(|url| url == &visit.url));
                refresh_top_sites(&self.history);
            }
            Command::RetryDownload { url } => {
                let url = url.trim();
                if web_url(url).is_none() || url.len() > 8192 { return None; }
                active.host()?.start_download(Some(&url.into()));
            }
            Command::ImportFromBrowser { source } => {
                self.import_browser(&source)?;
            }
            Command::OpenPage { page } => {
                if !["history", "downloads", "bookmarks", "extensions"].contains(&page.as_str()) { return None; }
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
            }
            Command::SetTabFreezing { minutes } => { tab_freezer::set_minutes(minutes).ok()?; }
            Command::OpenReader => { let _ = self.set_popover(None); reader_view::open(&active)?; }
            Command::StopFind => {
                active.host()?.stop_finding(1);
                MATCHES.with_borrow_mut(|results| results.remove(&active.identifier()));
            }
            Command::Stop => {
                active.stop_load();
            }
            Command::ResolvePermission { id, allow } => content_requests::resolve_permission(&active, &id, allow)?,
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
            Command::Reload => active.reload(),
            Command::Navigate { input } => {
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
                    active.main_frame()?.load_url(Some(&url.as_str().into()));
                    // Web pages clear to opaque white (CEF default), matching
                    // a normal page background during loads/resizes.
                    self.tabs[self.active].set_background_color(0xffff_ffff);
                    if let Some(cell) = self.tab_bg_colours.get(self.active) { cell.set(0xffff_ffff); }
                    self.remember_tab(active.identifier());
                }
            }
            Command::Resize { height, overlay_height, sidebar_width } if height >= 20 => {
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
                    || SIDEBAR_WIDTH.load(Ordering::Relaxed) != sidebar_w;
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
            Command::Popover { kind } => { self.set_popover(kind)?; }
            Command::Answer { id, ok, text, item } => {
                asks::answer(id, ok.then_some(asks::Answer { text, item }))?;
                let _ = self.set_popover(None);
            }
            Command::PopoverSize { width, height } => {
                // The card's edges arrive in device pixels. CEF sizes a view
                // to round(DIP * scale) pixels: take the largest DIP size that
                // stays on the card, so its rim is neither cut nor followed by
                // a strip of view background.
                let scale = self.window.display().map_or(1.0, |d| d.device_scale_factor() as f64).max(0.5);
                let to_dip = |px: i32| popover_dip(px, scale);
                let (width, height) = (to_dip(width), to_dip(height));
                let window = self.window.size();
                let size = (width.clamp(160, window.width.max(160)), height.clamp(48, window.height.max(48)));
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
                    if let Some(overlay) = &self.popover_overlay { overlay.set_visible(0); }
                    self.popover_sample_pending.set(true);
                    post_delayed_task(ThreadId::UI, Some(&mut SamplePopoverCorners::new(self.popover_gen.get(), 0)), 30);
                }
            }
            Command::PopoverGone => {
                // An old exit animation can finish after another menu opens.
                // Only a closed menu can acknowledge its own unmount.
                if self.popover_kind.is_some() { return Some("{}".into()); }
                if let Some(overlay) = &self.popover_overlay { overlay.set_visible(0); }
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
            Command::FocusFind => { let _ = self.set_popover(None); self.chrome_event("find")?; }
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
            Command::Activate { id } => { self.active = find(id)?; self.tabs_dirty.set(true); self.remember_tab(id); self.show_active(); }
            Command::Close { id } => {
                leave::close_tab(&self.tabs[find(id)?].browser()?);
            }
            Command::CloseLeft => {
                // Pinned tabs sit first (as the UI draws them) and are kept.
                for tab in self.tabs.iter().take(self.active).skip(self.pinned_count()) { if let Some(browser) = tab.browser() { leave::close_tab(&browser); } }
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
                let index = mru.iter().position(|id| *id == active_id).unwrap_or(0);
                let len = mru.len();
                let next_index = match direction.as_str() {
                    "next" => (index + 1) % len,
                    "prev" => (index + len - 1) % len,
                    _ => return None,
                };
                let next_id = mru[next_index];
                self.active = find(next_id)?;
                self.show_active();
            }
            Command::Pin { id, pinned } => {
                if find(id).is_none() { return None; }
                self.remember_tab(id);
                if pinned { self.pinned.insert(id); } else { self.pinned.remove(&id); }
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
                    self.bookmarks.push(session::Bookmark { url: canonical, title: label });
                }
            }
            Command::RemoveBookmark { url } => {
                let target = url.trim();
                self.bookmarks.retain(|b| b.url != target);
            }
            Command::ReopenClosedTab => {
                let (url, index, pinned) = self.closed_tabs.pop()?;
                if self.tabs.len() >= 128 { return None; }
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
                    if pinned { self.pinned.insert(browser.identifier()); }
                    self.remember_tab(browser.identifier());
                }
                self.tabs_dirty.set(true);
                self.show_active();
            }
            Command::MoveTab { id, to } => {
                let from = find(id)?;
                self.move_tab(from, to.min(self.tabs.len() - 1));
            }
            Command::DuplicateTab { id } => {
                let index = find(id)?;
                if self.tabs.len() >= 128 { return None; }
                let url = CefString::from(&self.tabs[index].browser()?.main_frame()?.url()).to_string();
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
                if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); }
                self.show_active();
            }
            Command::CloseOthers { id } => {
                if find(id).is_none() { return None; }
                for browser in self.tabs.iter().filter_map(|tab| tab.browser()) {
                    if browser.identifier() != id && !self.pinned.contains(&browser.identifier()) { leave::close_tab(&browser); }
                }
            }
            Command::SetMuted { id, muted } => {
                let index = find(id)?;
                self.tabs[index].browser()?.host()?.set_audio_muted(muted as i32);
            }
            Command::Print => {
                let _ = self.set_popover(None);
                active.host()?.print();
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
                let index = (self.active + 1).min(self.tabs.len());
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
                if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); }
                self.close_ext_popup();
                let _ = self.set_popover(None);
                self.show_active();
            }
            Command::OpenExtensionPopup { dir, x, y } => {
                self.open_ext_popup(dir.trim(), x, y)?;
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
                self.session_path.as_ref()?;
                // The running AppImage's mount disappears on exit. Start the
                // replacement from the stable package on disk.
                let exe = std::env::var_os("APPIMAGE").map(PathBuf::from)
                    .filter(|path| path.is_absolute() && path.is_file())
                    .or_else(|| std::env::current_exe().ok())?;
                let mut cmd = std::process::Command::new(exe);
                cmd.arg("--ozone-platform=x11");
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
                    .stderr(std::process::Stdio::null())
                    .spawn().ok()?;
                post_task(ThreadId::UI, Some(&mut PerformWindowAction::new(self.window.clone(), WindowAction::Close)));
                return Some(r#"{"ok":true}"#.into());
            }
            Command::OpenExtensionsDir => {
                let dir = self.extensions_dir.as_ref()?;
                let _ = std::fs::create_dir_all(dir);
                if !spawn_detached(std::process::Command::new("xdg-open").arg(dir)) { return None; }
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
                } else if self.split_id.is_some() {
                    self.split_id = None;
                } else if self.tabs.len() >= 2 {
                    let partner_idx = if self.active + 1 < self.tabs.len() { self.active + 1 } else { self.active - 1 };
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
                let partner_id = self.split_id?;
                let partner_idx = find(partner_id)?;
                let active_id = active.identifier();
                if partner_idx == self.active { return None; }
                // Tabs are overlays, not panel children: the visual swap is
                // purely split_left/active feeding layout geometry below.
                self.active = partner_idx;
                self.split_id = Some(active_id);
                self.split_left = Some(partner_id);
                self.show_active();
            }
            Command::SetSitePermission { kind, decision } => {
                if !content_requests::is_permission_kind(&kind) { return None; }
                if !matches!(decision.as_deref(), None | Some("allow") | Some("deny")) { return None; }
                let url = CefString::from(&active.main_frame()?.url()).to_string();
                let origin = web_url(&url)?.origin().ascii_serialization();
                let key = format!("{origin}|{kind}");
                content_requests::set_chromium_permission(&active, &origin, &kind, decision.as_deref().map(|value| value == "allow"));
                match decision {
                    Some(value) => { self.site_permissions.insert(key, value); }
                    None => { self.site_permissions.remove(&key); }
                }
                while self.site_permissions.len() > 200 { self.site_permissions.pop_first(); }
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
            Command::GetPasswords => {
                return Some(json!({"passwords": self.passwords}).to_string());
            }
            Command::FillLogin { origin, username } => {
                let frame = active.main_frame()?;
                if login_origin(&frame).as_deref() != Some(origin.as_str()) { return None; }
                let login = self.passwords.iter().find(|p| p.origin == origin && p.username == username)?;
                content_requests::fill_login(&frame, login)?;
            }
            Command::InstallWebApp => { self.install_web_app()?; }
            Command::RemoveWebApp { slug } => { self.remove_web_app(&slug)?; }
            Command::NewPrivateWindow => {
                let exe = std::env::current_exe().ok()?;
                let mut cmd = std::process::Command::new(exe);
                cmd.arg("--ozone-platform=x11").arg("--incognito");
                if self.style == RuntimeStyle::CHROME { cmd.arg("--browsella-style=chrome"); }
                if !self.frameless { cmd.arg("--browsella-decorated"); }
                cmd.stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                spawn_detached(&mut cmd);
            }
            Command::ClearBrowsingData => {
                self.history.clear();
                refresh_top_sites(&self.history);
                if let Some(cookies) = cookie_manager_get_global_manager(None) {
                    cookies.delete_cookies(None, None, None);
                }
            }
            Command::SetTheme { theme } => {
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
                    clean.push(session::Bookmark { url: canonical, title });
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
                self.active = index;
                if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); }
                self.show_active();
            }
            Command::NewTab => {
                if self.tabs.len() >= 128 { return None; }
                self.add_tab(START, RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                self.active = self.tabs.len() - 1;
                if let Some(browser) = self.tabs[self.active].browser() { self.remember_tab(browser.identifier()); }
                self.show_active();
            }
        }
        let active = self.tabs.get(self.active)?.browser()?;
        let tabs: Vec<_> = self.tabs.iter().filter_map(|view| {
            let browser = view.browser()?;
            let url = CefString::from(&browser.main_frame()?.url()).to_string();
            let title = TITLES.with_borrow(|titles| titles.get(&browser.identifier()).cloned());
            let failed = LOAD_FAILED.with_borrow(|failed| failed.contains(&browser.identifier()));
            let muted = browser.host().is_some_and(|host| host.is_audio_muted() != 0);
            Some(json!({"id": browser.identifier(), "url": url, "title": title, "failed": failed, "crashed": content_requests::crashed(browser.identifier()),
                "pinned": self.pinned.contains(&browser.identifier()), "muted": muted, "frozen": tab_freezer::is_frozen(browser.identifier()),
                "loading": browser.is_loading() != 0, "favicon": favicon_for(browser.identifier()),
                "failedUrl": content_requests::failed_url(browser.identifier())}))
        }).collect();
        self.save_session(false);
        let scale = (window_shape::scale_for(self.window.window_handle(), self.window.size().width) * 1000.0).round() as u32;
        if START_SCALE.swap(scale, Ordering::Relaxed) != scale { self.reload_start_tabs(); }
        let zoom = 100.0 * 1.2_f64.powf(active.host()?.zoom_level());
        // Ctrl+wheel zoom changes the level natively: keep the start
        // background's counter-zoom in step (state polls see every change).
        thread_local! { static START_ZOOM: std::cell::Cell<(i32, i64)> = const { std::cell::Cell::new((-1, 100)) }; }
        if let Some(frame) = active.main_frame().filter(|f| CefString::from(&f.url()).to_string().starts_with(START)) {
            let key = (active.identifier(), zoom.round() as i64);
            if START_ZOOM.with(|c| c.replace(key)) != key { apply_start_zoom(&frame, active.host()?.zoom_level()); }
        }
        let matches = MATCHES.with_borrow(|results| results.get(&active.identifier()).copied());
        // Extension meta (manifest + locales + icon bytes) is cached across
        // state builds — re-reading it per poll was the top idle cost.
        if self.ext_meta_cache.len() != self.extensions.len()
            || self.ext_meta_cache.iter().zip(self.extensions.iter()).any(|((d, _), cur)| d != cur) {
            self.ext_meta_cache = self.extensions.iter()
                .map(|dir| (dir.clone(), extensions::read_extension_meta(dir))).collect();
        }
        let extensions: Vec<_> = self.ext_meta_cache.iter().map(|(dir, meta)| {
            let enabled = !self.disabled_extensions.contains(dir) && !self.unapproved_extensions.contains(dir);
            let loaded = self.loaded_extensions.contains(dir);
            json!({
                "dir": dir, "id": &meta.id, "name": &meta.name, "version": &meta.version,
                "icon": &meta.icon, "popup": &meta.popup, "options": &meta.options,
                "permissions": &meta.permissions,
                "pinned": self.pinned_extensions.contains(dir),
                "enabled": enabled, "loaded": loaded,
                "unapproved": self.unapproved_extensions.contains(dir),
            })
        }).collect();
        let needs_restart = self.extensions.iter().any(|dir| {
            let enabled = !self.disabled_extensions.contains(dir) && !self.unapproved_extensions.contains(dir);
            let loaded = self.loaded_extensions.contains(dir);
            enabled != loaded
        });
        let site_permissions = {
            let origin = active.main_frame().and_then(|f| web_url(&CefString::from(&f.url()).to_string()))
                .map(|u| u.origin().ascii_serialization()).unwrap_or_default();
            json!({
                "notifications": self.site_permissions.get(&format!("{origin}|notifications")),
                "location": self.site_permissions.get(&format!("{origin}|location")),
                "camera": self.site_permissions.get(&format!("{origin}|camera")),
                "microphone": self.site_permissions.get(&format!("{origin}|microphone")),
            })
        };
        let traits = page_traits::get(&active);
        // Names only: passwords stay here until one is picked.
        let logins = active.main_frame().and_then(|frame| login_origin(&frame)).map_or_else(Vec::new, |origin|
            self.passwords.iter().filter(|p| p.origin == origin).map(|p| p.username.clone()).take(20).collect::<Vec<_>>());
        Some(json!({"tabs": tabs, "zoomPercent": zoom.round(), "findMatches": matches,
            "permission": content_requests::prompts(&active), "downloads": content_requests::downloads(),
            "history": self.history, "bookmarks": self.bookmarks, "extensions": extensions,
            "extensionInstall": extensions::current_install(),
            "needsRestart": needs_restart,
            "extensionsDir": self.extensions_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "importSources": self.cached_import_sources().iter().map(|s| json!({"id": s.id, "label": s.label, "bookmarks": s.bookmarks, "history": s.history})).collect::<Vec<_>>(),
            "importResult": self.import_result,
            "canReopenClosed": !self.closed_tabs.is_empty(), "splitId": self.split_id, "isPrivate": self.private,
            "blockingEnabled": network_blocker::enabled(),
            "tabFreezeMinutes": tab_freezer::minutes(),
            "omni": {"query": self.omni_query, "open": self.omni_open, "index": self.omni_index},
            "blockedRequests": network_blocker::blocked_for(active.identifier()), "shortcuts": self.shortcuts,
            "restoreTabs": self.restore_tabs,
            "autoUpdate": self.auto_update,
            "sitePermissions": site_permissions, "logins": logins,
            "startShortcuts": self.start_shortcuts,
            "extPopupOpen": self.ext_popup.is_some(), "ask": asks::card(),
            "extPopupDir": if self.ext_popup.is_some() { self.ext_popup_dir.clone() } else { None },
            "activeId": active.identifier(), "downloadsDir": self.downloads_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "canGoBack": active.can_go_back()!=0,
            "canGoForward": active.can_go_forward()!=0,
            "readable": !content_requests::owns_error(active.identifier())
                && active.main_frame().is_some_and(|frame| web_url(&CefString::from(&frame.url()).to_string()).is_some()),
            "readerOpenTab": reader_view::open_tab(),
            "installable": traits.0, "article": traits.1,
            "appName": self.app_name, "webApps": self.web_apps,
            "appInstall": self.web_app_status.as_ref().map(|(state, text)| json!({"state": state, "text": text})),
            "appIcon": self.app_name.as_ref().and_then(|_| favicon_for(active.identifier())
                .or_else(|| HOST_FAVICONS.lock().ok().and_then(|m| {
                    let url = CefString::from(&active.main_frame()?.url()).to_string();
                    let host = Url::parse(&url).ok()?.host_str()?.to_owned();
                    m.get(&host).cloned()
                }))),
            "customFrame": self.frameless, "maximized": self.window.is_maximized()!=0}).to_string())
    }

    /// Import bookmarks + history from another locally installed browser.
    /// Chromium-family profiles contribute their `Bookmarks` JSON and
    /// `History` sqlite; Firefox profiles their `places.sqlite`. Databases
    /// are copied to a temp dir first (the originals may be locked by the
    /// running browser) and read with the system sqlite3 CLI. Passwords and
    /// cookies are never read.
    fn merge_passwords(&mut self, incoming: Vec<session::StoredPassword>) -> usize {
        let mut added = 0;
        for entry in incoming {
            if let Some(existing) = self.passwords.iter_mut().find(|p| p.origin == entry.origin && p.username == entry.username) {
                if existing.password != entry.password {
                    existing.password = entry.password;
                    added += 1;
                }
            } else if self.passwords.len() < 2000 {
                self.passwords.push(entry);
                added += 1;
            }
        }
        if added > 0 {
            if let Some(path) = &self.passwords_path {
                let _ = session::save_passwords(path, &self.passwords);
            }
        }
        added
    }

    fn import_chromium_passwords(&mut self, dir: &std::path::Path, tmpdir: &std::path::Path, keys: &[[u8; 16]]) -> usize {
        let Some(db) = copy_sqlite(&dir.join("Login Data"), tmpdir, "logins-db") else { return 0 };
        let rows = sqlite_json(&db, "SELECT origin_url, username_value, hex(password_value) AS pw FROM logins WHERE username_value != '' AND password_value IS NOT NULL LIMIT 2000");
        let mut incoming = Vec::new();
        for row in rows {
            let (Some(origin_raw), Some(username), Some(pw_hex)) = (
                row.get("origin_url").and_then(|v| v.as_str()),
                row.get("username_value").and_then(|v| v.as_str()),
                row.get("pw").and_then(|v| v.as_str()),
            ) else { continue };
            let Some(origin) = normalize_origin(origin_raw) else { continue };
            let Some(password) = chromium_decrypt_to_string(keys, pw_hex) else { continue };
            if username.is_empty() || password.is_empty() { continue; }
            incoming.push(session::StoredPassword {
                origin,
                username: username.chars().take(512).collect(),
                password: password.chars().take(1024).collect(),
            });
        }
        self.merge_passwords(incoming)
    }

    /// `same_site` uses Chromium's column values (-1 unspecified, 0 none, 1 lax, 2 strict).
    fn set_imported_cookie(&self, manager: &CookieManager, host: &str, name: &str, value: &str, path: &str, secure: bool, httponly: bool, expires_basetime: i64, same_site: i64) -> bool {
        let url = format!("{}://{}{}", if secure { "https" } else { "http" }, host.trim_start_matches('.'), if path.is_empty() { "/" } else { path });
        let cookie = Cookie {
            size: std::mem::size_of::<Cookie>(),
            name: name.into(), value: value.into(), domain: imported_cookie_domain(host).into(), path: path.into(),
            secure: secure as i32, httponly: httponly as i32,
            creation: Basetime { val: 0 }, last_access: Basetime { val: 0 },
            has_expires: (expires_basetime > 0) as i32, expires: Basetime { val: expires_basetime },
            same_site: match same_site { 0 if secure => CookieSameSite::NO_RESTRICTION, 1 => CookieSameSite::LAX_MODE, 2 => CookieSameSite::STRICT_MODE, _ => CookieSameSite::UNSPECIFIED },
            priority: CookiePriority::MEDIUM,
        };
        manager.set_cookie(Some(&url.as_str().into()), Some(&cookie), None) != 0
    }

    fn import_chromium_cookies(&mut self, dir: &std::path::Path, tmpdir: &std::path::Path, keys: &[[u8; 16]]) -> usize {
        let src_db = [dir.join("Network/Cookies"), dir.join("Cookies")].into_iter().find(|p| p.is_file());
        let Some(src_db) = src_db else { return 0 };
        let Some(db) = copy_sqlite(&src_db, tmpdir, "cookies-db") else { return 0 };
        let now_chrome = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros() as i64).unwrap_or(0) + 11_644_473_600_000_000;
        let rows = sqlite_json(&db, &format!("SELECT host_key, name, hex(encrypted_value) AS enc, value, path, expires_utc, is_secure, is_httponly, samesite FROM cookies WHERE expires_utc <= 0 OR expires_utc > {now_chrome} LIMIT 5000"));
        let Some(manager) = cookie_manager_get_global_manager(None) else { return 0 };
        let mut added = 0;
        for row in rows {
            let host = row.get("host_key").and_then(|v| v.as_str()).unwrap_or("");
            let name = row.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if host.is_empty() || name.is_empty() { continue; }
            let enc = row.get("enc").and_then(|v| v.as_str()).unwrap_or("");
            let value = if !enc.is_empty() {
                chromium_decrypt_cookie_value(keys, enc, host)
            } else {
                row.get("value").and_then(|v| v.as_str()).map(|s| s.to_owned())
            };
            let Some(value) = value else { continue };
            let path = row.get("path").and_then(|v| v.as_str()).unwrap_or("/");
            let secure = row.get("is_secure").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let httponly = row.get("is_httponly").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let expires = row.get("expires_utc").and_then(|v| v.as_i64()).unwrap_or(0);
            let same_site = row.get("samesite").and_then(|v| v.as_i64()).unwrap_or(-1);
            if self.set_imported_cookie(&manager, host, name, &value, path, secure, httponly, expires, same_site) { added += 1; }
        }
        if added > 0 { manager.flush_store(None); }
        added
    }

    fn import_firefox_cookies(&mut self, dir: &std::path::Path, tmpdir: &std::path::Path) -> usize {
        let Some(db) = copy_sqlite(&dir.join("cookies.sqlite"), tmpdir, "moz-cookies-db") else { return 0 };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let rows = sqlite_json(&db, &format!("SELECT name, value, host, path, expiry, isSecure, isHttpOnly, sameSite FROM moz_cookies WHERE expiry < 0 OR expiry > {now} LIMIT 5000"));
        let Some(manager) = cookie_manager_get_global_manager(None) else { return 0 };
        let mut added = 0;
        for row in rows {
            let (Some(name), Some(value), Some(host)) = (
                row.get("name").and_then(|v| v.as_str()),
                row.get("value").and_then(|v| v.as_str()),
                row.get("host").and_then(|v| v.as_str()),
            ) else { continue };
            if name.is_empty() || host.is_empty() { continue; }
            let path = row.get("path").and_then(|v| v.as_str()).unwrap_or("/");
            let secure = row.get("isSecure").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let httponly = row.get("isHttpOnly").and_then(|v| v.as_i64()).unwrap_or(0) != 0;
            let expiry = row.get("expiry").and_then(|v| v.as_i64()).unwrap_or(0);
            let basetime = if expiry > 0 { (expiry + 11_644_473_600) * 1_000_000 } else { 0 };
            // Firefox: 1 lax, 2 strict; 0 also means "not set", so leave it unspecified.
            let same_site = row.get("sameSite").and_then(|v| v.as_i64()).filter(|v| *v == 1 || *v == 2).unwrap_or(-1);
            if self.set_imported_cookie(&manager, host, name, value, path, secure, httponly, basetime, same_site) { added += 1; }
        }
        if added > 0 { manager.flush_store(None); }
        added
    }

    fn import_firefox_passwords(&mut self, dir: &std::path::Path, tmpdir: &std::path::Path) -> usize {
        let ffdir = tmpdir.join("ff");
        if std::fs::create_dir_all(&ffdir).is_err() { return 0; }
        for file in ["key4.db", "cert9.db", "pkcs11.txt", "logins.json"] {
            let src = dir.join(file);
            if src.is_file() { let _ = std::fs::copy(&src, ffdir.join(file)); }
        }
        if !ffdir.join("key4.db").is_file() || !ffdir.join("logins.json").is_file() { return 0; }
        let script = r#"
import ctypes, json, sys, base64
src, logins_path = sys.argv[1], sys.argv[2]
try:
    nss = ctypes.CDLL("libnss3.so")
except OSError:
    sys.exit(4)
class SECItem(ctypes.Structure):
    _fields_ = [("type", ctypes.c_uint), ("data", ctypes.POINTER(ctypes.c_ubyte)), ("len", ctypes.c_uint)]
nss.NSS_Init.argtypes = [ctypes.c_char_p]
nss.NSS_Init.restype = ctypes.c_int
nss.PK11SDR_Decrypt.argtypes = [ctypes.POINTER(SECItem), ctypes.POINTER(SECItem), ctypes.c_void_p]
nss.PK11SDR_Decrypt.restype = ctypes.c_int
if nss.NSS_Init(src.encode()) != 0:
    sys.exit(3)
with open(logins_path) as f:
    data = json.load(f)
out = []
for e in data.get("logins", []):
    vals = []
    ok = True
    for field in ("encryptedUsername", "encryptedPassword"):
        raw = base64.b64decode(e[field])
        buf = (ctypes.c_ubyte * len(raw)).from_buffer_copy(raw)
        item_in = SECItem(0, buf, len(raw))
        item_out = SECItem()
        if nss.PK11SDR_Decrypt(ctypes.byref(item_in), ctypes.byref(item_out), None) != 0:
            ok = False
            break
        vals.append(ctypes.string_at(item_out.data, item_out.len).decode("utf-8", "replace"))
    if ok:
        out.append([e.get("hostname", ""), vals[0], vals[1]])
sys.stdout.write(json.dumps(out))
"#;
        let Ok(output) = std::process::Command::new("python3")
            .args(["-I", "-c", script, &ffdir.to_string_lossy(), &ffdir.join("logins.json").to_string_lossy()])
            .output() else { return 0 };
        if !output.status.success() { return 0; }
        let Ok(rows) = serde_json::from_slice::<Vec<Vec<String>>>(&output.stdout) else { return 0 };
        let mut incoming = Vec::new();
        for row in rows {
            if row.len() != 3 { continue; }
            let Some(origin) = normalize_origin(&row[0]) else { continue };
            if row[1].is_empty() || row[2].is_empty() { continue; }
            incoming.push(session::StoredPassword {
                origin,
                username: row[1].chars().take(512).collect(),
                password: row[2].chars().take(1024).collect(),
            });
        }
        self.merge_passwords(incoming)
    }

    fn cached_import_sources(&mut self) -> Vec<ImportSource> {
        let fresh = self.import_sources_cache.as_ref()
            .is_some_and(|(at, _)| at.elapsed() < std::time::Duration::from_secs(30));
        if !fresh {
            self.import_sources_cache = Some((std::time::Instant::now(), import_sources()));
        }
        self.import_sources_cache.as_ref().unwrap().1.clone()
    }

    fn import_browser(&mut self, source_id: &str) -> Option<()> {
        let src = self.cached_import_sources().into_iter().find(|s| s.id == source_id)?;
        let label = src.label.clone();
        let (mut added_bookmarks, mut added_history) = (0usize, 0usize);
        let (mut added_cookies, mut added_passwords) = (0usize, 0usize);
        let mut imported_bookmarks: Vec<(String, String)> = Vec::new();
        if src.bookmarks && !src.firefox {
            if let Ok(text) = std::fs::read_to_string(src.dir.join("Bookmarks")) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    fn walk(node: &serde_json::Value, out: &mut Vec<(String, String)>) {
                        if node.get("type").and_then(|t| t.as_str()) == Some("url") {
                            if let (Some(url), Some(name)) = (node.get("url").and_then(|u| u.as_str()), node.get("name").and_then(|n| n.as_str())) {
                                out.push((url.to_string(), name.to_string()));
                            }
                        }
                        if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
                            for child in children { walk(child, out); }
                        }
                    }
                    if let Some(roots) = json.get("roots") {
                        for key in ["bookmark_bar", "other", "synced"] {
                            if let Some(node) = roots.get(key) { walk(node, &mut imported_bookmarks); }
                        }
                    }
                }
            }
        }
        if src.history || (src.firefox && src.bookmarks) {
            let db_name = if src.firefox { "places.sqlite" } else { "History" };
            let Some(tmpdir) = private_temp_dir("browsella-import") else { return None; };
            let copy = |from: &std::path::Path, to: &str| {
                let _ = std::fs::copy(from, tmpdir.join(to));
            };
            copy(&src.dir.join(db_name), "db");
            for suffix in ["-wal", "-shm"] {
                let wal = src.dir.join(format!("{db_name}{suffix}"));
                if wal.is_file() { copy(&wal, &format!("db{suffix}")); }
            }
            let db_path = tmpdir.join("db");
            let query_json = |sql: &str| -> Vec<serde_json::Value> {
                let output = std::process::Command::new("sqlite3")
                    .args(["-json", &db_path.to_string_lossy(), sql])
                    .output();
                match output.ok().and_then(|o| serde_json::from_slice::<Vec<serde_json::Value>>(&o.stdout).ok()) {
                    Some(rows) => rows,
                    None => Vec::new(),
                }
            };
            if src.firefox && src.bookmarks {
                for row in query_json("SELECT p.url AS url, ifnull(p.title,'') AS title FROM moz_bookmarks b JOIN moz_places p ON p.id = b.fk") {
                    if let (Some(url), Some(title)) = (row.get("url").and_then(|v| v.as_str()), row.get("title").and_then(|v| v.as_str())) {
                        imported_bookmarks.push((url.to_string(), title.to_string()));
                    }
                }
            }
            if src.history {
                let sql = if src.firefox {
                    "SELECT p.url AS url, ifnull(p.title,'') AS title, p.last_visit_date/1000000 AS t FROM moz_places p WHERE p.last_visit_date IS NOT NULL ORDER BY p.last_visit_date DESC LIMIT 500"
                } else {
                    "SELECT url, ifnull(title,'') AS title, last_visit_time AS t FROM urls WHERE last_visit_time > 0 ORDER BY last_visit_time DESC LIMIT 500"
                };
                let mut imported: Vec<Visit> = Vec::new();
                for row in query_json(sql) {
                    let (Some(url), Some(t)) = (row.get("url").and_then(|v| v.as_str()), row.get("t").and_then(|v| v.as_i64())) else { continue };
                    if url.len() > 8192 || web_url(url).is_none() { continue; }
                    let at = if src.firefox { t.max(0) as u64 } else { (t / 1_000_000).saturating_sub(11_644_473_600).max(0) as u64 };
                    let title = row.get("title").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.chars().take(200).collect::<String>());
                    imported.push(Visit { url: url.to_string(), title, count: 1, at });
                }
                let old_urls: std::collections::HashSet<&str> = self.history.iter().map(|v| v.url.as_str()).collect();
                let imported_urls: Vec<String> = imported.iter().map(|v| v.url.clone()).collect();
                let mut merged: Vec<Visit> = Vec::new();
                for visit in imported {
                    if let Some(existing) = self.history.iter().find(|v| v.url == visit.url) {
                        merged.push(Visit { url: visit.url.clone(), title: visit.title.or_else(|| existing.title.clone()), count: existing.count, at: visit.at.max(existing.at) });
                    } else {
                        merged.push(visit);
                    }
                }
                for existing in &self.history {
                    if !merged.iter().any(|v| v.url == existing.url) { merged.push(existing.clone()); }
                }
                merged.sort_by(|a, b| b.at.cmp(&a.at));
                merged.truncate(1000);
                // Count only entries that actually survived the cap.
                added_history = merged.iter().filter(|v| imported_urls.contains(&v.url) && !old_urls.contains(v.url.as_str())).count();
                self.history = merged;
                refresh_top_sites(&self.history);
            }
            let _ = std::fs::remove_dir_all(&tmpdir);
        }
        {
            let Some(tmpdir) = private_temp_dir("browsella-import-secrets") else { return None; };
            if src.firefox {
                added_cookies += self.import_firefox_cookies(&src.dir, &tmpdir);
                added_passwords += self.import_firefox_passwords(&src.dir, &tmpdir);
            } else {
                let keys = chromium_secret_keys();
                added_cookies += self.import_chromium_cookies(&src.dir, &tmpdir, &keys);
                added_passwords += self.import_chromium_passwords(&src.dir, &tmpdir, &keys);
            }
            let _ = std::fs::remove_dir_all(&tmpdir);
        }
        for (url, title) in imported_bookmarks {
            if url.len() > 8192 || web_url(&url).is_none() { continue; }
            if self.bookmarks.len() >= 5000 { break; }
            if self.bookmarks.iter().any(|b| b.url == url) { continue; }
            self.bookmarks.push(session::Bookmark { url, title: title.chars().take(200).collect() });
            added_bookmarks += 1;
        }
        self.import_result = Some(format!(
            "Imported {added_bookmarks} bookmark{}, {added_history} history entries, {added_cookies} cookies and {added_passwords} passwords from {label}.",
            if added_bookmarks == 1 { "" } else { "s" }));
        Some(())
    }

    /// Repaint start pages in place after a theme or appearance change.
    fn reload_start_tabs(&self) {
        for tab in &self.tabs {
            if let Some(browser) = tab.browser() {
                if browser.is_loading() == 0 && browser.main_frame()
                    .is_some_and(|f| CefString::from(&f.url()).to_string().starts_with(START))
                {
                    browser.reload();
                }
            }
        }
    }

    fn save_session(&mut self, force: bool) {
        // can_close saved the final session while every tab was alive; a
        // later save (load end, delayed save) would drop closing tabs.
        if SESSION_FINAL.load(Ordering::Relaxed) { return; }
        let Some(path) = &self.session_path else { return };
        let maximized = self.window.is_maximized() != 0;
        let size = self.window.size();
        let (width, height) = if maximized {
            self.saved_session.as_ref().map_or((1080, 720), |s| (s.width, s.height))
        } else { (size.width, size.height) };
        // Saved tab urls for opt-in session restore (web tabs only).
        let mut saved_tab_urls: Vec<String> = Vec::new();
        let mut saved_active_tab = 0usize;
        let mut saved_pinned_tabs: Vec<usize> = Vec::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some(browser) = tab.browser() {
                if let Some(frame) = browser.main_frame() {
                    let url = CefString::from(&frame.url()).to_string();
                    if web_url(&url).is_some() {
                        if i == self.active { saved_active_tab = saved_tab_urls.len(); }
                        if self.pinned.contains(&browser.identifier()) { saved_pinned_tabs.push(saved_tab_urls.len()); }
                        saved_tab_urls.push(url);
                    }
                }
            }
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
                && saved.saved_pinned_tabs == saved_pinned_tabs {
                return;
            }
        }
        // Debounce writes (state polls during drags changed size each poll
        // and fsynced per poll): at most one write per 2s unless forced.
        if !force {
            if let Some(at) = self.last_session_write.get() {
                if at.elapsed() < std::time::Duration::from_secs(2) {
                    if !self.session_save_scheduled.replace(true) {
                        post_delayed_task(ThreadId::UI, Some(&mut SaveSessionDelayed::new()), 2000);
                    }
                    return;
                }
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
            saved_pinned_tabs };
        if self.saved_session.as_ref() != Some(&next) {
            match next.save(path) {
                Ok(()) => {
                    self.saved_session = Some(next);
                    self.last_session_write.set(Some(std::time::Instant::now()));
                    self.session_save_scheduled.set(false);
                    self.tabs_dirty.set(false);
                }
                Err(error) => {
                    // Keep the path: a full disk can clear. The stamp spaces the retries.
                    eprintln!("Unable to save Browsella session: {error}");
                    self.last_session_write.set(Some(std::time::Instant::now()));
                    self.session_save_scheduled.set(false);
                }
            }
        }
    }
}

#[derive(Clone)]
struct ImportSource {
    id: String,
    label: String,
    dir: PathBuf,
    firefox: bool,
    bookmarks: bool,
    history: bool,
}

/// Locally installed browsers whose bookmarks/history can be imported.
/// Detected by profile directories under the config home that contain a
/// `Bookmarks`/`History` file (Chromium family) or `places.sqlite`
/// (Firefox). Recomputed per state build; paths are never sent to the UI.
fn import_sources() -> Vec<ImportSource> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let mut sources = Vec::new();
    for (id, label, rel) in [
        ("google-chrome", "Google Chrome", "google-chrome"),
        ("google-chrome-beta", "Google Chrome Beta", "google-chrome-beta"),
        ("chromium", "Chromium", "chromium"),
        ("brave", "Brave", "BraveSoftware/Brave-Browser"),
        ("edge", "Microsoft Edge", "microsoft-edge"),
        ("vivaldi", "Vivaldi", "vivaldi"),
        ("helium", "Helium", "net.imput.helium"),
        ("opera", "Opera", "opera"),
    ] {
        let root = config.join(rel);
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() { continue; }
            let bookmarks = path.join("Bookmarks").is_file();
            let history = path.join("History").is_file();
            if !bookmarks && !history { continue; }
            let name = entry.file_name().to_string_lossy().into_owned();
            sources.push(ImportSource {
                id: format!("{id}:{name}"),
                label: format!("{label} — {name}"),
                dir: path, firefox: false, bookmarks, history,
            });
        }
    }
    let firefox_root = home.join(".mozilla/firefox");
    if let Ok(entries) = std::fs::read_dir(&firefox_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("places.sqlite").is_file() {
                let name = entry.file_name().to_string_lossy().into_owned();
                sources.push(ImportSource {
                    id: format!("firefox:{name}"),
                    label: format!("Firefox — {name}"),
                    dir: path, firefox: true, bookmarks: true, history: true,
                });
            }
        }
    }
    sources.sort_by(|a, b| a.label.cmp(&b.label));
    sources
}

fn copy_dir_all(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &dst.join(entry.file_name()))?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), dst.join(entry.file_name()))?;
        }
    }
    Ok(())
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

/// Stable per-site slug for a web app's profile dir / desktop entry /
/// icon name. Derived from the URL only, so install and launch agree.
fn web_app_slug(url: &str) -> String {
    let Ok(u) = Url::parse(url) else { return "app".into() };
    let mut slug = String::new();
    let push = |slug: &mut String, s: &str| {
        for c in s.chars() {
            if c.is_ascii_alphanumeric() {
                slug.push(c.to_ascii_lowercase());
            } else if !slug.is_empty() && !slug.ends_with('-') {
                slug.push('-');
            }
        }
    };
    if let Some(host) = u.host_str() { push(&mut slug, host); }
    if let Some(segments) = u.path_segments() {
        for seg in segments.take(2) {
            if !slug.is_empty() { slug.push('-'); }
            push(&mut slug, seg);
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(64).collect::<String>().trim_end_matches('-').to_owned();
    if slug.is_empty() { "app".into() } else { slug }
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

pub(crate) fn spawn_detached(cmd: &mut std::process::Command) -> bool {
    match cmd.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || { let _ = child.wait(); });
            true
        }
        Err(_) => false,
    }
}

/// Refresh the desktop-entry / icon / KDE ksycoca databases so a newly
/// installed (or removed) web app shows up in the app grid and launchers
/// without a re-login. All best-effort, detached.
fn refresh_desktop_databases(data_home: &PathBuf) {
    let apps_dir = data_home.join("applications");
    let mut cmd = std::process::Command::new("update-desktop-database");
    cmd.arg(&apps_dir).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    spawn_detached(&mut cmd);
    for tool in ["kbuildsycoca6", "kbuildsycoca5"] {
        let mut cmd = std::process::Command::new(tool);
        cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if spawn_detached(&mut cmd) { break; }
    }
    let mut cmd = std::process::Command::new("gtk-update-icon-cache");
    cmd.args(["-f", "-t"]).arg(data_home.join("icons/hicolor"))
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    spawn_detached(&mut cmd);
}

const BROWSER_ENTRY: &str = "browsella.desktop";
const WEB_SCHEMES: [&str; 2] = ["x-scheme-handler/http", "x-scheme-handler/https"];

fn desktop_command(tool: &str, args: &[&str]) -> Option<String> {
    let executable = if tool == "browsella-kde" {
        std::env::current_exe().ok()?.parent()?.join(tool)
    } else { PathBuf::from(tool) };
    let out = std::process::Command::new(executable).args(args).env("LC_MESSAGES", "C")
        .stdin(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn browser_entry(exe: &std::path::Path) -> Option<String> {
    let path = exe.to_str()?;
    if !exe.is_absolute() || path.chars().any(char::is_control) { return None; }
    // xdg-utils first_word passes surrounding quotes literally to command -v.
    // Leave simple paths unquoted, but still escape every reserved character
    // in paths that require desktop-entry quoting.
    let exec = if path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._+-".contains(&b)) {
        path.to_owned()
    } else {
        let quoted = path.replace('\\', r"\\\\").replace('"', r#"\\""#)
        .replace('$', r"\\$").replace('`', r"\\`").replace('%', "%%");
        format!("\"{quoted}\"")
    };
    // Same identity as the packaged entry (packaging/appimage/browsella.desktop):
    // the window's WM_CLASS / app-id is "browsella", so StartupWMClass and
    // the file name agree and docks show one icon for pinned and running.
    Some(format!("[Desktop Entry]\nType=Application\nName=Browsella\nGenericName=Web Browser\nComment=Browse the web\nExec={exec} --ozone-platform=x11 %U\nIcon=browsella\nTerminal=false\nStartupNotify=true\nStartupWMClass=browsella\nCategories=Network;WebBrowser;\nMimeType=text/html;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;\nActions=NewWindow;PrivateWindow;\nX-Browsella-Generated=true\n\n[Desktop Action NewWindow]\nName=New Window\nExec={exec} --ozone-platform=x11 --new-window\n\n[Desktop Action PrivateWindow]\nName=Private Window\nExec={exec} --ozone-platform=x11 --incognito\n"))
}

/// Put Browsella's icon in the user's hicolor theme when no theme has it,
/// so the generated entry's Icon=browsella resolves for a non-integrated
/// AppImage. Sources: the AppImage's usr/share/icons, else the UI logo.
fn ensure_browser_icon(data_home: &std::path::Path) {
    let dirs = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut roots: Vec<PathBuf> = vec![data_home.to_path_buf()];
    roots.extend(std::env::split_paths(&dirs).filter(|p| p.is_absolute()));
    let has = roots.iter().any(|root| ["256x256/apps/browsella.png", "scalable/apps/browsella.svg", "128x128/apps/browsella.png"]
        .iter().any(|rel| root.join("icons/hicolor").join(rel).is_file()));
    if has { return; }
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from).filter(|p| p.is_absolute());
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
    let sources = [
        (appdir.as_ref().map(|a| a.join("usr/share/icons/hicolor/256x256/apps/browsella.png")), "256x256/apps/browsella.png"),
        (appdir.as_ref().map(|a| a.join("usr/share/icons/hicolor/scalable/apps/browsella.svg")), "scalable/apps/browsella.svg"),
        (exe_dir.as_ref().map(|d| d.join("ui/media/logo.png")), "256x256/apps/browsella.png"),
    ];
    for (src, rel) in sources {
        let Some(src) = src.filter(|p| p.is_file()) else { continue };
        let dest = data_home.join("icons/hicolor").join(rel);
        if dest.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::copy(&src, &dest).is_ok() { break; }
    }
}

fn ensure_browser_entry() -> Option<()> {
    let apps = user_data_home()?.join("applications");
    let path = apps.join(BROWSER_ENTRY);
    let dirs = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file())
        .or_else(|| std::env::current_exe().ok())?;
    let entry = browser_entry(&exe)?;
    // An entry we generated earlier is refreshed (the AppImage may have
    // moved or been renamed); anyone else's entry is left alone.
    let ours = std::fs::read_to_string(&path).ok().map(|text| text.contains("\nX-Browsella-Generated=true\n"));
    match ours {
        Some(false) => return Some(()),
        Some(true) if std::fs::read_to_string(&path).ok().as_deref() == Some(entry.as_str()) => return Some(()),
        Some(true) => {}
        None if std::env::split_paths(&dirs).any(|p| p.is_absolute() && p.join("applications").join(BROWSER_ENTRY).is_file()) => return Some(()),
        None => {}
    }
    std::fs::create_dir_all(&apps).ok()?;
    let tmp = apps.join(".browsella.desktop.tmp");
    std::fs::write(&tmp, entry.as_bytes()).ok()?;
    std::fs::rename(&tmp, &path).ok()?;
    if let Some(data_home) = user_data_home() { ensure_browser_icon(&data_home); }
    desktop_command("update-desktop-database", &[apps.to_str()?]);
    Some(())
}

fn is_plasma() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':')
        .any(|s| s.eq_ignore_ascii_case("KDE") || s.eq_ignore_ascii_case("Plasma"))
        || std::env::var_os("KDE_FULL_SESSION").is_some()
}

// Plasma's Default Applications panel uses KApplicationTrader for these
// schemes. Ask it directly, since generic XDG utilities can disagree with
// the service cache used by the launcher.
/// Browsers store host-only cookies without a leading dot. Giving those a Domain
/// attribute turned them into domain cookies, and `__Host-` cookies (which must
/// have no Domain) were rejected: GitHub then refused every form post.
/// The start background is laid out in px to line up with the chrome's copy of
/// the photo; it counter-zooms by the page zoom so it still fills the page.
fn apply_start_zoom(frame: &Frame, level: f64) {
    let factor = 1.2f64.powf(level);
    if !factor.is_finite() || factor <= 0.0 { return; }
    let script = format!("document.documentElement.style.setProperty('--page-zoom','{factor:.4}')");
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
}

fn imported_cookie_domain(host: &str) -> &str {
    if host.starts_with('.') { host } else { "" }
}

fn desktop_default(set: bool, plasma: bool, run: impl Fn(&str, &[&str]) -> Option<String>) -> &'static str {
    if !plasma { return browser_default(set, run); }
    if set {
        // Pick up new desktop files before looking up the service by ID.
        run("kbuildsycoca6", &[]);
        if run("browsella-kde", &["--set"]).is_none() {
            // Plasma 5 or an older Qt/KF runtime.
            browser_default(true, &run);
        } else {
            // xdg-settings check also consults the HTML association.
            run("xdg-mime", &["default", BROWSER_ENTRY, "text/html"]);
        }
        let key = ["--file", "kdeglobals", "--group", "General", "--key", "BrowserApplication"];
        // Compatibility for apps still using the legacy KDE preference.
        if run("kwriteconfig6", &[&key[..], &["--notify", BROWSER_ENTRY]].concat()).is_none() {
            run("kwriteconfig5", &[&key[..], &[BROWSER_ENTRY]].concat());
        }
        if run("kbuildsycoca6", &["--noincremental"]).is_none() {
            run("kbuildsycoca5", &["--noincremental"]);
        }
    }
    if let Some(handlers) = run("browsella-kde", &["--get"]) {
        if handlers.lines().eq([BROWSER_ENTRY, BROWSER_ENTRY]) { return "default"; }
        return if set { "unverified" } else { "other" };
    }
    browser_default(false, run)
}

// Run off the CEF UI thread. Check both schemes, even on desktops where
// xdg-settings reports success without changing the actual link handlers.
fn browser_default(set: bool, run: impl Fn(&str, &[&str]) -> Option<String>) -> &'static str {
    let query = |scheme: &str| {
        run("xdg-mime", &["query", "default", scheme]).filter(|s| !s.is_empty())
            .or_else(|| run("gio", &["mime", scheme])?.lines().next()?.split_once(": ").map(|(_, id)| id.trim().to_owned()))
    };
    if set {
        run("xdg-settings", &["set", "default-web-browser", BROWSER_ENTRY]);
        for scheme in WEB_SCHEMES {
            if query(scheme).as_deref() == Some(BROWSER_ENTRY) { continue; }
            run("xdg-mime", &["default", BROWSER_ENTRY, scheme]);
            if query(scheme).as_deref() != Some(BROWSER_ENTRY) {
                run("gio", &["mime", scheme, BROWSER_ENTRY]);
            }
        }
    }
    let handlers = WEB_SCHEMES.map(query);
    let default = if handlers.iter().all(Option::is_none) {
        run("xdg-settings", &["get", "default-web-browser"]).map(|s| s == BROWSER_ENTRY)
    } else {
        Some(handlers.iter().all(|h| h.as_deref() == Some(BROWSER_ENTRY)))
    };
    match default {
        Some(true) => "default",
        Some(false) if !set => "other",
        _ => "unverified",
    }
}

fn user_data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

/// Best-effort raster->PNG conversion via python3/PIL when present
/// (desktop icon themes need PNG; JPEG favicons are common).
fn raster_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    if bytes.starts_with(b"\x89PNG") { return Some(bytes.to_vec()); }
    let mut child = std::process::Command::new("python3")
        .args(["-c", "import sys;from PIL import Image;import io;im=Image.open(io.BytesIO(sys.stdin.buffer.read()));im.convert('RGBA').save(sys.stdout.buffer,'PNG')"])
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .spawn().ok()?;
    child.stdin.as_mut()?.write_all(bytes).ok()?;
    let out = child.wait_with_output().ok()?;
    (out.status.success() && out.stdout.starts_with(b"\x89PNG")).then_some(out.stdout)
}

/// Download a web-app icon: bounded size and time, http(s) only, redirects
/// capped. Runs on the install worker thread, never the UI thread.
fn fetch_icon_bytes(url: &str) -> Option<Vec<u8>> {
    if !url.starts_with("https://") && !url.starts_with("http://") { return None; }
    let out = std::process::Command::new("curl")
        .args(["-fsSL", "--max-time", "6", "--max-filesize", "4000000", "--max-redirs", "4", "--proto", "=http,https", "--", url])
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .output().ok()?;
    (out.status.success() && !out.stdout.is_empty() && out.stdout.len() <= 4_000_000).then_some(out.stdout)
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    (head.starts_with("<svg") || head.starts_with("<?xml")) && String::from_utf8_lossy(bytes).contains("<svg")
}

/// Every hicolor location an app icon can occupy.
fn web_app_icon_paths(data_home: &std::path::Path, class: &str) -> Vec<PathBuf> {
    let hicolor = data_home.join("icons/hicolor");
    let mut paths: Vec<PathBuf> = web_app::ICON_SIZES.iter()
        .map(|s| hicolor.join(format!("{s}x{s}/apps/{class}.png"))).collect();
    paths.push(hicolor.join(format!("scalable/apps/{class}.svg")));
    paths
}

/// An installed app's scope; records from before scopes were stored use
/// the manifest default (the start URL's folder).
fn app_scope(app: &session::WebApp) -> String {
    if !app.scope.is_empty() { return app.scope.clone(); }
    Url::parse(&app.url).map(|u| web_app::default_scope(&u).to_string()).unwrap_or_default()
}

/// Browser processes of a running web app (subprocesses carry --type=
/// and exit with it). Matches the app id, or the URL for pre-id entries.
fn web_app_pids(slug: &str, url: &str) -> Vec<i32> {
    let id_arg = format!("--browsella-app-id={slug}");
    let url_arg = format!("--browsella-app-url={url}");
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten().filter_map(|entry| entry.file_name().to_string_lossy().parse::<i32>().ok())
        .filter(|pid| *pid as u32 != std::process::id())
        .filter(|pid| {
            let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return false };
            let args: Vec<&[u8]> = cmdline.split(|b| *b == 0).collect();
            let has = |needle: &str| args.iter().any(|a| *a == needle.as_bytes());
            !args.iter().any(|a| a.starts_with(b"--type=")) && (has(&id_arg) || has(&url_arg))
        }).collect()
}

/// Stop this process's Chromium helpers (descendants with `--type=`) before
/// exiting without CEF shutdown: helpers left tearing down after the browser
/// is gone fault (SIGBUS) once an AppImage unmounts its files. Detached
/// spawns (relaunch, xdg-open) carry no `--type=` and are left alone.
fn stop_helpers() {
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
    let signal = |sig: &str, pid: &i32| { let _ = std::process::Command::new("kill").args([sig, &pid.to_string()])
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

fn remove_web_app_files(data_home: &std::path::Path, slug: &str) {
    let class = web_app::class_for(slug);
    let _ = std::fs::remove_file(data_home.join(format!("applications/{class}.desktop")));
    for path in web_app_icon_paths(data_home, &class) { let _ = std::fs::remove_file(path); }
}

fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or("bad path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = path.with_extension("browsella-tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Icon + desktop entry for an installed app (worker thread). The icon is
/// the best candidate that downloads and decodes: SVG goes to scalable/,
/// a raster to the hicolor size it actually has (never a 16 px favicon
/// filed as 512 px). The page favicon is next, a letter tile last.
/// Ok(Some(note)) when the site's own icon could not be used, saying why.
fn write_web_app_files(data_home: &std::path::Path, exe: &std::path::Path, plan: &web_app::Plan, favicon: Option<&str>) -> Result<Option<String>, String> {
    let class = web_app::class_for(&plan.slug);
    for path in web_app_icon_paths(data_home, &class) { let _ = std::fs::remove_file(path); }
    let hicolor = data_home.join("icons/hicolor");
    let mut placed = false;
    let (mut not_downloaded, mut not_converted) = (0, 0);
    for url in plan.icons.iter().take(6) {
        let Some(bytes) = fetch_icon_bytes(url) else { not_downloaded += 1; continue };
        if looks_like_svg(&bytes) {
            write_atomic(&hicolor.join(format!("scalable/apps/{class}.svg")), &bytes)?;
            placed = true;
            break;
        }
        let Some(png) = raster_to_png(&bytes) else { not_converted += 1; continue };
        let Some((w, h)) = web_app::png_size(&png) else { continue };
        let edge = web_app::icon_dir_size(w.min(h));
        write_atomic(&hicolor.join(format!("{edge}x{edge}/apps/{class}.png")), &png)?;
        placed = true;
        break;
    }
    let mut note = None;
    if !placed {
        let favicon_png = favicon.and_then(|d| d.strip_prefix("data:"))
            .and_then(|rest| rest.split_once(','))
            .and_then(|(_, b64)| extensions::base64_decode(b64))
            .and_then(|bytes| raster_to_png(&bytes));
        let fallback = if let Some((png, (w, h))) = favicon_png.and_then(|p| { let size = web_app::png_size(&p)?; Some((p, size)) }) {
            let edge = web_app::icon_dir_size(w.min(h));
            write_atomic(&hicolor.join(format!("{edge}x{edge}/apps/{class}.png")), &png)?;
            "the page's small tab icon"
        } else {
            let tile = web_app::letter_tile_svg(&plan.name, plan.theme_color.as_deref());
            write_atomic(&hicolor.join(format!("scalable/apps/{class}.svg")), tile.as_bytes())?;
            "a letter icon"
        };
        let why = if not_converted > 0 {
            "its icon isn't a PNG or SVG, and converting it needs python3 with Pillow"
        } else if not_downloaded > 0 {
            "its icon couldn't be downloaded"
        } else {
            "the site doesn't list an app icon"
        };
        eprintln!("browsella: web app {}: using {fallback}: {why}", plan.slug);
        note = Some(format!("It uses {fallback} because {why}."));
    }
    let entry = web_app::desktop_entry(&exe.to_string_lossy(), plan);
    write_atomic(&data_home.join(format!("applications/{class}.desktop")), entry.as_bytes())?;
    refresh_desktop_databases(&data_home.to_path_buf());
    Ok(note)
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.len() % 2 != 0 { return None; }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        out.push((val(pair[0])? << 4) | val(pair[1])?);
    }
    Some(out)
}

/// Chromium-family os_crypt key on Linux: PBKDF2-HMAC-SHA1(password,
/// "saltysalt", 1) -> AES-128 key; the password comes from the desktop
/// keyring (libsecret/kwallet) or the "peanuts" fallback.
fn chromium_os_crypt_key(password: &str) -> [u8; 16] {
    use sha1::Digest;
    fn hmac_sha1(key: &[u8], parts: &[&[u8]]) -> [u8; 20] {
        let mut k = [0u8; 64];
        if key.len() > 64 {
            k[..20].copy_from_slice(&sha1::Sha1::digest(key));
        } else {
            k[..key.len()].copy_from_slice(key);
        }
        let mut inner = sha1::Sha1::new();
        inner.update(k.iter().map(|b| b ^ 0x36).collect::<Vec<u8>>());
        for part in parts { inner.update(part); }
        let inner_hash = inner.finalize();
        let mut outer = sha1::Sha1::new();
        outer.update(k.iter().map(|b| b ^ 0x5c).collect::<Vec<u8>>());
        outer.update(inner_hash);
        outer.finalize().into()
    }
    // PBKDF2-HMAC-SHA1, 1 iteration, dklen 16: one block suffices.
    let block = hmac_sha1(password.as_bytes(), &[b"saltysalt", &1u32.to_be_bytes()]);
    let mut key = [0u8; 16];
    key.copy_from_slice(&block[..16]);
    key
}

fn chromium_decrypt_blob(key: &[u8; 16], blob: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    let data = if blob.starts_with(b"v10") || blob.starts_with(b"v11") { &blob[3..] } else { blob };
    if data.is_empty() || data.len() % 16 != 0 { return None; }
    let mut buf = data.to_vec();
    let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), &[b' '; 16].into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf).ok()?;
    Some(plain.to_vec())
}

fn chromium_decrypt_bytes(keys: &[[u8; 16]], hex_blob: &str) -> Option<Vec<u8>> {
    let blob = hex_decode(hex_blob)?;
    if blob.starts_with(b"v10") || blob.starts_with(b"v11") {
        for key in keys {
            if let Some(bytes) = chromium_decrypt_blob(key, &blob) {
                return Some(bytes);
            }
        }
        None
    } else {
        Some(blob)
    }
}

fn chromium_decrypt_to_string(keys: &[[u8; 16]], hex_blob: &str) -> Option<String> {
    let bytes = chromium_decrypt_bytes(keys, hex_blob)?;
    String::from_utf8(bytes).ok().filter(|s| !s.is_empty() && !s.contains('\0'))
}

/// Cookie values carry a SHA256(host_key) integrity prefix before the
/// value (modern Chromium); legacy rows are the raw value.
fn chromium_decrypt_cookie_value(keys: &[[u8; 16]], hex_blob: &str, host: &str) -> Option<String> {
    use sha2::Digest;
    let blob = hex_decode(hex_blob)?;
    let prefixed = blob.starts_with(b"v10") || blob.starts_with(b"v11");
    if !prefixed {
        return String::from_utf8(blob).ok().filter(|s| !s.is_empty() && !s.contains('\0'));
    }
    let expect = sha2::Sha256::digest(host.as_bytes());
    for key in keys {
        if let Some(bytes) = chromium_decrypt_blob(key, &blob) {
            let value_bytes: &[u8] = if bytes.len() > 32 && bytes[..32] == expect[..] {
                &bytes[32..]
            } else {
                &bytes[..]
            };
            if let Ok(s) = String::from_utf8(value_bytes.to_vec()) {
                if !s.contains('\0') { return Some(s); }
            }
        }
    }
    None
}

/// Candidate os_crypt keys: Secret Service (per-browser application names),
/// KWallet Safe Storage folders, then the "peanuts" fallback.
fn chromium_secret_keys() -> Vec<[u8; 16]> {
    let mut passwords: Vec<String> = Vec::new();
    for app in ["chrome", "chromium", "brave", "Brave", "google-chrome"] {
        if let Ok(out) = std::process::Command::new("secret-tool")
            .args(["lookup", "application", app])
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !s.is_empty() && !passwords.contains(&s) { passwords.push(s); }
            }
        }
    }
    // KWallet layout used by Chromium-family builds: folder "<App> Keys",
    // entry "<App> Safe Storage" (kwallet-query may prompt to unlock).
    for app in ["Chrome", "Chromium", "Brave"] {
        let folder = format!("{app} Keys");
        let entry = format!("{app} Safe Storage");
        if let Ok(out) = std::process::Command::new("kwallet-query")
            .args(["-r", &entry, "-f", &folder, "kdewallet"])
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).output()
        {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                let s = raw.trim().strip_prefix("Password:").map(|s| s.trim()).unwrap_or(raw.trim()).to_owned();
                if !s.is_empty() && !passwords.contains(&s) { passwords.push(s); }
            }
        }
    }
    if !passwords.iter().any(|p| p == "peanuts") { passwords.push("peanuts".to_owned()); }
    passwords.iter().map(|p| chromium_os_crypt_key(p)).collect()
}

fn sqlite_json(db: &std::path::Path, sql: &str) -> Vec<serde_json::Value> {
    let Ok(output) = std::process::Command::new("sqlite3").args(["-json", &db.to_string_lossy(), sql]).output() else { return Vec::new() };
    serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout).unwrap_or_default()
}

/// Copy a (possibly WAL-mode) sqlite db + sidecars into tmpdir as `to`.
fn copy_sqlite(src_file: &std::path::Path, tmpdir: &std::path::Path, to: &str) -> Option<PathBuf> {
    if !src_file.is_file() { return None; }
    let _ = std::fs::copy(src_file, tmpdir.join(to)).ok()?;
    if let Some(name) = src_file.file_name().and_then(|n| n.to_str()) {
        for suffix in ["-wal", "-shm"] {
            let side = src_file.with_file_name(format!("{name}{suffix}"));
            if side.is_file() { let _ = std::fs::copy(&side, tmpdir.join(format!("{to}{suffix}"))); }
        }
    }
    Some(tmpdir.join(to))
}

fn normalize_origin(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok().or_else(|| Url::parse(&format!("https://{raw}")).ok())?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() { return None; }
    Some(url.origin().ascii_serialization())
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
fn tab_menu_anchor(kind: &str) -> Option<(i32, i32)> {
    let mut parts = kind.strip_prefix("tabmenu:")?.split(':');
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
                        tab_freezer::consider(&browser, notifies || shell.pinned.contains(&browser.identifier()));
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
                    shell.save_session(true);
                }
            });
        }
    }
}

fn popup_width(preferred: i32, window: i32) -> i32 {
    preferred.clamp(25, 800).min((window - 16).max(1))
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
            let restored = self.restored_session.as_ref();
            if let Some(appearance) = restored.and_then(|session| session.start_appearance.clone()) {
                START_BG.store(appearance_bg_color(&appearance), Ordering::Relaxed);
                if let Ok(mut slot) = START_APPEARANCE.lock() { *slot = Some(appearance); }
            }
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
                .filter(|path| path.is_absolute() && std::fs::create_dir_all(path).is_ok());
            content_requests::set_default_dir(downloads_dir.clone());
            let passwords_path = if self.private { None } else { self.session_path.as_ref().map(|p| p.with_file_name("passwords.json")) };
            let passwords = passwords_path.as_deref().map(session::load_passwords).unwrap_or_default();
            let mut shell = Shell { window: window.clone(), chrome, chrome_overlay: None,
                popover: None, popover_overlay: None, popover_kind: None, popover_size: (350, 320), popover_activatable: true,
                popover_rect: std::cell::Cell::new(-1), popover_gen: std::cell::Cell::new(0),
                popover_sample_pending: std::cell::Cell::new(false), popover_shown: std::cell::Cell::new(false), popover_ghost: RefCell::new(None), popover_up: std::cell::Cell::new(false), popover_ready: std::cell::Cell::new(false),
                tab_menu_open: std::cell::Cell::new(false), appearance_vars: std::collections::BTreeMap::new(),
                popover_x: None, popover_w: None, popover_y: None, omni_query: String::new(), omni_open: false, omni_index: -1,
                ext_popup: None, ext_popup_overlay: None, ext_popup_dir: None, ext_unfocused: None, ext_popup_x: 0, ext_popup_y: None, ext_photo: std::cell::Cell::new(None), ext_bounds_key: std::cell::Cell::new(-1),
                ext_anchor_right: std::cell::Cell::new(None), ext_opened_at: std::cell::Cell::new(None), popover_shown_at: std::cell::Cell::new(None), popover_quiet: std::cell::Cell::new(false), ext_had_focus: std::cell::Cell::new(false), ext_shown: std::cell::Cell::new(false), ext_gen: std::cell::Cell::new(0), ext_popup_height: EXT_POPUP_HEIGHT, ext_popup_width: EXT_POPUP_WIDTH,
                retired_ext_popups: Vec::new(),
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
                passwords, passwords_path,
                zoom_by_origin: restored.map_or_else(std::collections::BTreeMap::new, |session| session.zoom_by_origin.clone()),
                site_permissions: restored.map_or_else(std::collections::BTreeMap::new, |session| session.site_permissions.clone()),
                restore_tabs: restored.is_some_and(|session| session.restore_tabs),
                auto_update: restored.is_some_and(|session| session.auto_update),
                tabs_dirty: std::cell::Cell::new(false),
                chrome_focus: false, presented: std::cell::Cell::new(false), closing_tabs: Vec::new(), page_fullscreen: std::cell::Cell::new(None), startup_link: None,
                downloads_dir,
                pinned: std::collections::BTreeSet::new(), mru: Vec::new(), closed_tabs: Vec::new(), openers: BTreeMap::new(),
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
                ext_meta_cache: Vec::new(),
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
                layout_sidebar: std::cell::Cell::new(0), shape_key: std::cell::Cell::new(-1) };
            refresh_top_sites(&shell.history);
            // Chrome-style first tab must precede any overlay view; every
            // later tab must follow the chrome overlay (see ensure_chrome_overlay).
            if shell.style == RuntimeStyle::ALLOY { shell.ensure_chrome_overlay(); }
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
                    shell.add_tab(url, style, toolbar);
                }
            }
            for &i in restored_pins {
                if let Some(browser) = shell.tabs.get(i).and_then(|t| t.browser()) { shell.pinned.insert(browser.identifier()); }
            }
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
                    let last = shell.tabs.len().saturating_sub(1);
                    let index = if command == 48 { last } else { (command - 40) as usize };
                    let Some(id) = shell.tabs.get(index).and_then(|t| t.browser()).map(|b| b.identifier()) else { return };
                    let _ = shell.dispatch(Command::Activate { id });
                });
                drain_pending();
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
                        12 => match shell.tabs.get(shell.active).and_then(|t| t.browser()).map(|b| b.identifier()) {
                            Some(id) => shell.dispatch(Command::Close { id }).is_some(),
                            None => false,
                        },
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
            let url = CefString::from(&request.url()).to_string();
            // DevTools and view-source windows also get this client: leave them.
            if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("chrome-extension://")) { return 0; }
            defer(Pending::OpenPopupTab { url, foreground: true, current: false, opener: -1 });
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
                    // Windowed CEF Views need X11 here: on a Wayland session
                    // CEF defaults to native Wayland, where the window never
                    // appears (and X11 handles are meaningless). XWayland
                    // works on every desktop session, so default to it unless
                    // the launcher already chose a platform.
                    if command.has_switch(Some(&"ozone-platform".into())) == 0
                        && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
                        command.append_switch_with_value(Some(&"ozone-platform".into()), Some(&"x11".into()));
                    }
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
    let profile = if subprocess { None } else {
        let config_root = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        let profile = arguments.iter().find_map(|a| a.strip_prefix("--user-data-dir=")).map(PathBuf::from)
            .or_else(|| config_root.as_ref().map(|root| match &app_slug {
                Some(slug) => root.join("browsella-apps").join(slug),
                None => root.join("browsella"),
            }))
            .ok_or("Missing profile directory")?;
        sweep_private_profiles(&profile, |pid| std::path::Path::new(&format!("/proc/{pid}")).exists());
        let profile = if private { profile.join(format!("private-{}", std::process::id())) } else { profile };
        std::fs::create_dir_all(&profile)?;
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
    let mut app = AppShell::new(Startup::new(root, style, frameless, toolbar, urls, session_path, private, loaded_extensions, app_name.clone(), loaded_session),
        Renderer::new(RendererSideRouter::new(MessageRouterConfig::default())), active_extensions);
    let exit = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if exit >= 0 { std::process::exit(exit); }
    let profile = profile.ok_or("Missing browser profile")?;
    if !private { network_blocker::configure(profile.clone()); tab_freezer::configure(profile.clone()); }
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
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) == 0 {
        std::process::exit(get_exit_code());
    }
    if private && profile.file_name().is_some_and(|n| n.to_string_lossy().starts_with("private-")) {
        let _ = PRIVATE_PROFILE.set(profile.clone());
    }
    run_message_loop();
    shutdown();
    stop_helpers();
    if private && profile.file_name().is_some_and(|n| n.to_string_lossy().starts_with("private-")) {
        let _ = std::fs::remove_dir_all(&profile);
    }
    Ok(())
}

/// Delete private-window profiles (`private-<pid>`) left by processes that
/// are gone: a private window's cookies and cache must not outlive it, and
/// shutdown can be cut short by the exit watchdog. `alive` checks a pid.
fn sweep_private_profiles(root: &std::path::Path, alive: impl Fn(u32) -> bool) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix("private-").and_then(|p| p.parse::<u32>().ok()) else { continue };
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
        assert_eq!(sweep_private_profiles(&root, |pid| pid == 22), 1);
        assert!(!root.join("private-11").exists() && root.join("private-22").exists());
        assert!(root.join("privately").exists() && root.join("Default").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn optional_command_fields_may_be_omitted_or_null() {
        let accept = |v: serde_json::Value| serde_json::from_value::<Command>(v.clone()).ok().is_some_and(|c| command_round_trips(&c, v));
        assert!(accept(json!({"type": "splitView"})));
        assert!(accept(json!({"type": "splitView", "id": 3})));
        assert!(accept(json!({"type": "toggleBookmark", "url": "https://a.example/"})));
        assert!(accept(json!({"type": "toggleBookmark", "url": "https://a.example/", "title": null})));
        assert!(accept(json!({"type": "toggleBookmark", "url": "https://a.example/", "title": "A"})));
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
        assert!(simple.contains("Exec=/opt/Browsella-0.1.AppImage --ozone-platform=x11 %U"));
        assert!(simple.contains("\nStartupWMClass=browsella\n") && simple.contains("\nIcon=browsella\n"));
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
        assert!(entry.contains("Exec=\"/opt/My Browser/App%%1\" --ozone-platform=x11 %U\n"));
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
