// SPDX-License-Identifier: GPL-3.0-or-later
//! Installed web apps: manifest parsing (W3C Web App Manifest processing
//! rules for start_url, scope and id), page-metadata fallback, the app's
//! desktop identity (one string for the desktop file name, Icon,
//! StartupWMClass, X11 WM_CLASS and Wayland app-id), scope checks and
//! icon ranking. Everything here is pure so it can be unit-tested without
//! CEF; the shell does the fetching and file writing.

use serde::Deserialize;
use url::Url;

/// Prefix shared by every installed app's desktop id and window class.
pub const CLASS_PREFIX: &str = "browsella-app-";

#[derive(Clone, Debug, PartialEq)]
pub struct Icon {
    pub src: String,
    /// Largest square edge from `sizes`; `None` for "any" or missing.
    pub size: Option<u32>,
    pub any_size: bool,
    pub maskable: bool,
    pub purpose_any: bool,
    pub mime: String,
}

impl Icon {
    pub fn is_svg(&self) -> bool {
        self.mime == "image/svg+xml" || self.src.split(['?', '#']).next().is_some_and(|p| p.to_ascii_lowercase().ends_with(".svg"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub start_url: String,
    pub scope: String,
    pub id: String,
    pub display: String,
    pub theme_color: Option<String>,
    pub background_color: Option<String>,
    pub icons: Vec<Icon>,
    pub shortcuts: Vec<(String, String)>,
}

/// Metadata read from the live page when there is no usable manifest.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PageMeta {
    pub title: String,
    #[serde(rename = "appName")]
    pub app_name: String,
    #[serde(rename = "themeColor")]
    pub theme_color: String,
    /// `[href (absolute), rel, sizes, type]` for each icon link.
    pub icons: Vec<[String; 4]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source { Manifest, PageMetadata }

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub slug: String,
    pub name: String,
    pub start_url: String,
    pub scope: String,
    pub display: String,
    pub theme_color: Option<String>,
    /// Icon URLs, best first.
    pub icons: Vec<String>,
    pub shortcuts: Vec<(String, String)>,
    pub source: Source,
}

fn clean_text(s: &str, max: usize) -> Option<String> {
    let s: String = s.chars().filter(|c| !c.is_control()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let s: String = s.chars().take(max).collect();
    (!s.is_empty()).then_some(s)
}

fn http_url(u: &Url) -> bool { matches!(u.scheme(), "http" | "https") && u.host_str().is_some() }

fn same_origin(a: &Url, b: &Url) -> bool { a.origin() == b.origin() }

fn without_fragment(mut u: Url) -> Url { u.set_fragment(None); u }

/// The default scope: start URL with its query and last path segment
/// stripped (the manifest spec's "directory" of the start URL).
pub fn default_scope(start: &Url) -> Url {
    let mut scope = start.clone();
    scope.set_query(None);
    scope.set_fragment(None);
    let path = scope.path().to_owned();
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    scope.set_path(if dir.is_empty() { "/" } else { dir });
    scope
}

/// Whether `to` signs in for the app at `scope`: OAuth or SAML, or an address that names the app as where to return.
pub fn signs_in(scope: &str, to: &str) -> bool {
    let (Ok(scope), Ok(to)) = (Url::parse(scope), Url::parse(to)) else { return false };
    let query: Vec<_> = to.query_pairs().map(|(name, value)| (name.to_ascii_lowercase(), value)).collect();
    let has = |wanted: &str| query.iter().any(|(name, _)| name == wanted);
    has("samlrequest") || (has("client_id") && (has("redirect_uri") || has("response_type")))
        || query.iter().any(|(name, value)| ["redirect", "return", "continue", "next", "callback", "wreply"].iter().any(|start| name.starts_with(start))
            && Url::parse(value).is_ok_and(|back| http_url(&back) && back.host_str() == scope.host_str()))
}

/// Is `url` inside `scope`? Same origin and the path starts with the
/// scope's path (manifest spec "within scope").
pub fn in_scope(scope: &str, url: &str) -> bool {
    let (Ok(scope), Ok(url)) = (Url::parse(scope), Url::parse(url)) else { return false };
    same_origin(&scope, &url) && url.path().starts_with(scope.path())
}

/// Process a manifest. `manifest_url` is where it was fetched from (the
/// base for relative URLs) and `document_url` the page that linked it.
/// Returns None for unparseable JSON or a manifest that is not an object.
pub fn parse_manifest(manifest_url: &str, document_url: &str, json: &str) -> Option<Manifest> {
    let base = Url::parse(manifest_url).ok()?;
    let document = without_fragment(Url::parse(document_url).ok()?);
    let value: serde_json::Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let obj = value.as_object()?;
    let text = |key: &str, max: usize| obj.get(key).and_then(|v| v.as_str()).and_then(|s| clean_text(s, max));
    // start_url: must resolve to the document's origin, else the document.
    let start = obj.get("start_url").and_then(|v| v.as_str())
        .and_then(|s| base.join(s).ok())
        .filter(|u| http_url(u) && same_origin(u, &document))
        .map(without_fragment)
        .unwrap_or_else(|| document.clone());
    // scope: same origin and must contain start_url, else the default.
    let scope = obj.get("scope").and_then(|v| v.as_str())
        .and_then(|s| base.join(s).ok())
        .map(|mut u| { u.set_query(None); u.set_fragment(None); u })
        .filter(|u| same_origin(u, &start) && start.path().starts_with(u.path()))
        .unwrap_or_else(|| default_scope(&start));
    // id: resolved against start_url's origin; same origin, else start_url.
    let id = obj.get("id").and_then(|v| v.as_str())
        .and_then(|s| Url::parse(&start.origin().ascii_serialization()).ok()?.join(s).ok())
        .filter(|u| same_origin(u, &start))
        .map(without_fragment)
        .unwrap_or_else(|| start.clone());
    let display = obj.get("display").and_then(|v| v.as_str())
        .filter(|d| matches!(*d, "fullscreen" | "standalone" | "minimal-ui" | "browser"))
        .unwrap_or("browser").to_owned();
    let mut icons = Vec::new();
    for icon in obj.get("icons").and_then(|v| v.as_array()).into_iter().flatten().take(64) {
        let Some(src) = icon.get("src").and_then(|v| v.as_str()).and_then(|s| base.join(s).ok()) else { continue };
        if !http_url(&src) { continue; }
        let purposes: Vec<String> = icon.get("purpose").and_then(|v| v.as_str()).unwrap_or("any")
            .split_ascii_whitespace().map(|p| p.to_ascii_lowercase()).collect();
        let purpose_any = purposes.is_empty() || purposes.iter().any(|p| p == "any");
        let maskable = purposes.iter().any(|p| p == "maskable");
        // Unknown purposes only (e.g. "monochrome"): not a full-colour icon.
        if !purpose_any && !maskable { continue; }
        let sizes = icon.get("sizes").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
        let any_size = sizes.split_ascii_whitespace().any(|s| s == "any");
        let size = sizes.split_ascii_whitespace()
            .filter_map(|s| s.split_once('x'))
            .filter_map(|(w, h)| Some(w.parse::<u32>().ok()?.min(h.parse::<u32>().ok()?)))
            .max();
        let mime = icon.get("type").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
        icons.push(Icon { src: src.to_string(), size, any_size, maskable, purpose_any, mime });
    }
    let mut shortcuts = Vec::new();
    for shortcut in obj.get("shortcuts").and_then(|v| v.as_array()).into_iter().flatten() {
        if shortcuts.len() >= 4 { break; }
        let Some(url) = shortcut.get("url").and_then(|v| v.as_str()).and_then(|s| base.join(s).ok()) else { continue };
        // Shortcuts must stay inside the app (spec: within scope).
        if !in_scope(scope.as_str(), url.as_str()) { continue; }
        let name = shortcut.get("name").and_then(|v| v.as_str()).and_then(|s| clean_text(s, 60))
            .or_else(|| shortcut.get("short_name").and_then(|v| v.as_str()).and_then(|s| clean_text(s, 60)));
        let Some(name) = name else { continue };
        shortcuts.push((name, url.to_string()));
    }
    Some(Manifest {
        name: text("name", 80),
        short_name: text("short_name", 60),
        start_url: start.to_string(),
        scope: scope.to_string(),
        id: id.to_string(),
        display,
        theme_color: text("theme_color", 32),
        background_color: text("background_color", 32),
        icons,
        shortcuts,
    })
}

/// Rank manifest icons for a desktop launcher, best first. Full-colour
/// "any" icons beat maskable ones (a maskable icon carries safe-zone
/// padding meant to be cropped by the platform). Within a purpose, the
/// larger icon wins; an SVG counts as 512 so a large raster can still win.
fn rank_manifest_icons(icons: &[Icon]) -> Vec<String> {
    let mut ranked: Vec<&Icon> = icons.iter().collect();
    let edge = |i: &Icon| if i.is_svg() && (i.any_size || i.size.is_none()) { 512 } else { i.size.unwrap_or(if i.any_size { 512 } else { 0 }) };
    ranked.sort_by_key(|i| (std::cmp::Reverse(i.purpose_any), std::cmp::Reverse(edge(i).min(1024)), i.is_svg()));
    let mut out: Vec<String> = Vec::new();
    for icon in ranked { if !out.contains(&icon.src) { out.push(icon.src.clone()); } }
    out
}

/// Rank page `<link>` icons: apple-touch-icon (usually 180 px) and sized
/// icons first, the plain favicon last.
fn rank_link_icons(links: &[[String; 4]]) -> Vec<String> {
    let mut scored: Vec<(u32, String)> = Vec::new();
    for [href, rel, sizes, mime] in links.iter().take(32) {
        let Ok(url) = Url::parse(href) else { continue };
        if !http_url(&url) { continue; }
        let rel = rel.to_ascii_lowercase();
        let size = sizes.to_ascii_lowercase().split_ascii_whitespace()
            .filter_map(|s| s.split_once('x')).filter_map(|(w, _)| w.parse::<u32>().ok()).max();
        let svg = mime.eq_ignore_ascii_case("image/svg+xml") || url.path().to_ascii_lowercase().ends_with(".svg");
        let score = match (size, svg) {
            (Some(n), _) => n,
            (None, true) => 400,
            (None, false) if rel.contains("apple-touch-icon") => 180,
            (None, false) => 16,
        };
        scored.push((score, url.to_string()));
    }
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let mut out: Vec<String> = Vec::new();
    for (_, u) in scored { if !out.contains(&u) { out.push(u); } }
    out
}

/// Build the install plan from the page URL plus whatever was found: a
/// processed manifest (preferred) and page metadata (fallback and extra
/// icon candidates). Returns None for non-web pages.
pub fn plan(document_url: &str, manifest: Option<&Manifest>, meta: &PageMeta) -> Option<Plan> {
    let document = without_fragment(Url::parse(document_url).ok()?);
    if !http_url(&document) { return None; }
    let host = document.host_str().unwrap_or("app").to_owned();
    let meta_name = clean_text(&meta.app_name, 80).or_else(|| clean_text(&meta.title, 80));
    let mut icons = Vec::new();
    let (name, start_url, scope, id, display, theme, shortcuts, source) = match manifest {
        Some(m) => {
            icons.extend(rank_manifest_icons(&m.icons));
            (m.name.clone().or_else(|| m.short_name.clone()).or(meta_name).unwrap_or(host),
             m.start_url.clone(), m.scope.clone(), m.id.clone(), m.display.clone(),
             m.theme_color.clone().or_else(|| clean_text(&meta.theme_color, 32)), m.shortcuts.clone(), Source::Manifest)
        }
        None => {
            // No manifest: the current page is the start URL and the whole
            // origin is in scope (what "create shortcut" offers elsewhere).
            let mut root = document.clone();
            root.set_path("/"); root.set_query(None);
            (meta_name.unwrap_or(host), document.to_string(), root.to_string(), document.to_string(),
             "standalone".to_owned(), clean_text(&meta.theme_color, 32), Vec::new(), Source::PageMetadata)
        }
    };
    for icon in rank_link_icons(&meta.icons) { if !icons.contains(&icon) { icons.push(icon); } }
    Some(Plan { slug: slug(&id), name, start_url, scope, display, theme_color: theme, icons, shortcuts, source })
}

/// Stable desktop-safe slug for an app id URL: host plus path, lowercase
/// alphanumerics and dashes. Long ids are cut and suffixed with a hash so
/// two different ids never share a slug, profile or window class.
pub fn slug(id: &str) -> String {
    use sha2::Digest;
    let Ok(u) = Url::parse(id) else { return "app".into() };
    let mut raw = u.host_str().unwrap_or("app").to_owned();
    if let Some(port) = u.port() { raw.push_str(&format!("-{port}")); }
    raw.push_str(u.path());
    // Tracking parameters (Spotify's ?utm_source=pwa_install) are not identity.
    let q: Vec<&str> = u.query().unwrap_or("").split('&').filter(|kv| !kv.is_empty() && !kv.starts_with("utm_")).collect();
    if !q.is_empty() { raw.push('-'); raw.push_str(&q.join("&")); }
    let mut s = String::new();
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() { s.push(c.to_ascii_lowercase()); }
        else if !s.is_empty() && !s.ends_with('-') { s.push('-'); }
    }
    let s = s.trim_matches('-').to_owned();
    if s.len() <= 48 { return if s.is_empty() { "app".into() } else { s }; }
    let digest = sha2::Sha256::digest(id.as_bytes());
    let hash: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{}-{hash}", s[..39].trim_end_matches('-'))
}

/// Slug for an app whose plain slug is already taken by a different app
/// (`/app/mail` and `/app-mail` both slug to `...-app-mail`): the same
/// slug plus a hash of the start URL, so neither app overwrites the other.
pub fn distinct_slug(base: &str, start_url: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(start_url.as_bytes());
    let hash: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{}-{hash}", &base[..base.len().min(39)].trim_end_matches('-'))
}

pub fn valid_slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The one identity string: desktop file stem, Icon name, StartupWMClass,
/// WM_CLASS (name and class) and Wayland app-id all use it.
pub fn class_for(slug: &str) -> String { format!("{CLASS_PREFIX}{slug}") }

/// Quote one Exec argument per the Desktop Entry spec: double quotes with
/// `"` `` ` `` `$` `\` backslash-escaped, then the string-level escape that
/// doubles every backslash, and `%` doubled so it is not a field code.
pub fn exec_arg(arg: &str) -> String {
    let mut quoted = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' => { quoted.push_str("\\\\"); quoted.push(c); }
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            c if c.is_control() => {}
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

pub struct Launch<'a> { pub exe: &'a str, pub slug: &'a str, pub url: &'a str, pub scope: &'a str, pub name: &'a str }

pub fn exec_line(l: &Launch) -> String {
    // No platform flag: the app follows Settings → Use native Wayland, as Browsella's own entry does.
    format!("{} --browsella-app-id={} --browsella-app-url={} --browsella-app-scope={} --browsella-app-name={}",
        exec_arg(l.exe), l.slug, exec_arg(l.url), exec_arg(l.scope), exec_arg(l.name))
}

fn entry_text(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().replace('\\', "\\\\")
}

/// The app's desktop entry. Shortcut actions launch the same app id (same
/// profile, same window class) at the shortcut URL.
pub fn desktop_entry(exe: &str, plan: &Plan) -> String {
    let class = class_for(&plan.slug);
    let launch = Launch { exe, slug: &plan.slug, url: &plan.start_url, scope: &plan.scope, name: &plan.name };
    let mut out = format!(
        "[Desktop Entry]\nType=Application\nVersion=1.5\nName={name}\nComment=Web app for {host}\nExec={exec}\nIcon={class}\nTerminal=false\nCategories=Network;\nStartupNotify=true\nStartupWMClass={class}\nX-Browsella-App-Id={slug}\nX-Browsella-Start-URL={start}\n",
        name = entry_text(&plan.name),
        host = Url::parse(&plan.start_url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default(),
        exec = exec_line(&launch), slug = plan.slug, start = entry_text(&plan.start_url));
    if !plan.shortcuts.is_empty() {
        out.push_str(&format!("Actions={};\n", (0..plan.shortcuts.len()).map(|i| format!("shortcut-{i}")).collect::<Vec<_>>().join(";")));
        for (i, (name, url)) in plan.shortcuts.iter().enumerate() {
            let exec = exec_line(&Launch { exe, slug: &plan.slug, url, scope: &plan.scope, name: &plan.name });
            out.push_str(&format!("\n[Desktop Action shortcut-{i}]\nName={}\nExec={exec}\n", entry_text(name)));
        }
    }
    out
}

/// Width and height of a PNG from its IHDR chunk.
pub fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || &bytes[12..16] != b"IHDR" { return None; }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// hicolor sizes every desktop's base theme declares.
pub const ICON_SIZES: [u32; 9] = [16, 24, 32, 48, 64, 128, 256, 512, 1024];

/// The hicolor directory for a raster icon: the largest declared size not
/// above the image, so a small favicon is never filed as a 512 px icon.
pub fn icon_dir_size(edge: u32) -> u32 {
    ICON_SIZES.iter().copied().filter(|s| *s <= edge).max().unwrap_or(16)
}

/// A plain letter tile, used only when the site offers no icon at all.
pub fn letter_tile_svg(name: &str, theme: Option<&str>) -> String {
    let letter = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect::<String>()).unwrap_or_else(|| "?".into());
    let letter = letter.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let colour = theme.filter(|t| {
        let t = t.trim_start_matches('#');
        t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit()) && t.len() + 1 == theme.unwrap().len()
    }).unwrap_or("#4f6bed");
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 128 128\"><rect x=\"8\" y=\"8\" width=\"112\" height=\"112\" rx=\"26\" fill=\"{colour}\"/><text x=\"64\" y=\"84\" font-family=\"sans-serif\" font-size=\"60\" font-weight=\"600\" text-anchor=\"middle\" fill=\"#fff\">{letter}</text></svg>")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GITHUB: &str = r##"{"name":"GitHub","short_name":"GitHub","icons":[{"sizes":"114x114","src":"https://github.githubassets.com/apple-touch-icon-114x114.png"},{"sizes":"192x192","src":"https://github.githubassets.com/app-icon-192.png"},{"sizes":"512x512","src":"https://github.githubassets.com/app-icon-512.png"}],"start_url":"/","display":"standalone","theme_color":"#1e2327","background_color":"#ffffff","scope":"/"}"##;

