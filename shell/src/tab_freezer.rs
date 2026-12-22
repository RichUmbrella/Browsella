// SPDX-License-Identifier: GPL-3.0-or-later
//! Freezes background tabs after a delay using Chromium's own page lifecycle
//! state (`Page.setWebLifecycleState`, run in-process through CEF's DevTools
//! API, no debugging port). A frozen page runs no timers or tasks until it is
//! shown again. Tabs that play media or embed an autoplay player are skipped.
use cef::{rc::*, *};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, fs, path::PathBuf,
    sync::{OnceLock, atomic::{AtomicBool, AtomicU32, Ordering}}, time::{Duration, Instant}};

pub const CHOICES: [u32; 5] = [0, 5, 15, 30, 60];
const DEFAULT_MINUTES: u32 = 30;
static SETTINGS: OnceLock<PathBuf> = OnceLock::new();
static MINUTES: AtomicU32 = AtomicU32::new(DEFAULT_MINUTES);
/// Performance-saving mode: tabs freeze sooner and no hover pictures are taken; the interface drops its glass.
static SAVER: AtomicBool = AtomicBool::new(false);
const SAVER_MINUTES: u32 = 5;
/// Sites never frozen (a host covers its subdomains), one per line in `tab-freeze-exclusions`.
static EXCLUDED: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
// shortcut: cross-origin iframes are opaque to this probe, so any embed allowed
// to autoplay (YouTube, Spotify, ...) counts as possibly playing; upgrade if CEF
// exposes per-tab audible state.
// Text typed into a form counts too: a frozen tab can be discarded by the system under memory pressure.
const BUSY_PROBE: &str = "[...document.querySelectorAll('audio,video')].some(m => !m.paused && !m.ended) \
    || !!document.pictureInPictureElement || !!document.querySelector('iframe[allow*=\"autoplay\"]') \
    || [...document.querySelectorAll('input:not([type=hidden]),textarea')].some(e => \
        ['checkbox','radio'].includes(e.type) ? e.checked !== e.defaultChecked : e.value !== e.defaultValue)";

#[derive(Default)]
struct State {
    hidden_at: BTreeMap<i32, Instant>,
    frozen: BTreeSet<i32>,
    /// Outstanding busy probes as (browser id, DevTools message id); ids are per browser.
    probes: BTreeSet<(i32, i32)>,
    /// Idle by the probe, now asked for sound the page makes itself (Web Audio); `playing` has those that do.
    listening: BTreeMap<i32, i32>,
    playing: BTreeSet<i32>,
    observers: BTreeMap<i32, Registration>,
}

thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

pub fn configure(profile: PathBuf) {
    let saved = fs::read_to_string(profile.join("tab-freeze-minutes")).ok()
        .and_then(|text| text.trim().parse().ok()).filter(|m| CHOICES.contains(m));
    MINUTES.store(saved.unwrap_or(DEFAULT_MINUTES), Ordering::Relaxed);
    SAVER.store(profile.join("performance-saver").exists(), Ordering::Relaxed);
    if let Ok(text) = fs::read_to_string(profile.join("tab-freeze-exclusions")) {
        if let Ok(mut all) = EXCLUDED.lock() { all.extend(text.lines().filter_map(clean_host)); }
    }
    let _ = SETTINGS.set(profile);
}

pub fn minutes() -> u32 { MINUTES.load(Ordering::Relaxed) }

pub fn saver() -> bool { SAVER.load(Ordering::Relaxed) }

pub fn set_saver(on: bool) -> std::io::Result<()> {
    if let Some(file) = SETTINGS.get().map(|profile| profile.join("performance-saver")) {
        if on { fs::write(file, "")?; } else if file.exists() { fs::remove_file(file)?; }
    }
    SAVER.store(on, Ordering::Relaxed);
    Ok(())
}

/// The delay in force. "Never" is the user's own choice and stays never.
fn delay(minutes: u32, saver: bool) -> u32 { if saver { minutes.min(SAVER_MINUTES) } else { minutes } }

