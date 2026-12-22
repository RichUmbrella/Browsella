// SPDX-License-Identifier: GPL-3.0-or-later
//! The start page: what it shows and how it is drawn.
use super::*;

/// Most-visited hosts, published for the scheme handler (which runs off the
/// UI thread and cannot borrow `SHELL`).
#[derive(Clone)]
#[derive(Serialize)]
pub(super) struct TopSite { pub(super) url: String, pub(super) title: String, pub(super) host: String, pub(super) count: u32 }

pub(super) static TOP_SITES: Mutex<Vec<TopSite>> = Mutex::new(Vec::new());

// Match the chrome renderer's default before it can read local storage.
pub(super) static START_THEME: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(4);

/// The start page's background and search form, published by the chrome view
/// and injected into start.html (which runs no script of its own).
pub(super) static START_APPEARANCE: Mutex<Option<StartAppearance>> = Mutex::new(None);

/// Opaque cleared-surface colour for start views (per-wallpaper average;
/// see appearance_bg_color), kept in step with appearance/theme changes.
pub(super) static START_BG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xff444d59);

/// Explicit settled start-photo geometry (background-size/position px)
/// published by the chrome view; applied live to start tabs and injected
/// on load, so the photo layer does not re-raster on sidebar toggles.
pub(super) static START_GEOMETRY: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Device scale (x1000) of the window, for the start page's zoom rules.
pub(super) static START_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(super) static START_SHORTCUTS: Mutex<Vec<session::Bookmark>> = Mutex::new(Vec::new());

/// Last rendered start page (key -> bytes): re-rendering re-read template +
/// rebuilt markup + wrote a temp file on every start load/reload sweep.
pub(super) static START_CACHE: Mutex<Option<(String, Vec<u8>)>> = Mutex::new(None);

pub(super) fn start_theme_name() -> &'static str {
    match START_THEME.load(Ordering::Relaxed) {
        1 => "sepia",
        2 => "gray",
        3 => "night",
        4 => "midnight",
        _ => "light",
    }
}

pub(super) fn apply_start_theme(frame: &Frame) {
    let script = format!("if (location.hostname === 'start' && location.protocol === 'browsella:') document.documentElement.dataset.theme = '{}';", start_theme_name());
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
}

/// CSS that sets the start background's counter-zoom from the page's
/// resolution (device scale x page zoom) in the same frame as the zoom;
/// a shell-side --page-zoom update lands a few frames later (the jump).
pub(super) fn start_zoom_rules(scale: f64) -> String {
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

pub(super) fn publish_start_shortcuts(items: &[session::Bookmark]) {
    if let Ok(mut slot) = START_SHORTCUTS.lock() { *slot = items.to_vec(); }
}

pub(super) fn refresh_top_sites(history: &[Visit]) {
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
pub(super) fn start_stream(root: &std::path::Path) -> Option<StreamReader> {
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
            "{rules}<style>html,::-webkit-scrollbar-track{{background:#{track:06x}}}</style><div class=\"start-bg{art}\" aria-hidden=\"true\"><div class=\"start-bg-image\" style=\"background-color:{colour};background-image:{image};background-size:{size};background-position:{position};filter:{filter}\"></div><div class=\"start-bg-dim\" style=\"opacity:{dim}\"></div></div>",
            rules = start_zoom_rules(f64::from(scale_milli) / 1000.0),
            track = START_BG.load(Ordering::Relaxed) & 0xff_ffff, // white showed beside the photo at the scrollbar, and in its place until it was drawn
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
             <input type=\"search\" name=\"{param}\" placeholder=\"Search the web\" aria-label=\"Search the web\" autocomplete=\"off\" spellcheck=\"false\" title=\"\" required />\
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

/// Cleared-surface colour matched to the start page's current background:
/// the dimmed average of the chosen artwork (builtin averages measured
/// from the shipped files), the solid colour in solid mode, else the
/// theme fallback. A cleared frame during a resize then blends with the
/// dimmed photo instead of flashing white/black.
pub(super) fn appearance_bg_color(appearance: &StartAppearance) -> u32 {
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
pub(super) fn current_start_bg() -> u32 {
    START_APPEARANCE.lock().ok().and_then(|value| value.clone())
        .map(|appearance| appearance_bg_color(&appearance))
        .unwrap_or_else(window_bg_color)
}

// Plasma's Default Applications panel uses KApplicationTrader for these
// schemes. Ask it directly, since generic XDG utilities can disagree with
// the service cache used by the launcher.
/// Browsers store host-only cookies without a leading dot. Giving those a Domain
/// attribute turned them into domain cookies, and `__Host-` cookies (which must
/// have no Domain) were rejected: GitHub then refused every form post.
/// The start background is laid out in px to line up with the chrome's copy of
/// the photo; it counter-zooms by the page zoom so it still fills the page.
pub(super) fn apply_start_zoom(frame: &Frame, level: f64) {
    let factor = 1.2f64.powf(level);
    if !factor.is_finite() || factor <= 0.0 { return; }
    let script = format!("document.documentElement.style.setProperty('--page-zoom','{factor:.4}')");
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
}

/// What the start page says on its console once it is on screen as it should be, photo included.
pub(super) const DRAWN: &str = "browsella-start-drawn";
thread_local! { static DRAWN_TABS: std::cell::RefCell<std::collections::BTreeSet<i32>> = const { std::cell::RefCell::new(std::collections::BTreeSet::new()) }; }

/// Asks a loaded start page to say when it has drawn: Chromium shows a page before its photo is decoded.
pub(super) fn report_drawn(frame: &Frame) {
    let script = format!("(async()=>{{const url=/url\\(\"(.+)\"\\)/.exec(getComputedStyle(document.querySelector('.start-bg-image')??document.body).backgroundImage)?.[1];\
        if(url){{const photo=new Image();photo.src=url;await photo.decode().catch(()=>{{}})}}\
        requestAnimationFrame(()=>requestAnimationFrame(()=>console.debug('{DRAWN}')))}})()");
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
}

pub(super) fn tab_drawn(id: i32) { DRAWN_TABS.with_borrow_mut(|tabs| { tabs.insert(id); }); }

/// Whether tab `id` has said so; asked again, no longer.
pub(super) fn take_drawn(id: i32) -> bool { DRAWN_TABS.with_borrow_mut(|tabs| tabs.remove(&id)) }

impl Shell {
    /// Apply a new start cleared colour to every tab currently showing the
    /// start page (and its tracked colour cell), so a later layout sync
    /// does not need to re-apply it.
    pub(super) fn apply_start_bg(&self, bg: u32) {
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

    /// Repaint start pages in place after a theme or appearance change.
    pub(super) fn reload_start_tabs(&self) {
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
}