    #[test]
    fn github_manifest_from_a_deep_page() {
        let m = parse_manifest("https://github.com/manifest.json", "https://github.com/RichUmbrella/Browsella/issues", GITHUB).unwrap();
        assert_eq!(m.start_url, "https://github.com/");
        assert_eq!(m.scope, "https://github.com/");
        assert_eq!(m.id, "https://github.com/");
        assert_eq!(m.display, "standalone");
        let p = plan("https://github.com/RichUmbrella/Browsella/issues", Some(&m), &PageMeta::default()).unwrap();
        assert_eq!(p.name, "GitHub");
        assert_eq!(p.slug, "github-com");
        assert_eq!(p.icons[0], "https://github.githubassets.com/app-icon-512.png");
        assert!(in_scope(&p.scope, "https://github.com/notifications"));
        assert!(!in_scope(&p.scope, "https://docs.github.com/en"));
        assert_eq!(p.source, Source::Manifest);
    }

    #[test]
    fn spec_rules_for_start_url_scope_and_id() {
        // Cross-origin start_url is ignored -> document URL.
        let m = parse_manifest("https://a.example/m.json", "https://a.example/app/page#x", r#"{"start_url":"https://evil.example/"}"#).unwrap();
        assert_eq!(m.start_url, "https://a.example/app/page");
        assert_eq!(m.scope, "https://a.example/app/");
        // Relative start_url resolves against the manifest URL, not the page.
        let m = parse_manifest("https://a.example/static/m.json", "https://a.example/x", r#"{"start_url":"../app/?src=pwa"}"#).unwrap();
        assert_eq!(m.start_url, "https://a.example/app/?src=pwa");
        assert_eq!(m.scope, "https://a.example/app/");
        // A scope that does not contain start_url falls back to the default.
        let m = parse_manifest("https://a.example/m.json", "https://a.example/", r#"{"start_url":"/mail/","scope":"/calendar/"}"#).unwrap();
        assert_eq!(m.scope, "https://a.example/mail/");
        // id resolves against the start_url origin; cross-origin ids fall back.
        let m = parse_manifest("https://a.example/m.json", "https://a.example/", r#"{"start_url":"/s/?utm=1","id":"/?app=mail"}"#).unwrap();
        assert_eq!(m.id, "https://a.example/?app=mail");
        let m = parse_manifest("https://a.example/m.json", "https://a.example/", r#"{"start_url":"/s/","id":"https://b.example/"}"#).unwrap();
        assert_eq!(m.id, "https://a.example/s/");
        // Unknown display -> browser; invalid JSON / non-object -> None.
        assert_eq!(parse_manifest("https://a.example/m.json", "https://a.example/", r#"{"display":"window"}"#).unwrap().display, "browser");
        assert!(parse_manifest("https://a.example/m.json", "https://a.example/", "{oops").is_none());
        assert!(parse_manifest("https://a.example/m.json", "https://a.example/", "[1]").is_none());
        // Cross-origin manifest (CDN): relative URLs resolve against it but
        // start_url must still be the document's origin.
        let m = parse_manifest("https://cdn.example/m.json", "https://a.example/", r#"{"start_url":"/home","icons":[{"src":"i.png","sizes":"192x192"}]}"#).unwrap();
        assert_eq!(m.start_url, "https://a.example/");
        assert_eq!(m.icons[0].src, "https://cdn.example/i.png");
    }

    #[test]
    fn icons_prefer_large_any_over_maskable_and_skip_monochrome() {
        let json = r#"{"name":"X","icons":[
            {"src":"/m512.png","sizes":"512x512","purpose":"maskable"},
            {"src":"/a192.png","sizes":"192x192"},
            {"src":"/mono.png","sizes":"1024x1024","purpose":"monochrome"},
            {"src":"/multi.png","sizes":"16x16 32x32 48x48"},
            {"src":"/logo.svg","sizes":"any","type":"image/svg+xml"},
            {"src":"/both.png","sizes":"256x256","purpose":"any maskable"}]}"#;
        let m = parse_manifest("https://x.example/m.json", "https://x.example/", json).unwrap();
        assert_eq!(m.icons.len(), 5);
        assert_eq!(m.icons.iter().find(|i| i.src.ends_with("multi.png")).unwrap().size, Some(48));
        let order = rank_manifest_icons(&m.icons);
        assert_eq!(order, vec![
            "https://x.example/logo.svg", "https://x.example/both.png", "https://x.example/a192.png",
            "https://x.example/multi.png", "https://x.example/m512.png"]);
        // Only small icons: still ranked, largest first.
        let m = parse_manifest("https://x.example/m.json", "https://x.example/", r#"{"icons":[{"src":"/16.png","sizes":"16x16"},{"src":"/32.png","sizes":"32x32"}]}"#).unwrap();
        assert_eq!(rank_manifest_icons(&m.icons)[0], "https://x.example/32.png");
    }

    #[test]
    fn no_manifest_uses_page_metadata() {
        let meta = PageMeta {
            title: "  Example   News — Home ".into(), app_name: String::new(), theme_color: "#112233".into(),
            icons: vec![
                ["https://n.example/favicon.ico".into(), "icon".into(), String::new(), String::new()],
                ["https://n.example/apple.png".into(), "apple-touch-icon".into(), String::new(), String::new()],
                ["https://n.example/i96.png".into(), "icon".into(), "96x96".into(), "image/png".into()],
            ],
        };
        let p = plan("https://n.example/world/today?x=1#top", None, &meta).unwrap();
        assert_eq!(p.name, "Example News — Home");
        assert_eq!(p.start_url, "https://n.example/world/today?x=1");
        assert_eq!(p.scope, "https://n.example/");
        assert_eq!(p.icons, vec!["https://n.example/apple.png", "https://n.example/i96.png", "https://n.example/favicon.ico"]);
        assert_eq!(p.source, Source::PageMetadata);
        assert_eq!(p.theme_color.as_deref(), Some("#112233"));
        // No metadata at all: host name, no icons (letter tile later).
        let p = plan("https://bare.example/", None, &PageMeta::default()).unwrap();
        assert_eq!(p.name, "bare.example");
        assert!(p.icons.is_empty());
        assert!(plan("file:///etc/passwd", None, &PageMeta::default()).is_none());
    }

    #[test]
    fn identity_is_one_string_everywhere() {
        let m = parse_manifest("https://github.com/manifest.json", "https://github.com/", GITHUB).unwrap();
        let p = plan("https://github.com/", Some(&m), &PageMeta::default()).unwrap();
        let entry = desktop_entry("/home/u/Apps/Browsella-0.1.1-x86_64.AppImage", &p);
        let class = class_for(&p.slug);
        assert_eq!(class, "browsella-app-github-com");
        assert!(entry.contains(&format!("\nIcon={class}\n")));
        assert!(entry.contains(&format!("\nStartupWMClass={class}\n")));
        assert!(entry.contains("--browsella-app-id=github-com "));
        assert!(valid_slug(&p.slug));
        // Long ids get a hashed, bounded, distinct slug.
        let a = slug("https://very-long-subdomain.example.com/one/two/three/four/five/six/a");
        let b = slug("https://very-long-subdomain.example.com/one/two/three/four/five/six/b");
        assert_ne!(a, b);
        assert!(a.len() <= 48 && valid_slug(&a) && valid_slug(&b));
        assert_eq!(slug("https://a.example/?app=mail"), "a-example-app-mail");
        // Two different apps can share a plain slug; the distinct one differs and stays valid.
        assert_eq!(slug("https://a.example/app/mail"), slug("https://a.example/app-mail"));
        let d = distinct_slug(&slug("https://a.example/app-mail"), "https://a.example/app-mail");
        assert!(valid_slug(&d) && d != slug("https://a.example/app-mail") && d.starts_with("a-example-app-mail-"));
        assert_eq!(slug("https://open.spotify.com/?utm_source=pwa_install"), "open-spotify-com");
        assert_eq!(slug("https://x.com/?utm_source=homescreen&utm_medium=shortcut"), "x-com");
    }

    #[test]
    fn shortcuts_share_the_app_identity_and_stay_in_scope() {
        let json = r#"{"name":"Mail","start_url":"/mail/","shortcuts":[{"name":"Compose","url":"/mail/compose"},{"name":"Out","url":"https://other.example/"},{"url":"/mail/x"}]}"#;
        let m = parse_manifest("https://m.example/manifest.json", "https://m.example/mail/", json).unwrap();
        assert_eq!(m.shortcuts, vec![("Compose".to_owned(), "https://m.example/mail/compose".to_owned())]);
        let p = plan("https://m.example/mail/", Some(&m), &PageMeta::default()).unwrap();
        let entry = desktop_entry("/usr/bin/browsella", &p);
        assert_eq!(entry.matches("--browsella-app-id=m-example-mail ").count(), 2);
        assert!(entry.contains("[Desktop Action shortcut-0]\nName=Compose\n"));
    }

    #[test]
    fn exec_quoting_follows_the_desktop_entry_spec() {
        assert_eq!(exec_arg("https://a.example/?q=%20x"), "\"https://a.example/?q=%%20x\"");
        assert_eq!(exec_arg("a\"b$c`d\\e"), "\"a\\\\\"b\\\\$c\\\\`d\\\\\\\\e\"");
        assert_eq!(exec_arg("x\ny"), "\"xy\"");
    }

    #[test]
    fn png_dimensions_and_icon_dirs() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&180u32.to_be_bytes());
        png.extend_from_slice(&180u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((180, 180)));
        assert_eq!(icon_dir_size(180), 128);
        assert_eq!(icon_dir_size(512), 512);
        assert_eq!(icon_dir_size(10), 16);
        assert!(png_size(b"GIF89a").is_none());
    }

    #[test]
    fn letter_tile_is_escaped_and_colour_checked() {
        let svg = letter_tile_svg("<b>", Some("#123456"));
        assert!(svg.contains(">B<") && svg.contains("#123456"));
        let svg = letter_tile_svg("élan", Some("red\" onload=\"x"));
        assert!(svg.contains(">É<") && svg.contains("#4f6bed") && !svg.contains("onload"));
    }

    #[test]
    fn generated_entry_passes_desktop_file_validate() {
        let Ok(probe) = std::process::Command::new("desktop-file-validate").arg("--help").output() else { return };
        if !probe.status.success() { return; }
        let json = r#"{"name":"Mail & \"Co\" 100%","start_url":"/mail/?q=%20","shortcuts":[{"name":"Compose","url":"/mail/compose"}]}"#;
        let m = parse_manifest("https://m.example/manifest.json", "https://m.example/mail/", json).unwrap();
        let p = plan("https://m.example/mail/", Some(&m), &PageMeta::default()).unwrap();
        let dir = std::env::temp_dir().join(format!("browsella-dfv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{}.desktop", class_for(&p.slug)));
        std::fs::write(&file, desktop_entry("/home/u/My Apps/Browsella$1.AppImage", &p)).unwrap();
        let out = std::process::Command::new("desktop-file-validate").arg(&file).output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(out.status.success() && out.stdout.is_empty(), "{}", String::from_utf8_lossy(&out.stdout));
    }

    /// End-to-end detection matrix over real Chromium output. Generate the
    /// input with a local page that has a web app manifest, then:
    /// BROWSELLA_MATRIX=matrix.json cargo test matrix -- --ignored --nocapture
    #[test]
    #[ignore]
    fn matrix_from_chromium_output() {
        let path = std::env::var("BROWSELLA_MATRIX").expect("BROWSELLA_MATRIX");
        let rows: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut pass = 0;
        for row in &rows {
            let site = row["site"].as_str().unwrap();
            let doc = row["document_url"].as_str().unwrap();
            let meta: PageMeta = serde_json::from_value(row["meta"].clone()).unwrap();
            let manifest = row["manifest"].as_object()
                .filter(|m| !m["data"].as_str().unwrap_or("").trim().is_empty())
                .and_then(|m| parse_manifest(m["url"].as_str()?, doc, m["data"].as_str()?));
            let p = plan(doc, manifest.as_ref(), &meta).unwrap();
            let o = "http://127.0.0.1:18081";
            let first_icon = p.icons.first().map(String::as_str).unwrap_or("<letter tile>");
            let expect: (&str, &str, &str, &str, Source) = match site {
                "/gh/" | "/gh/RichUmbrella/Browsella/issues" => ("GitHub", "/gh/", "/gh/", "/i/512.png", Source::Manifest),
                "/mask/" => ("Mask App", "/mask/", "/mask/", "/i/192.png", Source::Manifest),
                "/small/" => ("Small", "/small/", "/small/", "/i/32.png", Source::Manifest),
                "/svg/" => ("SVG App", "/svg/", "/svg/", "/i/logo.svg", Source::Manifest),
                "/apple/" => ("Apple Only", "/apple/", "/", "/i/180.png", Source::PageMetadata),
                "/bare/" => ("127.0.0.1", "/bare/", "/", "<letter tile>", Source::PageMetadata),
                "/xorigin/" => ("CDN Manifest", "/xorigin/", "/xorigin/", "http://127.0.0.1:18082/cdn/icon.png", Source::Manifest),
                "/badjson/" => ("Bad JSON", "/badjson/", "/", "/i/96.png", Source::PageMetadata),
                "/redir/" => ("Redirected", "/redir/", "/redir/", "/i/192.png", Source::Manifest),
                "/auth/" => ("Login wall", "/auth/", "/", "<letter tile>", Source::PageMetadata),
                "/missing/" => ("404 manifest", "/missing/", "/", "/i/180.png", Source::PageMetadata),
                "/scoped/mail/" => ("Mail", "/scoped/mail/?src=pwa", "/scoped/", "/i/192.png", Source::Manifest),
                "/scoped/cal/" => ("Calendar", "/scoped/cal/", "/scoped/", "/i/192.png", Source::Manifest),
                "/evilstart/" => ("Evil Start", "/evilstart/", "/evilstart/", "/i/192.png", Source::Manifest),
                "/spa/" => ("SPA B", "/spa/b", "/spa/", "/i/512.png", Source::Manifest),
                "/mono/" => ("Mono", "/mono/", "/mono/", "<letter tile>", Source::Manifest),
                other => panic!("unexpected site {other}"),
            };
            let abs = |s: &str| if s.starts_with('/') { format!("{o}{s}") } else { s.to_owned() };
            let ok = p.name == expect.0 && p.start_url == abs(expect.1) && p.scope == abs(expect.2)
                && first_icon == abs(expect.3) && p.source == expect.4;
            println!("{} {site:38} name={:14} start={:40} scope={:28} icon={} slug={} src={:?}",
                if ok { "PASS" } else { "FAIL" }, p.name, p.start_url, p.scope, first_icon, p.slug, p.source);
            if ok { pass += 1; }
        }
        let mail = rows.iter().find(|r| r["site"] == "/scoped/mail/").is_some();
        println!("{pass}/{} passed (scoped apps on one origin present: {mail})", rows.len());
        assert_eq!(pass, rows.len());
    }
}
