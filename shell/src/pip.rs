// SPDX-License-Identifier: GPL-3.0-or-later
//! Picture-in-picture: an address-bar button while the tab on screen plays a video, and a page
//! menu item on a video. Both run in the page through CEF's in-process DevTools API with a user
//! gesture, which `requestPictureInPicture` needs. The floating player is Chromium's own window.
use cef::{rc::*, *};
use std::{cell::{Cell, RefCell}, collections::BTreeMap};

const PROBE_MS: i64 = 2000;
/// Sixteen seconds, about Chromium's own patience.
const STUCK_AFTER: u32 = 8;
// [a video plays, the sign-in field: 0 none, 1 visible and empty, 2 typed in]
const PLAYING: &str = "[[...document.querySelectorAll('video')].some(v => !v.paused && !v.ended && v.readyState > 2 \
    && !v.disablePictureInPicture) || !!document.pictureInPictureElement, \
    (f => f.length ? (f.some(e => e.value) ? 2 : 1) : 0)([...document.querySelectorAll('input[type=password]')] \
    .filter(e => e.getClientRects().length && !e.disabled && !e.readOnly))]";
// The playing video, else the largest one; a second press brings it back.
const TOGGLE: &str = "(() => { if (document.pictureInPictureElement) return void document.exitPictureInPicture(); \
    const all = [...document.querySelectorAll('video')].filter(v => v.readyState > 0 && !v.disablePictureInPicture); \
    const size = v => v.clientWidth * v.clientHeight; \
    const video = all.find(v => !v.paused) ?? all.sort((a, b) => size(b) - size(a))[0]; \
    if (video) video.requestPictureInPicture().catch(() => {}); })()";

thread_local! {
    /// The tab whose video is playing (or in picture-in-picture), if it is the one on screen.
    static PLAYING_TAB: Cell<Option<i32>> = const { Cell::new(None) };
    /// For each page on screen: the probe it still has to answer (0: none), and how many in a row it left unanswered.
    static PROBES: RefCell<BTreeMap<i32, (i32, u32)>> = const { RefCell::new(BTreeMap::new()) };
    static OBSERVERS: RefCell<BTreeMap<i32, Registration>> = const { RefCell::new(BTreeMap::new()) };
}

/// True when the button belongs in the address bar for `tab`.
pub fn playing(tab: i32) -> bool { PLAYING_TAB.get() == Some(tab) }

pub fn forget(tab: i32) {
    OBSERVERS.with_borrow_mut(|all| { all.remove(&tab); });
    PROBES.with_borrow_mut(|all| { all.remove(&tab); });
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
pub fn toggle(browser: &Browser) { let _ = evaluate(browser, TOGGLE, true); }

/// Asks a page on screen whether it plays a video; the answer arrives in `PipObserver`.
fn probe(browser: &Browser) {
    let id = browser.identifier();
    let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        PROBES.with_borrow_mut(|all| { all.remove(&id); });
        if PLAYING_TAB.get() == Some(id) { PLAYING_TAB.set(None); super::changed(); }
        return;
    }
    if !OBSERVERS.with_borrow(|all| all.contains_key(&id)) {
        let registration = browser.host().and_then(|host| host.add_dev_tools_message_observer(Some(&mut PipObserver::new())));
        if let Some(registration) = registration { OBSERVERS.with_borrow_mut(|all| { all.insert(id, registration); }); }
    }
    if let Some(message) = evaluate(browser, PLAYING, false) { PROBES.with_borrow_mut(|all| all.entry(id).or_default().0 = message); }
}

wrap_dev_tools_message_observer! {
    struct PipObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            let id = browser.identifier();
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
