// SPDX-License-Identifier: GPL-3.0-or-later
use cef::{rc::*, *};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, path::PathBuf, sync::Mutex, time::{Duration, Instant}};

struct Prompt {
    id: u64,
    origin: String,
    kind: &'static str,
    /// Counts from when the question is first on screen: a background tab's can wait for its tab.
    expires: Option<Instant>,
    callback: Answer,
}

#[derive(Clone)]
enum Answer { Prompt(PermissionPromptCallback), Media(MediaAccessCallback, u32) }
impl Answer {
    fn give(&self, result: PermissionRequestResult) {
        match self {
            Self::Prompt(callback) => callback.cont(result),
            // Camera and microphone are granted exactly as asked or not at all.
            Self::Media(callback, requested) if result == PermissionRequestResult::ACCEPT => callback.cont(*requested),
            Self::Media(callback, _) => callback.cancel(),
        }
    }
}

/// Site permissions a user can decide on, as stored and shown, with Chromium's own setting for each.
/// `files` (a page changing a file the user picked) has none: it is asked every time.
pub fn permission_setting(kind: &str) -> Option<ContentSettingTypes> {
    Some(match kind {
        "notifications" => ContentSettingTypes::NOTIFICATIONS,
        "location" => ContentSettingTypes::GEOLOCATION,
        "camera" => ContentSettingTypes::MEDIASTREAM_CAMERA,
        "microphone" => ContentSettingTypes::MEDIASTREAM_MIC,
        "clipboard" => ContentSettingTypes::CLIPBOARD_READ_WRITE,
        "downloads" => ContentSettingTypes::AUTOMATIC_DOWNLOADS,
        "midi" => ContentSettingTypes::MIDI_SYSEX,
        "fonts" => ContentSettingTypes::LOCAL_FONTS,
        "windows" => ContentSettingTypes::WINDOW_MANAGEMENT,
        "idle" => ContentSettingTypes::IDLE_DETECTION,
        "keyboard" => ContentSettingTypes::KEYBOARD_LOCK,
        "pointer" => ContentSettingTypes::POINTER_LOCK,
        "network" => ContentSettingTypes::LOCAL_NETWORK,
        "computer" => ContentSettingTypes::LOOPBACK_NETWORK,
        // Set by hand, never asked for. `popup_allowed` and `apply_sound` enforce the last two in every kind of tab.
        "cookies" => ContentSettingTypes::COOKIES,
        "javascript" => ContentSettingTypes::JAVASCRIPT,
        "popups" => ContentSettingTypes::POPUPS,
        "sound" => ContentSettingTypes::SOUND,
        _ => return None,
    })
}

/// The kind a single Chromium request asks for; anything else stays refused.
fn requested_kind(requested: u32) -> Option<&'static str> {
    [(PermissionRequestTypes::NOTIFICATIONS, "notifications"), (PermissionRequestTypes::GEOLOCATION, "location"),
        (PermissionRequestTypes::CLIPBOARD, "clipboard"), (PermissionRequestTypes::MULTIPLE_DOWNLOADS, "downloads"),
        (PermissionRequestTypes::MIDI_SYSEX, "midi"), (PermissionRequestTypes::LOCAL_FONTS, "fonts"),
        (PermissionRequestTypes::WINDOW_MANAGEMENT, "windows"), (PermissionRequestTypes::IDLE_DETECTION, "idle"),
        (PermissionRequestTypes::KEYBOARD_LOCK, "keyboard"), (PermissionRequestTypes::POINTER_LOCK, "pointer"),
        (PermissionRequestTypes::LOCAL_NETWORK, "network"), (PermissionRequestTypes::LOOPBACK_NETWORK, "computer"),
        (PermissionRequestTypes::FILE_SYSTEM_ACCESS, "files"),
    ].into_iter().find(|(kind, _)| kind.get_raw() as u32 == requested).map(|(_, name)| name)
}

/// The remembered answer for `kind` ("camera and microphone" is two kinds):
/// refused if any part is, allowed only if every part is.
fn remembered(origin: &str, kind: &str) -> Option<bool> {
    super::peek(|slot| {
        let saved = &slot.as_ref()?.site_permissions;
        let answers: Vec<_> = kind.split(" and ").map(|kind| saved.get(&format!("{origin}|{kind}")).map(String::as_str)).collect();
        if answers.contains(&Some("deny")) { Some(false) } else { answers.iter().all(|a| *a == Some("allow")).then_some(true) }
    })
}

/// A pop-up opened blank, then sent to an ad (a pop-under): closed instead.
fn blank_popup_goes_to_ad(browser: &Browser, frame: &Frame, url: &str) -> bool {
    let Some(host) = browser.host() else { return false };
    if !matches!(CefString::from(&frame.url()).to_string().as_str(), "" | "about:blank") { return false; }
    let Some(opener) = browser_host_get_browser_by_identifier(host.opener_identifier()).filter(|_| host.opener_identifier() > 0) else { return false };
    let from = opener.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    if !super::network_blocker::popup_blocked(url, &from, opener.identifier()) { return false; }
    host.close_browser(1);
    true
}

thread_local! {
    /// Tabs a page just opened as pop-ups: (opener's address, when). Their first page may redirect to an ad.
    static FRESH_POPUPS: RefCell<BTreeMap<i32, (String, Instant)>> = const { RefCell::new(BTreeMap::new()) };
}
const FRESH_FOR: Duration = Duration::from_secs(20);

/// Watches a tab opened as a pop-up for a while: if it is sent on to an ad, it closes.
pub fn watch_popup(tab: i32, opener_url: String) {
    FRESH_POPUPS.with_borrow_mut(|all| {
        all.retain(|_, (_, at)| at.elapsed() < FRESH_FOR);
        all.insert(tab, (opener_url, Instant::now()));
    });
}

/// A fresh pop-up tab redirected (not clicked) to an ad: the tab closes instead.
fn popup_tab_goes_to_ad(browser: &Browser, url: &str, gesture: bool) -> bool {
    let id = browser.identifier();
    let Some(opener) = FRESH_POPUPS.with_borrow(|all| all.get(&id).filter(|(_, at)| at.elapsed() < FRESH_FOR).map(|(from, _)| from.clone())) else { return false };
    if gesture { FRESH_POPUPS.with_borrow_mut(|all| all.remove(&id)); return false; }
    if !super::network_blocker::popup_blocked(url, &opener, id) { return false; }
    FRESH_POPUPS.with_borrow_mut(|all| all.remove(&id));
    // Not now: closing the tab inside this navigation check destroys the check mid-call.
    post_task(ThreadId::UI, Some(&mut CloseAdTab::new(id)));
    true
}

wrap_task! {
    struct CloseAdTab { id: i32 }
    impl Task {
        fn execute(&self) { super::defer(super::Pending::CloseTab(self.id)); }
    }
}

/// A page sends its own tab to an ad without a click (a script or meta redirect): stays put instead.
/// Typed addresses, bookmarks and reloads are not links, so they always go.
fn page_sent_to_ad(browser: Option<&Browser>, frame: &Frame, request: &Request, url: &str, gesture: bool) -> bool {
    // The binding hands the C value through as is; read it as the number it is (source | qualifier flags).
    let transition = unsafe { *(request.transition_type().as_ref() as *const _ as *const u32) };
    if gesture || transition & 0xff != 0 { return false; }
    let from = CefString::from(&frame.url()).to_string();
    http_url(&from) && super::network_blocker::popup_blocked(url, &from, browser.map_or(-1, |b| b.identifier()))
}

/// New windows and tabs a page opens: only on a click, unless the site may always (or never) open them.
fn popup_allowed(opener: Option<&Browser>, gesture: bool, scripted: bool) -> bool {
    match opener.and_then(browser_origin).and_then(|origin| remembered(&origin, "popups")) {
        Some(true) => true,
        Some(false) => gesture && !scripted,
        None => gesture,
    }
}

thread_local! {
    /// Tabs muted by their site's setting, not by the user.
    static SILENCED: RefCell<std::collections::BTreeSet<i32>> = const { RefCell::new(std::collections::BTreeSet::new()) };
}

/// Mutes a tab while it shows a site whose sound is off.
pub fn apply_sound(browser: &Browser, silent: bool) {
    let (Some(host), id) = (browser.host(), browser.identifier()) else { return };
    SILENCED.with_borrow_mut(|tabs| {
        if silent && host.is_audio_muted() == 0 && tabs.insert(id) { host.set_audio_muted(1); }
        else if !silent && tabs.remove(&id) { host.set_audio_muted(0); }
    });
}

/// The same, from the saved setting for the page's site.
pub fn sound_for(browser: &Browser) {
    apply_sound(browser, browser_origin(browser).and_then(|origin| remembered(&origin, "sound")) == Some(false));
}

/// The scheme of an address another program opens (mailto:, tel:, zoommtg:), if it is safe to offer.
pub fn external_scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let plain = scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.len() <= 64
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    // Ours, or a file manager's way into local or network files (KDE kio, GVfs).
    const OURS: [&str; 31] = ["http", "https", "ws", "wss", "about", "data", "blob", "file", "filesystem", "javascript", "vbscript", "view-source",
        "browsella", "chrome", "chrome-extension", "chrome-untrusted", "devtools", "shell", "afp", "nfs", "disk", "disks",
        "smb", "sftp", "fish", "ftp", "trash", "desktop", "applications", "remote", "kio"];
    (plain && url.len() <= 8192 && !OURS.iter().any(|own| scheme.eq_ignore_ascii_case(own))).then_some(scheme)
}

// Tabs whose page has asked to open another program without a click, until the user does something there.
thread_local! { static ASKED_UNPROMPTED: RefCell<BTreeSet<i32>> = const { RefCell::new(BTreeSet::new()) }; }

/// The user clicked, typed an address or opened the program: the page in `tab` may ask once more by itself.
pub fn user_acted(tab: i32) { ASKED_UNPROMPTED.with_borrow_mut(|all| { all.remove(&tab); }); }

/// A link for another program: never followed here, only offered. True when `url` is one.
/// Without a click just once, and only by the page itself (`main`): a finished sign-in returns to its program that way.
fn offer_external(browser: Option<&Browser>, url: &str, gesture: bool, main: bool) -> bool {
    if external_scheme(url).is_none() { return false; }
    let may = |tab| gesture || (main && ASKED_UNPROMPTED.with_borrow_mut(|all| all.insert(tab)));
    if let Some(browser) = browser.filter(|browser| may(browser.identifier())) { super::defer(super::Pending::External(browser.identifier(), url.to_owned())); }
    true
}

/// Answers from memory, or puts the question to the user.
/// Never remembered: a page changing files, and sharing the screen.
fn asked_every_time(kind: &str) -> bool { matches!(kind, "files" | "screen" | "screen with sound") }