pub fn set_minutes(value: u32) -> std::io::Result<()> {
    if !CHOICES.contains(&value) { return Err(std::io::ErrorKind::InvalidInput.into()); }
    if let Some(profile) = SETTINGS.get() { fs::write(profile.join("tab-freeze-minutes"), value.to_string())?; }
    MINUTES.store(value, Ordering::Relaxed);
    Ok(())
}

/// A site's host as the exclusion list keeps it, or `None` for input that is not a plain host.
fn clean_host(text: &str) -> Option<String> {
    let text = text.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_ascii_lowercase();
    let host = text.strip_prefix("www.").unwrap_or(&text);
    (!host.is_empty() && host.len() <= 253 && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !host.starts_with('.') && !host.ends_with('.')).then(|| host.to_owned())
}

pub fn exclusions() -> Vec<String> { EXCLUDED.lock().map(|all| all.iter().cloned().collect()).unwrap_or_default() }

/// Adds or removes a never-freeze site; returns false for a name that is not a host.
pub fn set_excluded(site: &str, excluded: bool) -> bool {
    let Some(host) = clean_host(site) else { return false };
    let Ok(mut all) = EXCLUDED.lock() else { return false };
    if excluded { if all.len() >= 200 { return false; } all.insert(host); } else { all.remove(&host); }
    if let Some(profile) = SETTINGS.get() {
        let _ = super::vault::write_atomic(&profile.join("tab-freeze-exclusions"), all.iter().map(|h| format!("{h}\n")).collect::<String>().as_bytes());
    }
    true
}

fn excluded(host: &str) -> bool {
    EXCLUDED.lock().is_ok_and(|all| all.iter().any(|site| host == site || host.ends_with(&format!(".{site}"))))
}

pub fn is_frozen(id: i32) -> bool { STATE.with_borrow(|s| s.frozen.contains(&id)) }

/// The tab's view became visible: forget its hidden time and thaw it.
pub fn shown(browser: &Browser) {
    let id = browser.identifier();
    let thaw = STATE.with_borrow_mut(|s| { s.hidden_at.remove(&id); s.frozen.remove(&id) });
    if thaw { lifecycle(browser, "active"); }
}

pub fn hidden(id: i32) { STATE.with_borrow_mut(|s| { s.hidden_at.entry(id).or_insert_with(Instant::now); }); }

pub fn forget(id: i32) {
    STATE.with_borrow_mut(|s| {
        s.hidden_at.remove(&id); s.frozen.remove(&id); s.observers.remove(&id);
        s.probes.retain(|(b, _)| *b != id); s.listening.remove(&id); s.playing.remove(&id);
    });
}

/// Called periodically for every tab: starts a busy probe for a web tab that
/// has been hidden longer than the delay; the observer freezes it if idle.
pub fn consider(browser: &Browser, exempt: bool) {
    let minutes = delay(minutes(), saver());
    let id = browser.identifier();
    let due = STATE.with_borrow(|s| !s.frozen.contains(&id) && !s.probes.iter().any(|(b, _)| *b == id) && !s.listening.contains_key(&id)
        && s.hidden_at.get(&id).is_some_and(|t| t.elapsed() >= Duration::from_secs(minutes as u64 * 60)));
    if minutes == 0 || exempt || !due { return; }
    let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    if !url.starts_with("http://") && !url.starts_with("https://") { return; }
    if url::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_owned)).is_some_and(|h| excluded(&h)) { return; }
    let Some(host) = browser.host() else { return; };
    STATE.with_borrow_mut(|s| {
        if !s.observers.contains_key(&id) {
            if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut FreezeObserver::new())) {
                s.observers.insert(id, registration);
            }
        }
    });
    let Some(mut params) = dictionary_value_create() else { return; };
    params.set_string(Some(&"expression".into()), Some(&BUSY_PROBE.into()));
    params.set_bool(Some(&"returnByValue".into()), 1);
    let message = host.execute_dev_tools_method(0, Some(&"Runtime.evaluate".into()), Some(&mut params));
    if message != 0 { STATE.with_borrow_mut(|s| { s.probes.insert((id, message)); }); }
}

