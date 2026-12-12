// SPDX-License-Identifier: GPL-3.0-or-later
//! Freezes background tabs after a delay using Chromium's own page lifecycle
//! state (`Page.setWebLifecycleState`, run in-process through CEF's DevTools
//! API, no debugging port). A frozen page runs no timers or tasks until it is
//! shown again. Tabs that play media or embed an autoplay player are skipped.
use cef::{rc::*, *};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, fs, path::PathBuf,
    sync::{OnceLock, atomic::{AtomicU32, Ordering}}, time::{Duration, Instant}};

pub const CHOICES: [u32; 5] = [0, 5, 15, 30, 60];
const DEFAULT_MINUTES: u32 = 30;
static SETTINGS: OnceLock<PathBuf> = OnceLock::new();
static MINUTES: AtomicU32 = AtomicU32::new(DEFAULT_MINUTES);
// shortcut: cross-origin iframes are opaque to this probe, so any embed allowed
// to autoplay (YouTube, Spotify, ...) counts as possibly playing; upgrade if CEF
// exposes per-tab audible state.
const BUSY_PROBE: &str = "[...document.querySelectorAll('audio,video')].some(m => !m.paused && !m.ended) \
    || !!document.pictureInPictureElement || !!document.querySelector('iframe[allow*=\"autoplay\"]')";

#[derive(Default)]
struct State {
    hidden_at: BTreeMap<i32, Instant>,
    frozen: BTreeSet<i32>,
    /// Outstanding busy probes as (browser id, DevTools message id); ids are per browser.
    probes: BTreeSet<(i32, i32)>,
    observers: BTreeMap<i32, Registration>,
}

thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

pub fn configure(profile: PathBuf) {
    let saved = fs::read_to_string(profile.join("tab-freeze-minutes")).ok()
        .and_then(|text| text.trim().parse().ok()).filter(|m| CHOICES.contains(m));
    MINUTES.store(saved.unwrap_or(DEFAULT_MINUTES), Ordering::Relaxed);
    let _ = SETTINGS.set(profile);
}

pub fn minutes() -> u32 { MINUTES.load(Ordering::Relaxed) }

pub fn set_minutes(value: u32) -> std::io::Result<()> {
    if !CHOICES.contains(&value) { return Err(std::io::ErrorKind::InvalidInput.into()); }
    if let Some(profile) = SETTINGS.get() { fs::write(profile.join("tab-freeze-minutes"), value.to_string())?; }
    MINUTES.store(value, Ordering::Relaxed);
    Ok(())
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
        s.probes.retain(|(b, _)| *b != id);
    });
}

/// Called periodically for every tab: starts a busy probe for a web tab that
/// has been hidden longer than the delay; the observer freezes it if idle.
pub fn consider(browser: &Browser, exempt: bool) {
    let minutes = minutes();
    let id = browser.identifier();
    let due = STATE.with_borrow(|s| !s.frozen.contains(&id) && !s.probes.iter().any(|(b, _)| *b == id)
        && s.hidden_at.get(&id).is_some_and(|t| t.elapsed() >= Duration::from_secs(minutes as u64 * 60)));
    if minutes == 0 || exempt || !due { return; }
    let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    if !url.starts_with("http://") && !url.starts_with("https://") { return; }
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

/// Parses a `Runtime.evaluate` result; anything but a plain `false` counts as busy.
fn probe_idle(result: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(result).ok()
        .and_then(|v| v.pointer("/result/value").and_then(|v| v.as_bool())) == Some(false)
}

wrap_dev_tools_message_observer! {
    struct FreezeObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return; };
            let id = browser.identifier();
            if !STATE.with_borrow_mut(|s| s.probes.remove(&(id, message_id))) { return; }
            // Still hidden (not shown meanwhile) and idle: freeze.
            let freeze = success != 0 && result.is_some_and(probe_idle)
                && STATE.with_borrow(|s| s.hidden_at.contains_key(&id));
            if freeze {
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
    fn probe_result_parsing_defaults_to_busy() {
        assert!(probe_idle(br#"{"result":{"type":"boolean","value":false}}"#));
        assert!(!probe_idle(br#"{"result":{"type":"boolean","value":true}}"#));
        assert!(!probe_idle(br#"{"exceptionDetails":{}}"#));
        assert!(!probe_idle(b"garbage"));
    }
}