fn ask(tab: i32, id: u64, origin: String, kind: &'static str, callback: Answer) {
    if let Some(allow) = remembered(&origin, kind).filter(|_| !asked_every_time(kind)) {
        return callback.give(if allow { PermissionRequestResult::ACCEPT } else { PermissionRequestResult::DENY });
    }
    // Questions asked together wait their turn; a page that keeps asking gets "dismissed" past a few.
    let refused = PROMPTS.with_borrow_mut(|prompts| {
        let queue = prompts.entry(tab).or_default();
        if queue.len() >= MAX_QUEUED { return Some(callback); }
        queue.push_back(Prompt { id, origin, kind, expires: None, callback });
        None
    });
    if let Some(callback) = refused { callback.give(PermissionRequestResult::DISMISS); }
    super::state::changed();
}
const MAX_QUEUED: usize = 6;

struct Download {
    name: String,
    url: String,
    state: &'static str,
    percent: i32,
    is_pdf: bool,
    saved_path: Option<PathBuf>,
    /// Where it is being saved. Chromium asks again when a dropped download resumes.
    target: Option<PathBuf>,
    start: Option<BeforeDownloadCallback>,
    controls: Option<DownloadItemCallback>,
    received: i64,
    total: i64,
    /// Bytes per second while downloading.
    speed: i64,
    reason: Option<&'static str>,
    /// Display order (newest highest): history from earlier runs sorts below this run's downloads.
    seq: u64,
}
static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1_000);

/// A finished download as kept in the profile's `downloads.json`.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedDownload {
    name: String,
    url: String,
    state: String,
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    is_pdf: bool,
    #[serde(default)]
    total: i64,
    #[serde(default)]
    reason: Option<String>,
}

/// Downloads kept from earlier runs get ids far above Chromium's own, which count from 1.
const LOADED_IDS: u32 = 1_000_000_000;
/// Profile folder of a normal (non-private) window: download history and the ask-where switch live there.
static PROFILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static ASK_WHERE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn configure(profile: PathBuf) {
    ASK_WHERE.store(profile.join("downloads-ask-where").is_file(), std::sync::atomic::Ordering::Relaxed);
    let saved: Vec<SavedDownload> = std::fs::read(profile.join("downloads.json")).ok()
        .filter(|bytes| bytes.len() < 4 * 1024 * 1024)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    DOWNLOADS.with_borrow_mut(|items| for (i, d) in saved.into_iter().rev().take(64).rev().enumerate() {
        let state = match d.state.as_str() { "complete" => "complete", "cancelled" => "cancelled", _ => "failed" };
        let reason = d.reason.as_deref().and_then(|r| REASONS.iter().map(|(_, text)| *text).chain([reason_text(0)]).find(|text| *text == r));
        items.insert(LOADED_IDS + i as u32, Download { name: d.name.chars().take(200).collect(), url: kept_url(d.url), state, percent: 100 * (state == "complete") as i32,
            is_pdf: d.is_pdf, saved_path: d.path.filter(|p| p.is_absolute()), target: None, start: None, controls: None,
            received: d.total, total: d.total, speed: 0, reason, seq: i as u64 });
    });
    let _ = PROFILE.set(profile);
}

pub fn ask_where() -> bool { ASK_WHERE.load(std::sync::atomic::Ordering::Relaxed) }

/// A file Browsella wrote itself (a saved page, a screenshot), listed with the downloads.
pub fn record_saved(name: String, url: String, path: PathBuf, size: i64) {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(900_000_000);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    DOWNLOADS.with_borrow_mut(|items| { items.insert(id, Download { name, url: kept_url(url), state: "complete", percent: 100,
        is_pdf: false, saved_path: Some(path), target: None, start: None, controls: None, received: size, total: size, speed: 0, reason: None, seq }); });
    save_history();
}

pub fn set_ask_where(enabled: bool) -> std::io::Result<()> {
    let Some(profile) = PROFILE.get() else { return Ok(()) };
    let flag = profile.join("downloads-ask-where");
    if enabled { std::fs::write(flag, b"")?; } else if flag.exists() { std::fs::remove_file(flag)?; }
    ASK_WHERE.store(enabled, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Writes the finished downloads to the profile (never in private windows: no profile is set there).
fn save_history() {
    let Some(profile) = PROFILE.get() else { return };
    let saved: Vec<SavedDownload> = DOWNLOADS.with_borrow(|items| { let mut all: Vec<_> = items.values().collect(); all.sort_by_key(|d| d.seq); all }.into_iter()
        .filter(|d| matches!(d.state, "complete" | "cancelled" | "failed"))
        .map(|d| SavedDownload { name: d.name.clone(), url: d.url.clone(), state: d.state.into(), path: d.saved_path.clone(),
            is_pdf: d.is_pdf, total: d.total, reason: d.reason.map(Into::into) }).collect());
    let Ok(bytes) = serde_json::to_vec(&saved) else { return };
    let (path, temporary) = (profile.join("downloads.json"), profile.join("downloads.json.tmp"));
    use std::os::unix::fs::OpenOptionsExt;
    let written = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)
        .and_then(|mut file| { use std::io::Write; file.write_all(&bytes) })
        .and_then(|_| std::fs::rename(&temporary, &path));
    if let Err(error) = written { eprintln!("Unable to save download history: {error}"); }
}

/// Chromium's interrupt reasons (cef_download_interrupt_reason_t) in words.
const REASONS: [(i32, &str); 23] = [
    (1, "Couldn't write the file"), (2, "No permission to save there"), (3, "Disk is full"),
    (5, "File name too long"), (6, "File too large for the disk"), (7, "Blocked as unsafe"),
    (11, "Blocked by the system"), (20, "Network error"), (21, "Network timed out"),
    (22, "Network disconnected"), (23, "Server unavailable"), (30, "Server error"),
    (33, "File not found on the server"), (34, "Not signed in to the server"), (35, "Server certificate problem"),
    (36, "The server refused"), (24, "Invalid request"), (31, "The server can't resume this download"),
    (37, "Server unreachable"), (38, "The server sent an incomplete file"), (39, "Unsafe redirect"),
    (41, "Browsella closed during the download"), (50, "Browsella stopped during the download"),
];
fn reason_text(code: i32) -> &'static str {
    REASONS.iter().find(|(c, _)| *c == code).map_or("Download failed", |(_, text)| *text)
}

thread_local! {
    static PROMPTS: RefCell<BTreeMap<i32, std::collections::VecDeque<Prompt>>> = const { RefCell::new(BTreeMap::new()) };
    /// Tabs whose page process ended; loading anything starts a new one.
    static CRASHED: RefCell<std::collections::BTreeSet<i32>> = const { RefCell::new(std::collections::BTreeSet::new()) };
    static DOWNLOADS: RefCell<BTreeMap<u32, Download>> = const { RefCell::new(BTreeMap::new()) };
    static SAVE_AS: RefCell<Option<String>> = const { RefCell::new(None) };
    /// File names extensions gave their downloads, by address, until each one starts.
    static NAMED: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    static DEFAULT_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Files a page made itself (blob:, data:) count too.
/// A `data:` address is the file itself: the list and its history don't carry it.
fn kept_url(url: String) -> String { if url.starts_with("data:") || url.len() > 8192 { String::new() } else { url } }

/// Starts a download an extension's worker asked for, in the tab `host`.
pub fn download_for_extension(host: &BrowserHost, url: &str, name: String, ask: bool) {
    if !downloadable(url) { return; }
    if !name.is_empty() {
        NAMED.with_borrow_mut(|all| { all.truncate(63); all.insert(0, (url.to_owned(), name)); });
    }
    if ask { SAVE_AS.with_borrow_mut(|wanted| *wanted = Some(url.to_owned())); }
    host.start_download(Some(&url.into()));
}

fn downloadable(url: &str) -> bool {
    ["blob:", "data:", "chrome-extension://"].iter().any(|scheme| url.starts_with(scheme)) || super::web_url(url).is_some()
}

pub fn crashed(tab: i32) -> bool { CRASHED.with_borrow(|tabs| tabs.contains(&tab)) }

pub fn clear_crashed(tab: i32) { CRASHED.with_borrow_mut(|tabs| { tabs.remove(&tab); }); }

pub fn set_default_dir(path: Option<PathBuf>) {
    DEFAULT_DIR.with_borrow_mut(|dir| *dir = path);
}

pub fn default_dir() -> Option<PathBuf> {
    DEFAULT_DIR.with_borrow(|dir| dir.clone())
}

// Only the chosen directory receives downloads; names are sanitized and
// collisions get a numeric suffix so an existing file is never overwritten.
fn sanitize_name(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if matches!(c, '/' | '\\') || c.is_control() { '_' } else { c }).collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." { return "Download".into(); }
    // Linux allows 255 bytes; leave room for " (127)". Keep a short extension.
    const MAX: usize = 240;
    if cleaned.len() <= MAX { return cleaned.to_owned(); }
    let ext = cleaned.rfind('.').map(|i| &cleaned[i..]).filter(|e| e.len() <= 16).unwrap_or("");
    let mut end = MAX - ext.len();
    while !cleaned.is_char_boundary(end) { end -= 1; }
    format!("{}{ext}", cleaned[..end].trim_end())
}

fn collision_path(dir: &std::path::Path, name: &str, kept: impl Fn(&std::path::Path) -> bool) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() && !kept(&candidate) { return candidate; }
    let path = std::path::Path::new(name);
    let stem = path.file_stem().map_or("Download".to_string(), |s| s.to_string_lossy().into_owned());
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 1..128 {
        let candidate = dir.join(format!("{stem} ({i}){ext}"));
        if !candidate.exists() && !kept(&candidate) { return candidate; }
    }
    dir.join(format!("{stem}-{nanoseconds}{ext}", nanoseconds=std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)))
}

fn browser_origin(browser: &Browser) -> Option<String> {
    let url = CefString::from(&browser.main_frame()?.url()).to_string();
    Some(super::web_url(&url)?.origin().ascii_serialization())
}

/// Takes question `id` (or, with `None`, the first) of `tab` out of its queue.
fn take(tab: i32, id: Option<u64>) -> Option<Prompt> {
    PROMPTS.with_borrow_mut(|prompts| {
        let queue = prompts.get_mut(&tab)?;
        let at = id.map_or(Some(0), |id| queue.iter().position(|p| p.id == id))?;
        let prompt = queue.remove(at);
        if queue.is_empty() { prompts.remove(&tab); }
        prompt
    })
}

/// A closed tab's questions go with it.
pub fn forget(tab: i32) {
    for prompt in PROMPTS.with_borrow_mut(|prompts| prompts.remove(&tab)).into_iter().flatten() { prompt.callback.give(PermissionRequestResult::DISMISS); }
}

/// Question `id`'s card closed unanswered: the page hears "dismissed" and may ask again.
pub fn dismiss(tab: i32, id: u64) {
    if let Some(prompt) = take(tab, Some(id)) { prompt.callback.give(PermissionRequestResult::DISMISS); }
}