fn lifecycle(browser: &Browser, state: &str) {
    let (Some(host), Some(mut params)) = (browser.host(), dictionary_value_create()) else { return; };
    params.set_string(Some(&"state".into()), Some(&state.into()));
    host.execute_dev_tools_method(0, Some(&"Page.setWebLifecycleState".into()), Some(&mut params));
}

/// Whether a `WebAudio.contextCreated` event is about one that is running (offline ones only compute).
fn playing_context(params: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(params).is_ok_and(|v| {
        let is = |key: &str, value: &str| v.pointer(&format!("/context/{key}")).and_then(|v| v.as_str()) == Some(value);
        is("contextType", "realtime") && is("contextState", "running")
    })
}

/// Parses a `Runtime.evaluate` result; anything but a plain `false` counts as busy.
fn probe_idle(result: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(result).ok()
        .and_then(|v| v.pointer("/result/value").and_then(|v| v.as_bool())) == Some(false)
}

wrap_dev_tools_message_observer! {
    struct FreezeObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_event(&self, browser: Option<&mut Browser>, method: Option<&CefString>, params: Option<&[u8]>) {
            if !method.is_some_and(|m| m.to_string() == "WebAudio.contextCreated") || !params.is_some_and(playing_context) { return; }
            if let Some(browser) = browser { STATE.with_borrow_mut(|s| { s.playing.insert(browser.identifier()); }); }
        }

        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return; };
            let id = browser.identifier();
            if STATE.with_borrow_mut(|s| s.probes.remove(&(id, message_id))) {
                if success == 0 || !result.is_some_and(probe_idle) { return; }
                // Lists the page's audio contexts as events, then answers.
                let message = browser.host().map_or(0, |host| host.execute_dev_tools_method(0, Some(&"WebAudio.enable".into()), None));
                if message != 0 { STATE.with_borrow_mut(|s| { s.listening.insert(id, message); }); }
                return;
            }
            let asked = STATE.with_borrow(|s| s.listening.get(&id).copied());
            if asked != Some(message_id) { return; }
            if let Some(host) = browser.host() { host.execute_dev_tools_method(0, Some(&"WebAudio.disable".into()), None); }
            // Quiet, and still hidden (not shown meanwhile): freeze.
            let freeze = STATE.with_borrow_mut(|s| { s.listening.remove(&id); !s.playing.remove(&id) && s.hidden_at.contains_key(&id) });
            if success != 0 && freeze {
                STATE.with_borrow_mut(|s| { s.frozen.insert(id); });
                lifecycle(browser, "frozen");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_running_realtime_audio_keeps_a_tab_awake() {
        assert!(playing_context(br#"{"context":{"contextType":"realtime","contextState":"running"}}"#));
        assert!(!playing_context(br#"{"context":{"contextType":"realtime","contextState":"suspended"}}"#));
        assert!(!playing_context(br#"{"context":{"contextType":"offline","contextState":"running"}}"#));
        assert!(!playing_context(b"nonsense"));
    }

    #[test]
    fn probe_result_parsing_defaults_to_busy() {
        assert!(probe_idle(br#"{"result":{"type":"boolean","value":false}}"#));
        assert!(!probe_idle(br#"{"result":{"type":"boolean","value":true}}"#));
        assert!(!probe_idle(br#"{"exceptionDetails":{}}"#));
        assert!(!probe_idle(b"garbage"));
    }

    #[test]
    fn saver_shortens_the_delay_but_keeps_never() {
        assert_eq!((delay(60, true), delay(5, true), delay(0, true), delay(60, false)), (5, 5, 0, 60));
    }

    #[test]
    fn exclusions_take_hosts_and_cover_subdomains() {
        assert_eq!(clean_host(" https://www.Mail.example.com/ ").as_deref(), Some("mail.example.com"));
        assert_eq!(clean_host("example.com/path"), None);
        assert_eq!(clean_host("bad host"), None);
        assert!(set_excluded("example.com", true));
        assert!(excluded("example.com") && excluded("chat.example.com") && !excluded("notexample.com"));
        assert!(set_excluded("example.com", false) && !excluded("example.com"));
    }
}
