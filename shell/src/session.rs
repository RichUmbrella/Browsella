// SPDX-License-Identifier: GPL-3.0-or-later
use serde::{Deserialize, Serialize};
use std::{fs, io::{self, Write}, path::Path};

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Clone)]
pub struct Visit {
    pub url: String,
    pub title: Option<String>,
    #[serde(default = "one_visit")]
    pub count: u32,
    /// Epoch seconds of the most recent visit (0 for pre-timestamp records).
    #[serde(default)]
    pub at: u64,
}

fn one_visit() -> u32 { 1 }

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Clone)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

/// What the start page paints: background, readability overlay and the
/// search form target. Validated before it ever reaches start.html.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct StartAppearance {
    #[serde(default)]
    pub background: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub size: String,
    #[serde(default)]
    pub position: String,
    #[serde(default)]
    pub overlay: u8,
    #[serde(default)]
    pub search_action: String,
    #[serde(default)]
    pub search_param: String,
    /// Artwork luminance class for the start page ("light" gets smoked ink).
    #[serde(default)]
    pub tone: String,
    /// Custom accent (#rrggbb) relayed from the chrome appearance, or empty.
    #[serde(default)]
    pub accent: String,
}

/// Only the values the UI actually produces are accepted: a hex colour or
/// transparent, artwork served by the start scheme or a capped data URL, a
/// brightness/saturate/blur filter, a known sizing keyword, an http(s) search
/// action and a plain parameter name.
pub fn sanitize_start_appearance(mut appearance: StartAppearance) -> Option<StartAppearance> {
    let colour_ok = appearance.background == "transparent"
        || (appearance.background.len() == 7 && appearance.background.starts_with('#')
            && appearance.background[1..].bytes().all(|b| b.is_ascii_hexdigit()));
    if !colour_ok { appearance.background = "transparent".into(); }

    let image_ok = {
        let image = appearance.image.as_str();
        let artwork = image.strip_prefix("url(\"media/backgrounds/")
            .or_else(|| image.strip_prefix("url(\"/media/backgrounds/"))
            .and_then(|rest| rest.strip_suffix(".webp\")"))
            .is_some_and(|id| !id.is_empty() && id.len() <= 64
                && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'));
        let data = image.starts_with("url(\"data:image/")
            && image.ends_with("\")")
            && image.len() <= 600_000
            && image.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=:;,()\"-._".contains(&b));
        artwork || data
    };
    if !image_ok { appearance.image.clear(); }

    let filter_ok = appearance.filter.is_empty()
        || (appearance.filter.len() <= 120 && appearance.filter.starts_with("brightness(")
            && appearance.filter.bytes().all(|b| b.is_ascii_digit() || b"()., -".contains(&b)
                || b.is_ascii_lowercase()));
    if !filter_ok { appearance.filter.clear(); }

    if !matches!(appearance.size.as_str(), "cover" | "contain" | "auto" | "100% 100%") {
        appearance.size = "cover".into();
    }
    let keyword = matches!(appearance.position.as_str(),
        "center" | "top" | "bottom" | "left" | "right"
        | "top left" | "top right" | "bottom left" | "bottom right");
    // A focal point arrives as "<x>% <y>%" (e.g. "45% 55%").
    let focal = !keyword && appearance.position.len() <= 16 && {
        let parts: Vec<&str> = appearance.position.split_whitespace().collect();
        parts.len() == 2 && parts.iter().all(|part| part.strip_suffix('%').is_some_and(|value|
            !value.is_empty() && value.parse::<f32>().is_ok_and(|number| (0.0..=100.0).contains(&number))))
    };
    if !keyword && !focal {
        appearance.position = "center".into();
    }
    appearance.overlay = appearance.overlay.min(85);
    if !matches!(appearance.tone.as_str(), "light" | "dark" | "mixed") { appearance.tone.clear(); }
    if !(appearance.accent.len() == 7 && appearance.accent.starts_with('#')
        && appearance.accent[1..].bytes().all(|b| b.is_ascii_hexdigit())) {
        appearance.accent.clear();
    }

    let action_ok = appearance.search_action.is_empty()
        || url::Url::parse(&appearance.search_action).ok().is_some_and(|url|
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty() && url.password().is_none()
                && url.as_str().len() <= 2048);
    if !action_ok { appearance.search_action.clear(); }
    if appearance.search_action.is_empty()
        || !(1..=32).contains(&appearance.search_param.len())
        || !appearance.search_param.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        appearance.search_action.clear();
        appearance.search_param.clear();
    }
    Some(appearance)
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Clone)]
pub struct Session {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    #[serde(default)]
    pub history: Vec<Visit>,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub pinned_extensions: Vec<String>,
    #[serde(default)]
    pub disabled_extensions: Vec<String>,
    /// Web Store installs dismissed before approval: present but must not be
    /// enableable until their permissions stage is approved.
    #[serde(default)]
    pub unapproved_extensions: Vec<String>,
    #[serde(default)]
    pub downloads_dir: Option<String>,
    #[serde(default)]
    pub shortcuts: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub start_appearance: Option<StartAppearance>,
    /// First paint uses the last palette, before the chrome renderer mounts.
    #[serde(default)]
    pub start_theme: Option<u8>,
    /// Host -> favicon data URL, so start-page tiles can show the real icon.
    #[serde(default)]
    pub favicons: std::collections::BTreeMap<String, String>,
    /// User-pinned start-page shortcuts, shown before frequently visited sites.
    #[serde(default)]
    pub start_shortcuts: Vec<Bookmark>,
    /// Sites installed as web apps (own desktop entry + profile dir).
    #[serde(default)]
    pub web_apps: Vec<WebApp>,
    /// Per-origin zoom percentages (25..=500), applied on load.
    #[serde(default)]
    pub zoom_by_origin: std::collections::BTreeMap<String, i32>,
    /// Remembered site permission decisions: "origin|kind" -> allow/deny.
    #[serde(default)]
    pub site_permissions: std::collections::BTreeMap<String, String>,
    /// Opt-in tab session restore (default off: fresh start page).
    #[serde(default)]
    pub restore_tabs: bool,
    /// Opt-in: install new releases from GitHub in the background.
    #[serde(default)]
    pub auto_update: bool,
    #[serde(default)]
    pub saved_tab_urls: Vec<String>,
    #[serde(default)]
    pub saved_active_tab: usize,
    /// Indices into `saved_tab_urls` of pinned tabs (absent in older files).
    #[serde(default)]
    pub saved_pinned_tabs: Vec<usize>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Clone)]