pub fn prompts(browser: &Browser) -> Value {
    let tab = browser.identifier();
    // The first question waiting: ones gone stale are dismissed, and ones answered meanwhile
    // (the same site asked twice) get that answer without a card.
    loop {
        let Some((origin, kind, stale)) = PROMPTS.with_borrow(|prompts| prompts.get(&tab)?.front().map(|prompt| (prompt.origin.clone(), prompt.kind,
            prompt.expires.is_some_and(|at| Instant::now() >= at) || browser_origin(browser).as_ref() != Some(&prompt.origin)))) else { break };
        let known = remembered(&origin, kind).filter(|_| !stale && !asked_every_time(kind));
        if !stale && known.is_none() { break; }
        let Some(prompt) = take(tab, None) else { break };
        // Its card may still be up (the page moved on, or nobody answered in time).
        if stale && super::asks::asking_permission() { super::defer(super::Pending::AskGone(tab)); }
        prompt.callback.give(match known { Some(true) => PermissionRequestResult::ACCEPT, Some(false) => PermissionRequestResult::DENY, None => PermissionRequestResult::DISMISS });
    }
    PROMPTS.with_borrow_mut(|prompts| {
        prompts.get_mut(&tab).and_then(|queue| queue.front_mut()).map_or(Value::Null, |p| {
            p.expires.get_or_insert_with(|| Instant::now() + Duration::from_secs(45));
            // Shown as a card when no other card is open; the toolbar bar is only the fallback.
            let card = super::asks::permission(browser, &p.id.to_string(), &p.origin, p.kind);
            json!({"id": p.id.to_string(), "origin": p.origin, "kind": p.kind, "card": card})
        })
    })
}

/// Chromium keeps its own answer per site and stops asking once it has one, so
/// Browsella's Allow, Block and Ask must reach it too.
pub fn set_chromium_permission(browser: &Browser, origin: &str, kind: &str, allow: Option<bool>) {
    let Some(kind) = permission_setting(kind) else { return };
    let value = match allow {
        Some(true) => ContentSettingValues::ALLOW,
        Some(false) => ContentSettingValues::BLOCK,
        None => ContentSettingValues::DEFAULT,
    };
    let Some(context) = browser.host().and_then(|host| host.request_context()) else { return };
    let origin = CefString::from(origin);
    context.set_content_setting(Some(&origin), Some(&origin), kind, value);
}

wrap_task! {
    // The click on Allow took the keyboard, and some answers (the clipboard) only work in the page that has it.
    // So once the toolbar has closed its question and the page is laid out again: focus, then the answer.
    struct GivePermission { callback: Answer, result: PermissionRequestResult, page: Browser, focused: bool }
    impl Task {
        fn execute(&self) {
            if self.focused { return self.callback.give(self.result); }
            if let Some(view) = browser_view_get_for_browser(Some(&mut self.page.clone())) { view.request_focus(); }
            if let Some(host) = self.page.host() { host.set_focus(1); }
            post_delayed_task(ThreadId::UI, Some(&mut GivePermission::new(self.callback.clone(), self.result, self.page.clone(), true)), 40);
        }
    }
}

pub fn resolve_permission(browser: &Browser, id: &str, allow: bool) -> Option<()> {
    let key = id.parse::<u64>().ok()?;
    let tab = browser.identifier();
    let prompt = take(tab, Some(key))?;
    let current = prompt.expires.is_some_and(|at| Instant::now() < at)
        && browser_origin(browser).as_ref() == Some(&prompt.origin);
    let result = if !current { PermissionRequestResult::DISMISS }
        else if allow { PermissionRequestResult::ACCEPT }
        else { PermissionRequestResult::DENY };
    if current && !asked_every_time(prompt.kind) {
        for kind in prompt.kind.split(" and ") { set_chromium_permission(browser, &prompt.origin, kind, Some(allow)); }
        // Persist via the Pending queue: resolve_permission runs inside
        // dispatch (SHELL already mutably borrowed there).
        super::defer(super::Pending::PersistPermission {
            origin: prompt.origin.clone(), kind: prompt.kind.to_owned(), allow,
        });
    }
    post_delayed_task(ThreadId::UI, Some(&mut GivePermission::new(prompt.callback, result, browser.clone(), false)), 120);
    Some(())
}

thread_local! {
    /// The address each page is at or on its way to, by browser id.
    static GOING_TO: std::cell::RefCell<std::collections::BTreeMap<i32, String>> = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}
/// Is the page at, or on its way to, the site (scheme, host and port) of `origin`?
pub fn going_to(id: i32, origin: &str) -> bool {
    GOING_TO.with_borrow(|all| all.get(&id).is_some_and(|url| same_origin(url, origin)))
}
fn same_origin(a: &str, b: &str) -> bool {
    matches!((url::Url::parse(a), url::Url::parse(b)), (Ok(a), Ok(b)) if a.origin().is_tuple() && a.origin() == b.origin())
}

thread_local! {
    /// Tabs whose first page has answered, or asked for a login.
    static ANSWERED: RefCell<std::collections::BTreeSet<i32>> = const { RefCell::new(std::collections::BTreeSet::new()) };
}
/// An extension that watches requests is starting with Browsella.
pub static WATCHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Chromium holds a page requested while such an extension starts, and never sends it: the restored tab stayed
/// white. Ask once more. shortcut: a site slower than this is asked twice, only for a tab's first page at start-up.
fn watch_start(id: i32, url: &str) {
    static FIRST: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    if FIRST.get_or_init(Instant::now).elapsed() > Duration::from_secs(5) || !WATCHED.load(std::sync::atomic::Ordering::Relaxed) { return; }
    if ANSWERED.with_borrow(|all| all.contains(&id)) { return; }
    post_delayed_task(ThreadId::UI, Some(&mut AskAgain::new(id, url.to_owned())), 1000);
}
fn answered(id: i32) { ANSWERED.with_borrow_mut(|all| { all.insert(id); }); }

wrap_task! {
    struct AskAgain { id: i32, url: String }
    impl Task {
        fn execute(&self) {
            if ANSWERED.with_borrow(|all| all.contains(&self.id)) || GOING_TO.with_borrow(|all| all.get(&self.id) != Some(&self.url)) { return; }
            answered(self.id); // once
            if let Some(frame) = browser_host_get_browser_by_identifier(self.id).filter(|b| b.is_loading() != 0).and_then(|b| b.main_frame()) {
                frame.load_url(Some(&self.url.as_str().into()));
            }
        }
    }
}

wrap_request_handler! {
    pub struct ContentNavigation;
    impl RequestHandler {
        fn resource_request_handler(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
            _request: Option<&mut Request>, navigation: i32, download: i32,
            initiator: Option<&CefString>, _disable_default: Option<&mut i32>) -> Option<ResourceRequestHandler> {
            // Always a handler (it also reads sign-ins to offer saving); blocking is checked inside it.
            if download != 0 { return None; }
            let origin = initiator.map(CefString::to_string)
                .filter(|origin| !origin.is_empty() && origin != "null")
                // A frame being navigated still shows its old page: the page embedding it asked.
                .or_else(|| frame.map(|frame| if navigation != 0 { frame.parent().unwrap_or_else(|| frame.clone()) } else { frame.clone() })
                    .map(|frame| CefString::from(&frame.url()).to_string()))
                .unwrap_or_default();
            let top = browser.and_then(|browser| browser.main_frame())
                .map(|main| CefString::from(&main.url()).to_string())
                // Extension pages and other non-web tops keep Chromium's own cookie rules.
                .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
                .unwrap_or_default();
            Some(super::network_blocker::NetworkFilter::new(origin, top))
        }

        fn on_before_browse(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
                            request: Option<&mut Request>, gesture: i32, redirect: i32) -> i32 {
            let url = request.as_ref().map(|request| CefString::from(&request.url()).to_string()).unwrap_or_default();
            if let Some(browser) = browser.as_deref().filter(|_| gesture != 0) { user_acted(browser.identifier()); }
            if offer_external(browser.as_deref(), &url, gesture != 0, frame.as_ref().is_some_and(|frame| frame.is_main() != 0)) { return 1; }
            let Some(frame) = frame.filter(|frame| frame.is_main() != 0) else { return 0 };
            // A page can only close itself with this, which no redirect may do to it.
            if url == super::CLOSE_MARK {
                if let Some(browser) = browser.filter(|_| redirect == 0) { super::defer(super::Pending::CloseTab(browser.identifier())); }
                return 1;
            }
            if browser.as_deref().is_some_and(|browser| blank_popup_goes_to_ad(browser, &frame, &url) || popup_tab_goes_to_ad(browser, &url, gesture != 0)) { return 1; }
            if request.as_deref().is_some_and(|request| page_sent_to_ad(browser.as_deref(), &frame, request, &url, gesture != 0)) { return 1; }
            if let Some(browser) = browser {
                GOING_TO.with_borrow_mut(|all| all.insert(browser.identifier(), url.clone()));
                if let Some(request) = request.as_ref().filter(|_| redirect == 0) { super::heads_for(browser.identifier(), &CefString::from(&request.url()).to_string()); }
                if redirect == 0 && url.starts_with("http") && request.as_ref().is_some_and(|r| CefString::from(&r.method()).to_string() == "GET") { watch_start(browser.identifier(), &url); }
                forget(browser.identifier());
            }
            // Installed app windows: a link the user follows out of the
            // app's scope opens in a normal Browsella tab instead.
            if let (Some(app), Some(request)) = (super::APP_IDENTITY.get(), request) {
                let to = CefString::from(&request.url()).to_string();
                let from = CefString::from(&frame.url()).to_string();
                if super::app_leaves_scope(&app.scope, &from, &to, gesture != 0, redirect != 0) && super::open_in_browser(&to) {
                    return 1;
                }
            }
            0
        }

        fn auth_credentials(&self, browser: Option<&mut Browser>, origin_url: Option<&CefString>, is_proxy: i32, host: Option<&CefString>, port: i32,
                            realm: Option<&CefString>, _scheme: Option<&CefString>, callback: Option<&mut AuthCallback>) -> i32 {
            if let Some(browser) = browser.as_ref() { answered(browser.identifier()); }
            super::asks::sign_in(browser, origin_url, is_proxy != 0, host, port, realm, callback)
        }

        fn on_render_process_terminated(&self, browser: Option<&mut Browser>, status: TerminationStatus, code: i32, _text: Option<&CefString>) {
            let Some(browser) = browser else { return };
            eprintln!("Browsella: page process ended ({status:?}, {code})");
            CRASHED.with_borrow_mut(|tabs| { tabs.insert(browser.identifier()); });
            super::asks::crashed(browser);
        }

        fn on_render_process_unresponsive(&self, browser: Option<&mut Browser>, callback: Option<&mut UnresponsiveProcessCallback>) -> i32 {
            super::asks::hung(browser, callback)
        }
        fn on_render_process_responsive(&self, browser: Option<&mut Browser>) { super::asks::recovered(browser); }

        // Middle-click, Ctrl+click and Shift+click arrive here, not in
        // on_before_popup. Unhandled, Alloy tabs navigated in place and the
        // Chrome-style first tab opened a stock Chromium window.
        fn on_open_urlfrom_tab(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
                               target_url: Option<&CefString>, target_disposition: WindowOpenDisposition,
                               user_gesture: i32) -> i32 {
            if target_disposition == WindowOpenDisposition::CURRENT_TAB { return 0; }
            if offer_external(browser.as_deref(), &target_url.map(|url| url.to_string()).unwrap_or_default(), user_gesture != 0, false) { return 1; }
            // Middle-click and Ctrl-click on an ad link: the same check as a pop-up.
            if let (Some(browser), Some(url)) = (browser.as_deref(), target_url) {
                let opener = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
                if super::network_blocker::popup_blocked(&url.to_string(), &opener, browser.identifier()) { return 1; }
            }
            if let (Some(app), Some(url)) = (super::APP_IDENTITY.get(), target_url) {
                let url = url.to_string();
                if super::app_leaves_scope(&app.scope, "", &url, user_gesture != 0, false) && super::open_in_browser(&url) {
                    return 1;
                }
            }
            super::open_popup_as_tab(browser.map_or(-1, |b| b.identifier()), target_url, target_disposition);
            1 // 0 would load it in this tab
        }
    }
}

