// SPDX-License-Identifier: GPL-3.0-or-later
//! Picture-in-picture: an address-bar button while the tab on screen plays a video, and a page
//! menu item on a video. Both run in the page through CEF's in-process DevTools API with a user
//! gesture, which `requestPictureInPicture` needs. The floating player is Chromium's own window.
use cef::{rc::*, *};
use std::{cell::{Cell, RefCell}, collections::BTreeMap};

const PROBE_MS: i64 = 2000;
const PLAYING: &str = "[...document.querySelectorAll('video')].some(v => !v.paused && !v.ended && v.readyState > 2 \
    && !v.disablePictureInPicture) || !!document.pictureInPictureElement";
// The playing video, else the largest one; a second press brings it back.
const TOGGLE: &str = "(() => { if (document.pictureInPictureElement) return void document.exitPictureInPicture(); \
    const all = [...document.querySelectorAll('video')].filter(v => v.readyState > 0 && !v.disablePictureInPicture); \
    const size = v => v.clientWidth * v.clientHeight; \
    const video = all.find(v => !v.paused) ?? all.sort((a, b) => size(b) - size(a))[0]; \
    if (video) video.requestPictureInPicture().catch(() => {}); })()";

thread_local! {
    /// The tab whose video is playing (or in picture-in-picture), if it is the one on screen.
    static PLAYING_TAB: Cell<Option<i32>> = const { Cell::new(None) };
    static PROBE: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    static OBSERVERS: RefCell<BTreeMap<i32, Registration>> = const { RefCell::new(BTreeMap::new()) };
}

/// True when the button belongs in the address bar for `tab`.
pub fn playing(tab: i32) -> bool { PLAYING_TAB.get() == Some(tab) }

pub fn forget(tab: i32) {
    OBSERVERS.with_borrow_mut(|all| { all.remove(&tab); });
    if PLAYING_TAB.get() == Some(tab) { PLAYING_TAB.set(None); }
}

fn evaluate(browser: &Browser, expression: &str, gesture: bool) -> Option<i32> {
    let host = browser.host()?;
    let mut params = dictionary_value_create()?;
    params.set_string(Some(&"expression".into()), Some(&expression.into()));
    params.set_bool(Some(&"returnByValue".into()), 1);
    if gesture { params.set_bool(Some(&"userGesture".into()), 1); }
    let id = host.execute_dev_tools_method(0, Some(&"Runtime.evaluate".into()), Some(&mut params));
    (id != 0).then_some(id)
}

/// Starts picture-in-picture in `browser`, or ends it.
pub fn toggle(browser: &Browser) { let _ = evaluate(browser, TOGGLE, true); }

/// Asks the tab on screen whether it plays a video; the answer arrives in `PipObserver`.
fn probe(browser: &Browser) {
    let id = browser.identifier();
    let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        if PLAYING_TAB.replace(None).is_some() { super::changed(); }
        return;
    }
    if !OBSERVERS.with_borrow(|all| all.contains_key(&id)) {
        let registration = browser.host().and_then(|host| host.add_dev_tools_message_observer(Some(&mut PipObserver::new())));
        if let Some(registration) = registration { OBSERVERS.with_borrow_mut(|all| { all.insert(id, registration); }); }
    }
    if let Some(message) = evaluate(browser, PLAYING, false) { PROBE.set(Some((id, message))); }
}

wrap_dev_tools_message_observer! {
    struct PipObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            let id = browser.identifier();
            if PROBE.get() != Some((id, message_id)) { return; }
            PROBE.set(None);
            let playing = success != 0 && result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())
                .and_then(|v| v.pointer("/result/value").and_then(serde_json::Value::as_bool)) == Some(true);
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
            let active = super::peek(|slot| slot.as_ref().and_then(|shell| shell.tabs.get(shell.active)?.browser()));
            match active {
                Some(browser) => { probe(&browser); super::tab_preview::tick(&browser); }
                None => if PLAYING_TAB.replace(None).is_some() { super::changed(); },
            }
            let _ = post_delayed_task(ThreadId::UI, Some(&mut PipWatch::new()), PROBE_MS);
        }
    }
}