pub struct WebApp {
    pub slug: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub shortcuts: Vec<WebAppShortcut>,
    /// Navigation scope it was installed with (empty in older sessions:
    /// the start URL's directory is used).
    #[serde(default)]
    pub scope: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Clone)]
pub struct WebAppShortcut {
    pub name: String,
    pub url: String,
}

/// One imported login. Stored in a dedicated 0600 `passwords.json` beside
/// the session file (never in the session itself, which is rewritten on
/// every dispatch). Values are the decrypted credentials as imported.
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
pub struct StoredPassword {
    pub origin: String,
    pub username: String,
    pub password: String,
}

pub fn load_passwords(path: &Path) -> Vec<StoredPassword> {
    let Ok(bytes) = fs::read(path) else { return Vec::new() };
    if bytes.len() > 4 * 1024 * 1024 { return Vec::new() }
    let Ok(mut entries) = serde_json::from_slice::<Vec<StoredPassword>>(&bytes) else { return Vec::new() };
    entries.retain(|e| e.origin.len() <= 512 && e.username.len() <= 512 && e.password.len() <= 1024);
    entries.truncate(2000);
    entries
}

pub fn save_passwords(path: &Path, entries: &[StoredPassword]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    let result = (|| {
        serde_json::to_writer(&mut file, &entries)?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

impl Session {
    pub fn load(path: &Path) -> Option<Self> {
        if fs::metadata(path).ok()?.len() > 2 * 1024 * 1024 {
            return None;
        }
        let mut session: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        session.history.retain(|visit| visit.url.len() <= 8192 && super::web_url(&visit.url).is_some());
        session.history.truncate(1000);
        session.bookmarks.retain(|b| b.url.len() <= 8192 && super::web_url(&b.url).is_some());
        for bookmark in &mut session.bookmarks {
            bookmark.title = bookmark.title.trim().chars().take(200).collect();
        }
        session.bookmarks.truncate(5000);
        session.extensions.retain(|dir| {
            let path = Path::new(dir);
            path.is_absolute() && path.join("manifest.json").is_file()
        });
        session.extensions.truncate(64);
        session.pinned_extensions.retain(|dir| session.extensions.contains(dir));
        session.disabled_extensions.retain(|dir| session.extensions.contains(dir));
        session.unapproved_extensions.retain(|dir| session.extensions.contains(dir));
        session.width = session.width.clamp(480, 3840);
        session.height = session.height.clamp(360, 2160);
        if session.downloads_dir.as_deref().map(|d| std::path::Path::new(d).is_absolute()) != Some(true) {
            session.downloads_dir = None;
        }
        session.shortcuts.retain(|action, combo|
            super::SHORTCUT_ACTIONS.contains(&action.as_str()) && super::accelerator(combo).is_some());
        session.start_appearance = session.start_appearance.and_then(sanitize_start_appearance);
        session.favicons.retain(|host, icon| host.len() <= 255 && icon.len() <= 32768
            && icon.starts_with("data:image/"));
        while session.favicons.len() > 80 { session.favicons.pop_last(); }
        session.start_shortcuts.retain(|item| item.url.len() <= 8192 && super::web_url(&item.url).is_some());
        session.web_apps.retain(|app| {
            app.slug.len() <= 80 && app.slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && app.url.len() <= 8192 && super::web_url(&app.url).is_some()
        });
        session.web_apps.truncate(64);
        for app in &mut session.web_apps {
            app.shortcuts.retain(|s| s.url.len() <= 8192 && super::web_url(&s.url).is_some());
            app.shortcuts.truncate(4);
            for shortcut in &mut app.shortcuts {
                shortcut.name = shortcut.name.trim().chars().take(60).collect();
            }
        }
        session.zoom_by_origin.retain(|origin, pct| {
            *pct = (*pct).clamp(25, 500);
            origin.len() <= 512 && super::web_url(origin).is_some()
        });
        while session.zoom_by_origin.len() > 100 { session.zoom_by_origin.pop_first(); }
        session.site_permissions.retain(|key, value| {
            let valid_value = matches!(value.as_str(), "allow" | "deny");
            let valid_key = key.rsplit_once('|').is_some_and(|(origin, kind)| {
                super::content_requests::is_permission_kind(kind) && super::web_url(origin).is_some()
            });
            valid_value && valid_key
        });
        while session.site_permissions.len() > 200 { session.site_permissions.pop_first(); }
        session.saved_tab_urls.retain(|url| url.len() <= 8192 && super::web_url(url).is_some());
        session.saved_tab_urls.truncate(32);
        session.saved_active_tab = session.saved_active_tab.min(session.saved_tab_urls.len().saturating_sub(1));
        let tab_count = session.saved_tab_urls.len();
        session.saved_pinned_tabs.retain(|i| *i < tab_count);
        for app in &mut session.web_apps {
            app.name = app.name.trim().chars().take(80).collect();
        }
        session.start_shortcuts.truncate(12);
        for item in &mut session.start_shortcuts {
            item.title = item.title.trim().chars().take(60).collect();
        }
        Some(session)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
        let result = (|| {
            serde_json::to_writer(&mut file, self)?;
            file.flush()?;
            file.sync_all()?;
            fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}