wrap_life_span_handler! {
    pub struct ContentLife;
    impl LifeSpanHandler {
        fn do_close(&self, browser: Option<&mut Browser>) -> i32 {
            // A closed tab: remove its view (that completes the close) instead
            // of letting CEF ask the whole window to close.
            let Some(id) = browser.map(|b| b.identifier()) else { return 0 };
            // A pop-up card: left alone, CEF would close the browser window holding it.
            if super::popup_closing(id) { return 1; }
            if super::CLOSING_TABS.with_borrow(|ids| ids.contains(&id)) { super::defer(super::Pending::TabClosed(id)); return 1; }
            // A page closing its own tab (`window.close()`): left alone, CEF would close the whole window. An installed app's window does go.
            let own = super::APP_IDENTITY.get().is_none() && super::CLOSE_ATTEMPTS.load(super::Ordering::Relaxed) == 0
                && super::peek(|slot| slot.as_ref().is_some_and(|shell| shell.tab_index(id).is_some()));
            if own { super::defer(super::Pending::CloseTab(id)); }
            own as i32
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser { GOING_TO.with_borrow_mut(|all| all.remove(&browser.identifier())); forget(browser.identifier()); super::pip::page_gone(browser.identifier()); super::defer(super::Pending::TabClosed(browser.identifier())); }
        }
        fn on_before_popup(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
                           _popup_id: i32, target_url: Option<&CefString>,
                           _target_frame_name: Option<&CefString>, target_disposition: WindowOpenDisposition,
                           user_gesture: i32, _popup_features: Option<&PopupFeatures>,
                           _window_info: Option<&mut WindowInfo>, _client: Option<&mut Option<Client>>,
                           _settings: Option<&mut BrowserSettings>,
                           _extra_info: Option<&mut Option<DictionaryValue>>,
                           _no_javascript_access: Option<&mut i32>) -> i32 {
            if offer_external(_browser.as_deref(), &target_url.map(|url| url.to_string()).unwrap_or_default(), user_gesture != 0, false) { return 1; }
            if !popup_allowed(_browser.as_deref(), user_gesture != 0, target_disposition == WindowOpenDisposition::NEW_POPUP) { return 1; }
            // Ad pop-ups and pop-unders ride on a click anywhere on the page.
            if let (Some(browser), Some(url)) = (_browser.as_deref(), target_url) {
                let opener = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
                if super::network_blocker::popup_blocked(&url.to_string(), &opener, browser.identifier()) { return 1; }
            }
            // App windows: a link opened in a new tab/window that leads out
            // of scope belongs in the browser. Scripted popups
            // (NEW_POPUP, e.g. sign-in windows) stay with the app.
            if let (Some(app), Some(url)) = (super::APP_IDENTITY.get(), target_url) {
                let url = url.to_string();
                let tabbed = target_disposition == WindowOpenDisposition::NEW_FOREGROUND_TAB
                    || target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB
                    || target_disposition == WindowOpenDisposition::NEW_WINDOW;
                if tabbed && super::app_leaves_scope(&app.scope, "", &url, user_gesture != 0, false) && super::open_in_browser(&url) {
                    return 1;
                }
            }
            if target_disposition == WindowOpenDisposition::NEW_POPUP {
                super::size_popup(_popup_features, _window_info);
                // White behind pages that set no background, as in tabs.
                if let Some(settings) = _settings { settings.background_color = 0xffff_ffff; }
            }
            else if let Some(settings) = _settings { settings.background_color = 0xffff_ffff; }
            let opener = _browser.map_or(-1, |b| b.identifier());
            if super::popup_becomes_tab(opener, target_url, target_disposition) { return 0; }
            super::open_popup_as_tab(opener, target_url, target_disposition)
        }
    }
}

wrap_permission_handler! {
    pub struct SitePermissions;
    impl PermissionHandler {
        fn on_request_media_access_permission(&self, browser: Option<&mut Browser>, _f: Option<&mut Frame>,
                        origin: Option<&CefString>, requested: u32, callback: Option<&mut MediaAccessCallback>) -> i32 {
            let Some(callback) = callback else { return 1; };
            let mic = MediaAccessPermissionTypes::DEVICE_AUDIO_CAPTURE.get_raw() as u32;
            let camera = MediaAccessPermissionTypes::DEVICE_VIDEO_CAPTURE.get_raw() as u32;
            // Screen sharing, asked every time: on Wayland the desktop's own picker follows (PipeWire);
            // on plain X11 Chromium shares the whole screen.
            let screen = MediaAccessPermissionTypes::DESKTOP_VIDEO_CAPTURE.get_raw() as u32;
            let sound = MediaAccessPermissionTypes::DESKTOP_AUDIO_CAPTURE.get_raw() as u32;
            let kind = match requested {
                only if only == mic => Some("microphone"),
                only if only == camera => Some("camera"),
                both if both == mic | camera => Some("camera and microphone"),
                only if only == screen => Some("screen"),
                both if both == screen | sound => Some("screen with sound"),
                _ => None,
            };
            let details = browser.zip(origin).zip(kind).and_then(|((browser, origin), kind)| {
                let origin = super::web_url(&origin.to_string())?.origin().ascii_serialization();
                (browser_origin(browser).as_ref() == Some(&origin)).then(|| (browser.identifier(), origin, kind))
            });
            let Some((tab, origin, kind)) = details else { callback.cancel(); return 1; };
            // CEF numbers only its own prompts; ours count down from the top.
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
            let id = NEXT.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            ask(tab, id, origin, kind, Answer::Media(callback.clone(), requested));
            1
        }
        fn on_show_permission_prompt(&self, browser: Option<&mut Browser>, id: u64, origin: Option<&CefString>,
                        requested: u32, callback: Option<&mut PermissionPromptCallback>) -> i32 {
            let Some(callback) = callback else { return 1; };
            let details = browser.zip(origin).and_then(|(browser, origin)| {
                let origin = super::web_url(&origin.to_string())?.origin().ascii_serialization();
                if browser_origin(browser).as_ref() != Some(&origin) { return None; }
                Some((browser.identifier(), origin, requested_kind(requested)?))
            });
            if let Some((tab, origin, kind)) = details {
                ask(tab, id, origin, kind, Answer::Prompt(callback.clone()));
            } else {
                callback.cont(PermissionRequestResult::DENY);
            }
            1
        }
        fn on_dismiss_permission_prompt(&self, browser: Option<&mut Browser>, id: u64, _result: PermissionRequestResult) {
            if let Some(browser) = browser {
                let tab = browser.identifier();
                take(tab, Some(id));
            }
        }
    }
}

pub fn downloads() -> Vec<Value> {
    DOWNLOADS.with_borrow(|items| { let mut all: Vec<_> = items.iter().collect(); all.sort_by_key(|(_, d)| std::cmp::Reverse(d.seq)); all }.into_iter().map(|(id, item)| {
        json!({"id": id, "name": item.name, "url": item.url, "state": item.state, "percent": item.percent,
            "isPdf": item.is_pdf, "hasPath": item.saved_path.as_ref().is_some_and(|p| p.exists()),
            "received": item.received, "total": item.total, "speed": item.speed, "reason": item.reason})
    }).collect())
}

pub fn open_download(id: u32, reveal_dir: bool) -> Option<()> {
    let path = DOWNLOADS.with_borrow(|items| items.get(&id)?.saved_path.clone())?;
    if !path.exists() { return None; }
    // A program, script or launcher would run, not open: show it in its folder instead.
    let target = if reveal_dir || runs_when_opened(&path) { path.parent()?.to_path_buf() } else { path };
    super::spawn_detached(crate::command("xdg-open").arg(&target)).then_some(())
}

fn runs_when_opened(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    const RUNS: [&str; 20] = ["desktop", "sh", "bash", "run", "bin", "appimage", "py", "pl", "jar", "exe", "msi", "bat", "cmd", "command",
        "com", "scr", "lnk", "vbs", "ps1", "jnlp"]; // the last six through Wine or Java
    path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        || path.extension().is_some_and(|ext| RUNS.iter().any(|r| ext.eq_ignore_ascii_case(r)))
}

pub fn clear_downloads() {
    DOWNLOADS.with_borrow_mut(|items| {
        items.retain(|_, item| !matches!(item.state, "complete" | "cancelled" | "failed"));
    });
    save_history();
}


fn read_varint(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    let mut shift = 0;
    loop {
        let byte = *bytes.get(*pos)?;
        *pos += 1;
        value |= u64::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 { return Some(value); }
        shift += 7;
        if shift >= 64 { return None; }
    }
}

#[derive(Clone, Copy)]
struct ProtoField<'a> { number: u64, value: &'a [u8] }

fn protobuf_fields(bytes: &[u8]) -> Option<Vec<ProtoField<'_>>> {
    let mut fields = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let tag = read_varint(bytes, &mut pos)?;
        let number = tag >> 3;
        let wire = u32::try_from(tag & 7).ok()?;
        match wire {
            0 => { read_varint(bytes, &mut pos)?; }
            1 => { pos = pos.checked_add(8)?; }
            2 => {
                let len = usize::try_from(read_varint(bytes, &mut pos)?).ok()?;
                let start = pos;
                pos = pos.checked_add(len)?;
                let value = bytes.get(start..pos)?;
                fields.push(ProtoField { number, value });
            }
            5 => { pos = pos.checked_add(4)?; }
            _ => return None,
        }
        if pos > bytes.len() { return None; }
    }
    Some(fields)
}

fn protobuf_field<'a>(bytes: &'a [u8], number: u64) -> Option<&'a [u8]> {
    protobuf_fields(bytes)?.into_iter().find(|field| field.number == number).map(|field| field.value)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = *chunk.get(1).unwrap_or(&0);
        let c = *chunk.get(2).unwrap_or(&0);
        out.push(ALPHABET[(a >> 2) as usize] as char);
        out.push(ALPHABET[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(((b & 15) << 2) | (c >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[(c & 63) as usize] as char } else { '=' });
    }
    out
}

fn openssl(args: &[std::ffi::OsString]) -> Option<std::process::Output> {
    crate::command("openssl").args(args).stdin(std::process::Stdio::null()).output().ok()
}

fn extension_id_from_crx_id(crx_id: &[u8]) -> Option<String> {
    if crx_id.len() != 16 { return None; }
    let mut id = String::with_capacity(32);
    for byte in crx_id {
        id.push(char::from(b'a' + (byte >> 4)));
        id.push(char::from(b'a' + (byte & 15)));
    }
    Some(id)
}

pub fn crx3_extension_id(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 12 || &bytes[0..4] != b"Cr24" || bytes[4..8] != 3u32.to_le_bytes() { return None; }
    let header_len = usize::try_from(u32::from_le_bytes(bytes[8..12].try_into().ok()?)).ok()?;
    let header = bytes.get(12..12usize.checked_add(header_len)?)?;
    let signed_header_data = protobuf_field(header, 10000)?;
    extension_id_from_crx_id(protobuf_field(signed_header_data, 1)?)
}

fn verify_crx3(bytes: &[u8], temp_root: &std::path::Path, tag: &str) -> Option<String> {
    if bytes.len() < 12 || &bytes[0..4] != b"Cr24" || bytes[4..8] != 3u32.to_le_bytes() { return None; }
    let header_len = usize::try_from(u32::from_le_bytes(bytes[8..12].try_into().ok()?)).ok()?;
    let header_end = 12usize.checked_add(header_len)?;
    let header = bytes.get(12..header_end)?;
    let zip = bytes.get(header_end..)?;
    let fields = protobuf_fields(header)?;
    let signed_header_data = fields.iter().find(|field| field.number == 10000)?.value;
    let crx_id = protobuf_field(signed_header_data, 1)?;
    let _extension_id = extension_id_from_crx_id(crx_id)?;

    let mut signature_input = b"CRX3 SignedData\x00".to_vec();
    signature_input.extend_from_slice(&u32::try_from(signed_header_data.len()).ok()?.to_le_bytes());
    signature_input.extend_from_slice(signed_header_data);
    signature_input.extend_from_slice(zip);

    let temp = temp_root.join(format!(".browsella-verify-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&temp).ok()?;
    let result = (|| -> Option<String> {
        let key_der = temp.join("key.der");
        let key_pem = temp.join("key.pem");
        let signature_path = temp.join("signature");
        let input_path = temp.join("input");
        for proof in fields.iter().filter(|field| matches!(field.number, 2 | 3)) {
            let proof_fields = protobuf_fields(proof.value)?;
            let public_key = proof_fields.iter().find(|field| field.number == 1)?.value;
            let signature = proof_fields.iter().find(|field| field.number == 2)?.value;
            if public_key.is_empty() || signature.is_empty() { continue; }

            // `crx_id` must identify the signing public key, not just any key
            // attached to the package. The signature then proves possession of
            // the corresponding private key. Obtaining the CRX from Google's
            // verified store URL supplies publisher provenance.
            std::fs::write(&key_der, public_key).ok()?;
            let digest = openssl(&["dgst".into(), "-sha256".into(), "-binary".into(), key_der.clone().into_os_string()])?;
            if !digest.status.success() || digest.stdout.get(0..16) != Some(crx_id) { continue; }
            let pem = format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", base64(public_key));
            std::fs::write(&key_pem, pem).ok()?;
            std::fs::write(&signature_path, signature).ok()?;
            std::fs::write(&input_path, &signature_input).ok()?;
            let args = vec!["dgst".into(), "-sha256".into(), "-verify".into(), key_pem.clone().into_os_string(),
                "-signature".into(), signature_path.clone().into_os_string(), input_path.clone().into_os_string()];
            if openssl(&args).is_some_and(|output| output.status.success()) { return Some(base64(public_key)); }
        }
        None
    })();
    let _ = std::fs::remove_dir_all(&temp);
    result
}

pub fn unpack_crx(crx_path: &std::path::Path, ext_dir: &std::path::Path) -> Option<PathBuf> {
    let bytes = std::fs::read(crx_path).ok()?;
    let is_crx3 = bytes.len() >= 12 && &bytes[0..4] == b"Cr24" && bytes[4..8] == 3u32.to_le_bytes();
    // Only signed CRX3 (what Chrome accepts); a zip renamed .crx is refused.
    if !is_crx3 { return None; }
    let tag = crx_path.file_stem()?.to_string_lossy();
    let verified_key = Some(verify_crx3(&bytes, ext_dir, &tag)?);
    let zip_start = if bytes.len() >= 12 && &bytes[0..4] == b"Cr24" {
        let header_len = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
        let offset = 12 + header_len;
        if offset < bytes.len() && bytes[offset..].starts_with(b"PK\x03\x04") {
            offset
        } else {
            bytes.windows(4).position(|w| w == b"PK\x03\x04")?
        }
    } else {
        bytes.windows(4).position(|w| w == b"PK\x03\x04")?
    };
    let stem = crx_path.file_stem()?.to_string_lossy().into_owned();
    let dest = collision_path(ext_dir, &stem, |_| false);
    std::fs::create_dir_all(&dest).ok()?;
    let zip_path = crx_path.with_extension("zip");
    std::fs::write(&zip_path, &bytes[zip_start..]).ok()?;
    let status = crate::command("unzip")
        .arg("-q").arg("-o").arg(&zip_path).arg("-d").arg(&dest)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status().ok();
    let _ = std::fs::remove_file(&zip_path);
    let _ = std::fs::remove_file(crx_path);
    let installed = (|| {
        let path = dest.join("manifest.json");
        if !status.is_some_and(|s| s.success()) || !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        if let Some(key) = verified_key {
            // An unpacked install otherwise derives its identity from the
            // local path, breaking store ID based integrations.
            let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
            manifest.as_object_mut()?.insert("key".into(), key.into());
            std::fs::write(path, serde_json::to_vec_pretty(&manifest).ok()?).ok()?;
        }
        dest.canonicalize().ok()
    })();
    if installed.is_none() { let _ = std::fs::remove_dir_all(&dest); }
    installed
}

/// Types one saved login into the page, once the user picked it in Browsella's
/// own card. The origin is checked again in the page: it may have navigated.
pub fn fill_login(frame: &Frame, login: &super::session::StoredPassword) -> Option<()> {
    let script = format!(r#"(()=>{{
const login={};if(location.origin!==login[0])return;const origin=login[0],name=login[1],secret=login[2];
const open=e=>e.getClientRects().length&&!e.disabled&&!e.readOnly;
const pass=[...document.querySelectorAll('input[type=password]')].find(open);
const texts=[...((pass&&pass.form)||document).querySelectorAll('input:not([type]),input[type=text],input[type=email],input[type=tel]')].filter(open);
const user=texts.find(e=>/username|email/.test(e.autocomplete))
 ||(pass?texts.filter(e=>pass.compareDocumentPosition(e)&2).pop():texts.find(e=>e.type==='email'));
const set=(e,v)=>{{if(!e)return;Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,v);
for(const type of ['input','change'])e.dispatchEvent(new Event(type,{{bubbles:true}}))}};
set(user,name);set(pass,secret);(pass||user)?.focus()}})()"#,
        serde_json::to_string(&(&login.origin, &login.username, &login.password)).ok()?);
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
    Some(())
}

pub fn pause_download(id: u32, pause: bool) -> Option<()> {
    let controls = DOWNLOADS.with_borrow(|items| {
        let item = items.get(&id)?;
        if item.start.is_some() || !matches!(item.state, "downloading" | "paused") { return None; }
        item.controls.clone()
    })?;
    if pause { controls.pause(); } else { controls.resume(); }
    Some(())
}

/// Downloads that closing Browsella would cancel.
pub fn running_downloads() -> usize {
    DOWNLOADS.with_borrow(|items| items.values().filter(|item| matches!(item.state, "saving" | "downloading" | "paused")).count())
}

pub fn resolve_download(id: u32, allow: bool) -> Option<()> {
    let action = DOWNLOADS.with_borrow_mut(|items| {
        let item = items.get_mut(&id)?;
        if let Some(start) = item.start.take() {
            item.state = if allow { "saving" } else { "cancelled" };
            // A denied download also cancels through its update callback if
            // CEF already reported one (Chrome style starts it early).
            Some((Some(start), if allow { None } else { item.controls.take() }, item.name.clone()))
        } else if !allow && matches!(item.state, "downloading" | "paused") {
            item.state = "cancelling";
            Some((None, item.controls.take(), String::new()))
        } else { None }
    })?;
    let (start, controls, name) = action;
    if let Some(start) = start {
        if allow {
            if let Some(dir) = default_dir() {
                let target = collision_path(&dir, &sanitize_name(&name), |_| false);
                let path = target.to_string_lossy().into_owned();
                start.cont(Some(&CefString::from(path.as_str())), 0);
            } else {
                start.cont(None, 1);
            }
        } else {
            // Denied: destroying the callback unexecuted cancels the download
            // (cef_download_handler_capi.h). cont(None, 0) would save it to
            // the default directory instead.
            drop(start);
        }
    }
    if let Some(controls) = controls { controls.cancel(); }
    Some(())
}

wrap_download_handler! {
    pub struct ContentDownloads;
    impl DownloadHandler {
        fn can_download(&self, _b: Option<&mut Browser>, url: Option<&CefString>, _method: Option<&CefString>) -> i32 {
            url.is_some_and(|url| downloadable(&url.to_string())) as i32
        }
        fn on_before_download(&self, _b: Option<&mut Browser>, item: Option<&mut DownloadItem>,
                        name: Option<&CefString>, callback: Option<&mut BeforeDownloadCallback>) -> i32 {
            if let (Some(item), Some(callback)) = (item, callback) {
                let url = CefString::from(&item.url()).to_string();
                if !downloadable(&url) { return 1; }
                // "Save image as": the file picker asks where.
                let ask = SAVE_AS.with_borrow_mut(|wanted| if wanted.as_deref() == Some(url.as_str()) { wanted.take() } else { None }).is_some() || ask_where();
                let mut resumed = false;
                DOWNLOADS.with_borrow_mut(|items| {
                    if let Some(path) = items.get(&item.id()).and_then(|record| record.target.as_ref()) {
                        callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0);
                        resumed = true;
                        return;
                    }
                    if items.len() >= 64 {
                        if let Some(id) = items.iter().filter(|(_, item)| matches!(item.state, "complete" | "cancelled" | "failed")).min_by_key(|(_, item)| item.seq).map(|(id, _)| *id) {
                            items.remove(&id);
                        } else { return; }
                    }
                    let first = CefString::from(&item.original_url()).to_string();
                    let given = NAMED.with_borrow_mut(|all| all.iter().rposition(|(of, _)| *of == first || *of == url).map(|at| all.remove(at).1));
                    let name: String = sanitize_name(&given.or_else(|| name.map(CefString::to_string)).unwrap_or_default());
                    let mime = CefString::from(&item.mime_type()).to_string();
                    let is_pdf = mime.eq_ignore_ascii_case("application/pdf")
                        || name.to_ascii_lowercase().ends_with(".pdf");
                    // Save straight to the downloads folder (no confirm step);
                    // the Downloads card opens to show progress. A page's .crx is
                    // only a file: extensions install from the store alone.
                    let target = default_dir().map(|dir| collision_path(&dir, &name,
                        // Kept for a download that may still resume.
                        |path| items.values().any(|record| !matches!(record.state, "complete" | "cancelled") && record.target.as_deref() == Some(path))));
                    items.insert(item.id(), Download { name, url: kept_url(url), state: "saving", percent: 0,
                        is_pdf, saved_path: None, target: target.clone().filter(|_| !ask), start: None, controls: None, received: 0, total: item.total_bytes(), speed: 0, reason: None,
                        seq: SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) });
                    match target {
                        Some(path) => callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), ask as i32),
                        None => callback.cont(None, 1),
                    }
                });
                if !ask && !resumed { super::defer(super::Pending::ShowDownloads); }
            }
            1
        }
        fn on_download_updated(&self, _b: Option<&mut Browser>, item: Option<&mut DownloadItem>,
                               callback: Option<&mut DownloadItemCallback>) {
            if let Some(item) = item {
                super::changed();
                let finished = DOWNLOADS.with_borrow_mut(|items| {
                    let record = items.get_mut(&item.id())?;
                    if record.start.is_some() { return None; }
                    let was = record.state;
                    {
                        let full = CefString::from(&item.full_path()).to_string();
                        if !full.is_empty() {
                            let path = PathBuf::from(full);
                            // As saved: "report (1).pdf", or what the file picker was given.
                            if let Some(name) = path.file_name() { record.name = name.to_string_lossy().into_owned(); }
                            record.target = Some(path);
                        }
                        record.percent = item.percent_complete();
                        record.received = item.received_bytes();
                        record.total = item.total_bytes();
                        record.speed = item.current_speed().max(0);
                        record.state = if item.is_complete() != 0 { "complete" }
                            else if item.is_canceled() != 0 { "cancelled" }
                            else if item.is_interrupted() != 0 { "failed" }
                            else if item.is_paused() != 0 { "paused" }
                            else { "downloading" };
                        if record.state == "complete" && record.saved_path.is_none() {
                            let full = CefString::from(&item.full_path()).to_string();
                            // Chromium drops a .crx that isn't from the store: no file, not "complete".
                            if std::path::Path::new(&full).exists() { record.saved_path = Some(PathBuf::from(full)); } else { record.state = "failed"; }
                        }
                        record.controls = if matches!(record.state, "downloading" | "paused") { callback.cloned() } else { None };
                        if record.state == "failed" && record.reason.is_none() {
                            record.reason = Some(reason_text(*item.interrupt_reason().as_ref() as i32));
                        }
                        if record.state != "downloading" { record.speed = 0; }
                    }
                    Some(was != record.state && matches!(record.state, "complete" | "cancelled" | "failed"))
                });
                if finished == Some(true) { save_history(); }
            }
        }
    }
}

/// browser id -> (failed url, error code debug, error text) for the error
/// page. Process-global (not thread-local): the scheme handler factory runs
/// on CEF's IO thread while load errors arrive on the UI thread.
static ERROR_INFO: Mutex<std::collections::BTreeMap<i32, (String, String, String)>> = Mutex::new(std::collections::BTreeMap::new());

pub fn record_error(browser_id: i32, url: String, code: String, text: String) {
    if let Ok(mut info) = ERROR_INFO.lock() { info.insert(browser_id, (url, code, text)); }
}

pub fn clear_error(browser_id: i32) {
    if let Ok(mut info) = ERROR_INFO.lock() { info.remove(&browser_id); }
}

pub fn failed_url(browser_id: i32) -> Option<String> {
    ERROR_INFO.lock().ok()?.get(&browser_id).map(|(url, _, _)| url.clone())
}

pub fn owns_error(browser_id: i32) -> bool {
    ERROR_INFO.lock().is_ok_and(|info| info.contains_key(&browser_id))
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&#39;")
}

fn human_error(code: &str, text: &str) -> String {
    let haystack = format!("{code} {text}");
    for (needle, message) in [
        ("ERR_NAME_NOT_RESOLVED", "That server could not be found. Check the address and your connection."),
        ("ERR_CONNECTION_REFUSED", "The server refused the connection."),
        ("ERR_INTERNET_DISCONNECTED", "You appear to be offline."),
        ("ERR_CONNECTION_RESET", "The server closed the connection unexpectedly."),
        ("ERR_CONNECTION_UNREACHABLE", "The server could not be reached."),
        ("ERR_ADDRESS_UNREACHABLE", "The server could not be reached."),
        ("ERR_FILE_NOT_FOUND", "That file could not be found."),
        ("ERR_INVALID_URL", "That address isn't valid."),
        ("ERR_BLOCKED_BY_CLIENT", "This was blocked by Browsella's content blocker."),
        ("TIMED_OUT", "The server took too long to respond."),
        ("ERR_TIMED_OUT", "The server took too long to respond."),
        ("ERR_TOO_MANY_REDIRECTS", "The site redirected too many times."),
        ("ERR_CERT_DATE", "The site's certificate has run out, or this computer's clock is wrong. Browsella sent nothing to it."),
        ("ERR_CERT", "The site could not prove it is the real one: it may be set up wrongly, or someone may be in between. Browsella sent nothing to it."),
        ("ERR_SSL", "The connection could not be established securely."),
        ("ERR_HTTP_RESPONSE_CODE_FAILURE", "The site answered with an error and no page. Try again in a moment."),
        ("ERR_EMPTY_RESPONSE", "The server closed the connection without responding."),
        ("ERR_UNSAFE_PORT", "That address uses a port web browsers are not allowed to open."),
    ] {
        if haystack.contains(needle) { return message.to_string(); }
    }
    if text.trim().is_empty() { "This page could not be loaded.".to_string() } else { text.trim().to_string() }
}

/// Themed error document written into the failed frame in place of CEF's
/// stock error page. Writing in place (instead of navigating) keeps the
/// failed URL as the history entry, so Back/Forward behave normally.
pub fn error_html(browser_id: i32) -> Option<String> {
    let (failed_url, code, text) = ERROR_INFO.lock().ok()?.get(&browser_id).cloned()?;
    let theme = match super::START_THEME.load(std::sync::atomic::Ordering::Relaxed) {
        1 => "sepia", 2 => "gray", 3 => "night", 4 => "midnight", _ => "light",
    };
    let message = escape_html(&human_error(&code, &text));
    // A warning, not an outage.
    let title = if code.contains("ERR_CERT") { "This connection isn't private" } else { "Page didn't load" };
    let code_display = code.trim_start_matches("Errorcode(").trim_end_matches(')').to_string();
    let host = escape_html(super::web_url(&failed_url)
        .and_then(|url| url.host_str().map(str::to_string)).as_deref().unwrap_or(&failed_url));
    let retry = serde_json::to_string(&failed_url).unwrap_or_else(|_| "\"\"".to_string());
    let code_html = if code_display.trim().is_empty() { String::new() }
        else { format!("<p class=\"code\">{}</p>", escape_html(&code_display)) };
    // Retrying a port the browser refuses to open can never work.
    let retry_button = if code.contains("ERR_UNSAFE_PORT") { "" }
        else { r#"<button type="button" class="primary" id="retry">Try again</button>"# };
    let html = format!(r##"<!doctype html>
<html lang="en" data-theme="{theme}">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
  :root {{ --bg: linear-gradient(135deg,#ccd9e9,#f6f8fc 58%,#cad9e9); --fg:#172433; --card:rgba(255,255,255,.72); --edge:rgba(23,36,51,.12); --accent:#1b61b7; --on-accent:#fff; }}
  html[data-theme="sepia"] {{ --bg: linear-gradient(135deg,#e6dcc4,#f4eedd 58%,#e6dcc4); --fg:#3a3027; --card:rgba(251,246,234,.78); --edge:rgba(58,48,39,.16); --accent:#a5502b; }}
  html[data-theme="gray"] {{ --bg: linear-gradient(135deg,#d7dde2,#eef1f4 58%,#d7dde2); --fg:#1d2329; --card:rgba(244,247,249,.78); --edge:rgba(29,35,41,.14); --accent:#24414f; }}
  html[data-theme="night"] {{ color-scheme:dark; --bg: linear-gradient(135deg,#1a1a20,#23232a 58%,#1a1a20); --fg:#d8d8da; --card:rgba(48,48,58,.95); --edge:rgba(216,216,218,.30); --accent:#a9a3f5; --on-accent:#171822; }}
  html[data-theme="midnight"] {{ color-scheme:dark; --bg: radial-gradient(80% 70% at 50% 0%, #232a3d, #0d1019 70%); --fg:#e4e9f4; --card:rgba(21,27,43,.94); --edge:rgba(190,210,255,.20); --accent:#8fb8ff; --on-accent:#0b0f1a; }}
  html[data-theme="midnight"] main {{ box-shadow:0 18px 44px rgba(0,0,0,.55),0 2px 8px rgba(0,0,0,.35); }}
  html[data-theme="midnight"] .icon {{ background:color-mix(in srgb,var(--accent) 24%,transparent); box-shadow:inset 0 0 0 1px color-mix(in srgb,var(--accent) 38%,transparent); }}
  html[data-theme="midnight"] button:not(.primary) {{ border-color:color-mix(in srgb,var(--fg) 42%,transparent); background:color-mix(in srgb,var(--fg) 10%,transparent); }}
  html[data-theme="midnight"] button:not(.primary):hover {{ background:color-mix(in srgb,var(--fg) 20%,transparent); }}
  html[data-theme="night"] main {{ box-shadow:0 18px 44px rgba(0,0,0,.48),0 2px 8px rgba(0,0,0,.30); }}
  html[data-theme="night"] .icon {{ background:color-mix(in srgb,var(--accent) 24%,transparent); box-shadow:inset 0 0 0 1px color-mix(in srgb,var(--accent) 38%,transparent); }}
  html[data-theme="night"] button:not(.primary) {{ border-color:color-mix(in srgb,var(--fg) 42%,transparent); background:color-mix(in srgb,var(--fg) 10%,transparent); }}
  html[data-theme="night"] button:not(.primary):hover {{ background:color-mix(in srgb,var(--fg) 20%,transparent); }}
  * {{ box-sizing: border-box; }}
  body {{ margin:0; min-height:100vh; display:flex; align-items:center; justify-content:center; padding:32px 24px;
    background:var(--bg); color:var(--fg); font:15px system-ui, sans-serif; }}
  main {{ max-width:520px; width:100%; text-align:center; padding:30px 28px; border-radius:18px;
    background:var(--card); border:1px solid var(--edge); box-shadow:0 8px 28px rgba(0,0,0,.14); }}
  .icon {{ width:44px; height:44px; margin:0 auto 14px; border-radius:50%;
    background:color-mix(in srgb,var(--accent) 16%,transparent); display:grid; place-items:center; color:var(--accent); }}
  h1 {{ font-size:26px; letter-spacing:-.02em; margin:0 0 8px; }}
  .host {{ font-size:14px; font-weight:500; color:color-mix(in srgb,var(--fg) 72%,transparent); margin:0 0 6px; overflow-wrap:anywhere; }}
  p {{ margin:0 0 10px; line-height:1.55; }}
  .msg {{ opacity:1; max-width:44ch; margin-left:auto; margin-right:auto; text-wrap:balance; }}
  .code {{ font-size:13px; font-family:ui-monospace,monospace; opacity:.85; margin:14px 0 10px; overflow-wrap:anywhere; }}
  .actions {{ display:flex; gap:10px; justify-content:center; margin-top:18px; flex-wrap:wrap; }}
  button {{ font:inherit; font-size:14px; min-height:44px; padding:10px 22px; border-radius:999px; cursor:pointer;
    border:1px solid color-mix(in srgb,var(--fg) 30%,transparent); background:color-mix(in srgb,var(--fg) 8%,transparent); color:inherit; }}
  button:hover {{ background:color-mix(in srgb,var(--fg) 16%,transparent); }}
  button.primary {{ background:var(--accent); border-color:transparent; color:var(--on-accent,#fff); }}
  button.primary:hover {{ background:var(--accent); filter:brightness(1.08); }}
  button:active {{ transform:translateY(1px); }}
  button:disabled {{ opacity:.6; cursor:default; transform:none; }}
  button:focus-visible {{ outline:2px solid var(--accent); outline-offset:2px; }}
</style></head>
<body><main>
  <div class="icon" aria-hidden="true"><svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3 L22 20 H2 Z"/><line x1="12" y1="10" x2="12" y2="14"/><circle cx="12" cy="17" r="1.3" fill="currentColor"/></svg></div>
  <h1>{title}</h1>
  <p class="host">{host}</p>
  <p class="msg">{message}</p>
  {code_html}
  <div class="actions">
    {retry_button}
    <button type="button" id="back">Go back</button>
  </div>
</main>
<script>
  var failedUrl = {retry};
  var retry = document.getElementById('retry'), back = document.getElementById('back');
  // Replace, so a retry adds no history entry.
  if (retry) retry.addEventListener('click', function() {{ if (failedUrl) location.replace(failedUrl); }});
  back.addEventListener('click', function() {{ history.back(); }});
  back.disabled = history.length < 2;
  (retry || back).focus();
</script>
</body></html>"##);
    Some(html)
}

wrap_load_handler! {
    pub struct ContentLoad;
    impl LoadHandler {
        fn on_load_start(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
                        _transition_type: TransitionType) {
            if let Some(frame) = frame.as_deref() { super::network_blocker::profile_cosmetic(frame); }
            if frame.as_ref().is_some_and(|f| f.is_main() != 0) {
                if let Some(browser) = browser {
                    super::url_arrived(browser.identifier());
                    super::clear_load_failed(browser.identifier());
                    super::pip::page_gone(browser.identifier());
                    clear_crashed(browser.identifier());
                    let start = frame.as_ref().is_some_and(|f| CefString::from(&f.url()).to_string().starts_with(super::START));
                    super::defer(super::Pending::PageBase(browser.identifier(), start));
                    super::clear_favicon(browser.identifier());
                    clear_error(browser.identifier());
                    if frame.as_ref().is_some_and(|f| CefString::from(&f.url()).to_string() != "about:blank") { answered(browser.identifier()); super::asks::page_arrived(browser.identifier()); }
                    forget(browser.identifier()); // the page that asked is gone, even when the next is on the same site
                    if super::reader_view::open_tab() == Some(browser.identifier()) {
                        super::reader_view::close();
                    }
                }
            }
        }
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            let Some(browser) = browser else { return };
            let Some(frame) = frame else { return };
            if frame.is_main() == 0 { return; }
            super::defer(super::Pending::PageBase(browser.identifier(), CefString::from(&frame.url()).to_string().starts_with(super::START)));
            if CefString::from(&frame.url()).to_string().starts_with(super::START) { super::report_drawn(frame); }
            super::record_visit(browser);
            super::page_traits::probe(browser);
            super::schedule_page_corners(browser.identifier());
            // Probe <origin>/favicon.ico off-thread (CEF reports empty icon
            // URL lists here); sites with only a custom <link> icon are missed.
            let page_url = CefString::from(&frame.url()).to_string();
            // Text documents (text/plain, JSON) follow the dark preference
            // with light text over the tab's white surface: give them the
            // scheme's own canvas colour.
            frame.execute_java_script(Some(&"if(!/html|xml/.test(document.contentType)&&document.body&&document.body.firstElementChild&&document.body.firstElementChild.tagName==='PRE')document.documentElement.style.background='Canvas'".into()), None, 0);
            // A theme command can arrive while the start document is loading.
            if page_url.starts_with(super::START) {
                super::apply_start_theme(frame);
                if let Some(host) = browser.host() { super::apply_start_zoom(frame, host.zoom_level()); }
                post_task(ThreadId::UI, Some(&mut super::OpenStartupLink::new(false)));
            }
            // Per-origin zoom (persisted from SetZoom; private windows excluded).
            if let Some(origin) = super::web_url(&page_url).map(|u| u.origin().ascii_serialization()) {
                let zoom = super::peek(|slot| slot.as_ref().and_then(|sh| sh.zoom_by_origin.get(&origin).copied()));
                if let Some(pct) = zoom {
                    if let Some(host) = browser.host() {
                        host.set_zoom_level((f64::from(pct) / 100.0).log(1.2));
                    }
                }
            }
            if let Some(origin) = super::web_url(&page_url).map(|u| u.origin().ascii_serialization()) {
                let tab = browser.identifier();
                // Probe only for hosts we have never fetched (the per-tab
                // favicon is cleared on load_start, so without this gate
                // every navigation forked a curl process).
                let cached = super::web_url(&page_url)
                    .and_then(|u| u.host_str().and_then(|h| super::HOST_FAVICONS.lock().ok().and_then(|m| m.get(h).cloned())));
                // A known host still needs its icon on this tab (it was cleared at load start).
                if let Some(data_url) = cached.as_ref().filter(|_| super::favicon_for(tab).is_none()) {
                    post_task(ThreadId::UI, Some(&mut super::FaviconArrived::new(tab, data_url.clone())));
                }
                if cached.is_none() && super::favicon_for(tab).is_none() && !super::network_blocker::page_blocked(&page_url) {
                    // Through Chromium as a favicon (no cookies), with the browser's own proxy, fingerprint and
                    // private session. A curl of its own went around all three, as a user agent that read as a bot.
                    if let Some(host) = browser.host() {
                        let url = format!("{origin}/favicon.ico");
                        host.download_image(Some(&url.as_str().into()), 1, 64, 0, Some(&mut super::FaviconFetched::new(tab)));
                    }
                }
            }
        }
        fn on_load_error(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
                        error_code: Errorcode, error_text: Option<&CefString>, failed_url: Option<&CefString>) {
            if !frame.as_ref().is_some_and(|f| f.is_main() != 0) { return; }
            let Some(browser) = browser else { return };
            let id = browser.identifier();
            super::mark_load_failed(id);
            let failed = failed_url.map(|u| u.to_string()).unwrap_or_default();
            // Stopped loads (ERR_ABORTED) stay on the stock page; everything
            // else gets our themed document written into the failed frame
            // (no extra history entry, so Back leaves the failed URL behind
            // instead of looping through it).
            let code = format!("{error_code:?}");
            if failed.is_empty() || code.contains("ERR_ABORTED") {
                return;
            }
            let text = error_text.map(|t| t.to_string()).unwrap_or_default();
            record_error(id, failed.clone(), code, text);
            super::url_arrived(id);
            super::popup_went_to(id, &failed); // CEF reports no address change for an error page
            if let (Some(frame), Some(html)) = (frame, error_html(id)) {
                let encoded = serde_json::to_string(&html).unwrap_or_else(|_| "\"\"".to_string());
                // No document.open(): the first tab's certificate warning refuses the write, and must not be blanked first.
                let script = format!("document.write({encoded});document.close();");
                let origin = CefString::from(failed.as_str());
                frame.execute_java_script(Some(&CefString::from(script.as_str())), Some(&origin), 0);
                if error_code.get_raw() as i32 <= -200 && error_code.get_raw() as i32 > -300 { replace_warning(browser); }
            }
        }
    }
}

thread_local! {
    /// (browser, message id) of a frame-tree question, and the observers that hear the answers.
    static WARNING_FRAMES: RefCell<std::collections::BTreeSet<(i32, i32)>> = const { RefCell::new(std::collections::BTreeSet::new()) };
    static WARNING_OBSERVERS: RefCell<BTreeMap<i32, Registration>> = const { RefCell::new(BTreeMap::new()) };
}

/// Chromium's certificate warning refuses `document.write` (it requires trusted HTML),
/// so there our error page goes in through the DevTools call, which wants the frame's id first.
fn replace_warning(browser: &Browser) {
    let Some(host) = browser.host() else { return };
    let id = browser.identifier();
    if !WARNING_OBSERVERS.with_borrow(|all| all.contains_key(&id)) {
        if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut WarningObserver::new())) {
            WARNING_OBSERVERS.with_borrow_mut(|all| { all.insert(id, registration); });
        }
    }
    let message = host.execute_dev_tools_method(0, Some(&"Page.getFrameTree".into()), None);
    if message != 0 { WARNING_FRAMES.with_borrow_mut(|all| { all.insert((id, message)); }); }
}

wrap_dev_tools_message_observer! {
    struct WarningObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            let id = browser.identifier();
            if !WARNING_FRAMES.with_borrow_mut(|all| all.remove(&(id, message_id))) || success == 0 { return; }
            let Some(tree) = result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok()) else { return };
            let frame = &tree["frameTree"]["frame"];
            // Only while the failed address is still what is there: never over a page that loaded meanwhile.
            let Some(failed) = failed_url(id) else { return };
            if frame["unreachableUrl"].as_str() != Some(failed.as_str()) { return; }
            let (Some(frame), Some(html), Some(host), Some(mut params)) =
                (frame["id"].as_str(), error_html(id), browser.host(), dictionary_value_create()) else { return };
            params.set_string(Some(&"frameId".into()), Some(&frame.into()));
            params.set_string(Some(&"html".into()), Some(&html.as_str().into()));
            host.execute_dev_tools_method(0, Some(&"Page.setDocumentContent".into()), Some(&mut params));
        }
    }
}

// Browsella's page context menu; every entry is run here.
const CTX_OPEN_TAB: i32 = sys::cef_menu_id_t::MENU_ID_USER_FIRST as i32;
const CTX_COPY_LINK: i32 = CTX_OPEN_TAB + 2;
const CTX_SAVE_IMAGE: i32 = CTX_OPEN_TAB + 3;
const CTX_INSPECT: i32 = CTX_OPEN_TAB + 4;
const CTX_COPY_IMAGE_LINK: i32 = CTX_OPEN_TAB + 5;
// CEF leaves its own ids disabled once the model is rebuilt.
const CTX_RELOAD: i32 = CTX_OPEN_TAB + 6;
const CTX_VIEW_SOURCE: i32 = CTX_OPEN_TAB + 7;
// The Chrome-style first tab does not know CEF's MENU_ID_* ids either.
const CTX_BACK: i32 = CTX_OPEN_TAB + 8;
const CTX_FORWARD: i32 = CTX_OPEN_TAB + 9;
const CTX_CUT: i32 = CTX_OPEN_TAB + 10;
const CTX_COPY: i32 = CTX_OPEN_TAB + 11;
const CTX_PASTE: i32 = CTX_OPEN_TAB + 12;
const CTX_PIP: i32 = CTX_OPEN_TAB + 13;
const CTX_SAVE_PAGE: i32 = CTX_OPEN_TAB + 14;
const CTX_SCREENSHOT: i32 = CTX_OPEN_TAB + 15;
/// Spelling: up to five suggestions, then Add to dictionary.
const CTX_SPELL: i32 = CTX_OPEN_TAB + 20;
const CTX_ADD_WORD: i32 = CTX_OPEN_TAB + 25;

fn http_url(url: &str) -> bool { url.starts_with("https://") || url.starts_with("http://") }

wrap_context_menu_handler! {
    pub struct PageMenu;
    impl ContextMenuHandler {
        fn on_before_context_menu(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
                                  params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            let (Some(params), Some(model)) = (params, model) else { return };
            model.clear();
            let item = |id: i32, label: &str| { model.add_item(id, Some(&label.into())); };
            let link = CefString::from(&params.link_url()).to_string();
            let image = CefString::from(&params.source_url()).to_string();
            let is_image = params.has_image_contents() != 0 && (http_url(&image) || image.starts_with("data:image/"));
            let edit = params.edit_state_flags().as_ref().0;
            let has_selection = !CefString::from(&params.selection_text()).to_string().is_empty();
            if http_url(&link) {
                item(CTX_OPEN_TAB, "Open link in new tab");
                item(CTX_COPY_LINK, "Copy link");
                model.add_separator();
            }
            if is_image {
                item(CTX_SAVE_IMAGE, "Save image as…");
                if http_url(&image) { item(CTX_COPY_IMAGE_LINK, "Copy image address"); }
                model.add_separator();
            }
            if params.media_type() == ContextMenuMediaType::VIDEO {
                item(CTX_PIP, "Picture in picture");
                model.add_separator();
            }
            let misspelled = CefString::from(&params.misspelled_word()).to_string();
            if params.is_editable() != 0 && !misspelled.is_empty() {
                let mut list = CefStringList::new();
                params.dictionary_suggestions(Some(&mut list));
                let suggestions: Vec<String> = list.into_iter().map(|s| s.to_string()).take(5).collect();
                for (n, word) in suggestions.iter().enumerate() { item(CTX_SPELL + n as i32, word); }
                if suggestions.is_empty() { item(CTX_SPELL, "No spelling suggestions"); model.set_enabled(CTX_SPELL, 0); }
                item(CTX_ADD_WORD, "Add to dictionary");
                model.add_separator();
            }
            if params.is_editable() != 0 {
                item(CTX_CUT, "Cut");
                item(CTX_COPY, "Copy");
                item(CTX_PASTE, "Paste");
                model.set_enabled(CTX_CUT, (edit & 4 != 0) as i32);
                model.set_enabled(CTX_COPY, (edit & 8 != 0) as i32);
                model.set_enabled(CTX_PASTE, (edit & 16 != 0) as i32);
                model.add_separator();
            } else if has_selection {
                item(CTX_COPY, "Copy");
                model.add_separator();
            }
            // An extension's pop-up has no history, address or source of its own to show.
            if browser.as_ref().is_some_and(|b| b.identifier() == super::asks::EXT_POPUP.load(std::sync::atomic::Ordering::Relaxed)) {
                item(CTX_INSPECT, "Inspect");
                return;
            }
            item(CTX_BACK, "Back");
            item(CTX_FORWARD, "Forward");
            item(CTX_RELOAD, "Reload");
            if let Some(b) = browser {
                model.set_enabled(CTX_BACK, b.can_go_back());
                model.set_enabled(CTX_FORWARD, b.can_go_forward());
            }
            model.add_separator();
            item(CTX_SAVE_PAGE, "Save page as…");
            item(CTX_SCREENSHOT, "Screenshot");
            item(CTX_VIEW_SOURCE, "View page source");
            item(CTX_INSPECT, "Inspect");
        }

        fn run_context_menu(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>, params: Option<&mut ContextMenuParams>,
                            model: Option<&mut MenuModel>, callback: Option<&mut RunContextMenuCallback>) -> i32 {
            super::asks::menu(browser, params, model, callback)
        }

        fn on_context_menu_command(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
                                   params: Option<&mut ContextMenuParams>, command_id: i32, _flags: EventFlags) -> i32 {
            let Some(params) = params else { return 0 };
            let link = CefString::from(&params.link_url()).to_string();
            let image = CefString::from(&params.source_url()).to_string();
            let opener = browser.as_ref().map_or(-1, |b| b.identifier());
            match command_id {
                CTX_OPEN_TAB => { super::open_popup_as_tab(opener, Some(&link.as_str().into()), WindowOpenDisposition::NEW_BACKGROUND_TAB); }
                CTX_COPY_LINK | CTX_COPY_IMAGE_LINK => {
                    let text = if command_id == CTX_COPY_LINK { link } else { image };
                    if let Some(frame) = frame { copy_text(frame, &text); }
                }
                CTX_BACK => { if let Some(b) = browser { b.go_back(); } }
                CTX_FORWARD => { if let Some(b) = browser { b.go_forward(); } }
                CTX_CUT => { if let Some(f) = frame { f.cut(); } }
                CTX_COPY => { if let Some(f) = frame { f.copy(); } }
                CTX_PASTE => { if let Some(f) = frame { f.paste(); } }
                CTX_RELOAD => { if let Some(b) = browser { super::asks::reload(b); } }
                CTX_PIP => { if let Some(b) = browser { super::pip::toggle(b); } }
                spell if (CTX_SPELL..CTX_SPELL + 5).contains(&spell) => {
                    let mut list = CefStringList::new();
                    params.dictionary_suggestions(Some(&mut list));
                    let word = list.into_iter().nth((spell - CTX_SPELL) as usize).map(|s| s.to_string());
                    if let (Some(word), Some(host)) = (word, browser.and_then(|b| b.host())) { host.replace_misspelling(Some(&word.as_str().into())); }
                }
                CTX_SAVE_PAGE | CTX_SCREENSHOT => if let Some(b) = browser {
                    let kind = if command_id == CTX_SAVE_PAGE { super::page_save::Kind::Page } else { super::page_save::Kind::Screenshot };
                    if let Some(dir) = super::peek(|slot| slot.as_ref()?.downloads_dir.clone()) { super::page_save::save(b, &dir, kind); }
                },
                CTX_ADD_WORD => {
                    let word = CefString::from(&params.misspelled_word()).to_string();
                    if let Some(host) = browser.and_then(|b| b.host()).filter(|_| !word.is_empty()) { host.add_word_to_dictionary(Some(&word.as_str().into())); }
                }
                // A tab beside the page, not the window Chromium would open for it.
                CTX_VIEW_SOURCE => if let Some(b) = browser {
                    let url = b.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
                    if super::web_url(&url).is_some() {
                        super::defer(super::Pending::OpenPopupTab { url: format!("view-source:{url}"), made: None, foreground: true, current: false, opener: b.identifier() });
                    }
                },
                CTX_SAVE_IMAGE => { if let Some(host) = browser.and_then(|b| b.host()) {
                    SAVE_AS.with_borrow_mut(|wanted| *wanted = Some(image.clone()));
                    host.start_download(Some(&image.as_str().into()));
                } }
                CTX_INSPECT => {
                    if let Some(b) = browser { super::devtools_dock::toggle(b, Some((params.xcoord(), params.ycoord()))); }
                }
                _ => return 0,
            }
            1
        }
    }
}

// shortcut: CEF has no clipboard API. Put the text in a hidden, closed-shadow
// textarea in the page, select it, and run the frame's Copy command; the page
// gets its focus back. Swap for a native clipboard call if CEF grows one.
fn copy_text(frame: &mut Frame, text: &str) {
    let Ok(quoted) = serde_json::to_string(text) else { return };
    let script = format!("(()=>{{const a=document.activeElement,h=document.createElement('div');\
h.style.cssText='all:initial;position:fixed;left:-9999px;top:0';const t=document.createElement('textarea');\
t.value={quoted};h.attachShadow({{mode:'closed'}}).append(t);document.documentElement.append(h);t.focus();t.select();\
setTimeout(()=>{{h.remove();if(a&&a.focus)a.focus()}},400)}})()");
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
    post_delayed_task(ThreadId::UI, Some(&mut FrameCopy::new(frame.clone())), 120);
}

wrap_task! {
    struct FrameCopy { frame: Frame }
    impl Task {
        fn execute(&self) { self.frame.copy(); }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn download_names_fit_the_disk() {
        let long = format!("{}.pdf", "文".repeat(200));
        let name = super::sanitize_name(&long);
        assert!(name.len() <= 240 && name.ends_with(".pdf"), "{}", name.len());
        assert_eq!(super::sanitize_name("a\nb/c.txt"), "a_b_c.txt");
        assert_eq!(super::sanitize_name(".."), "Download");
    }

    #[test]
    fn launchers_and_scripts_open_their_folder() {
        let dir = std::env::temp_dir().join(format!("browsella-runs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (doc, launcher) = (dir.join("notes.pdf"), dir.join("Game.DESKTOP"));
        std::fs::write(&doc, "x").unwrap();
        std::fs::write(&launcher, "x").unwrap();
        assert!(!super::runs_when_opened(&doc) && super::runs_when_opened(&launcher));
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&doc, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(super::runs_when_opened(&doc));
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn only_other_programs_links_are_offered() {
        for (url, scheme) in [("mailto:a@b.test", "mailto"), ("zoommtg://x/y", "zoommtg"), ("TEL:+1", "TEL")] { assert_eq!(external_scheme(url), Some(scheme)); }
        for url in ["https://a.test/", "HTTP://a.test", "javascript:alert(1)", "file:///etc", "--help:x", "-x:y", "/a:b", "a b:c", "nothing", "data:,x"] { assert_eq!(external_scheme(url), None, "{url}"); }
    }
}
