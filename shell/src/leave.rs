// SPDX-License-Identifier: GPL-3.0-or-later
//! "Leave this page?" before a tab or the window closes. The page is asked
//! first, over DevTools like `page_traits`, and nothing closes until it has
//! answered: CEF's own unload prompt closes the tabs that agree before another
//! one can say Stay, and the window's close order must not change (see
//! `can_close`).
use super::{defer, Pending};
use cef::{rc::*, *};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}};

/// Sends a real BeforeUnloadEvent to the page and the frames it can reach;
/// like Chromium, only once the user has touched the page.
// shortcut: frames from other sites are not asked, upgrade if CEF exposes
// "needs before-unload" for a whole page.
const PROBE: &str = "(()=>{if(!navigator.userActivation.hasBeenActive)return false;\
const ask=w=>{let d;try{d=w.document}catch{return false}if(!d)return false;\
const e=d.createEvent('BeforeUnloadEvent');e.initEvent('beforeunload',false,true);w.dispatchEvent(e);\
if(e.defaultPrevented||e.returnValue!=='')return true;\
for(let i=0;i<w.length;i++)if(ask(w[i]))return true;return false};return ask(window)})()";
/// A page that doesn't answer (hung, or showing an alert) is closed as before.
const PATIENCE_MS: i64 = 700;

/// Asks about running downloads, in place of a page's id.
pub const DOWNLOADS: i32 = -1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing { Tab(i32), Window, Restart }

#[derive(Default)]
struct State {
    /// (browser, DevTools message) -> what waits for the answer.
    probes: BTreeMap<(i32, i32), Closing>,
    observers: BTreeMap<i32, Registration>,
    /// Pages the user already chose to leave while closing the window.
    left: BTreeSet<i32>,
    /// The window's close was agreed: no more questions.
    window_ok: bool,
}
thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

fn probe(browser: &Browser, closing: Closing) -> bool {
    let id = browser.identifier();
    let url = browser.main_frame().map(|frame| CefString::from(&frame.url()).to_string()).unwrap_or_default();
    if super::web_url(&url).is_none() || super::content_requests::crashed(id) || super::content_requests::owns_error(id) { return false; }
    let Some(host) = browser.host() else { return false };
    STATE.with_borrow_mut(|s| {
        if !s.observers.contains_key(&id) {
            if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut LeaveObserver::new())) { s.observers.insert(id, registration); }
        }
    });
    let Some(mut params) = dictionary_value_create() else { return false };
    params.set_string(Some(&"expression".into()), Some(&PROBE.into()));
    params.set_bool(Some(&"returnByValue".into()), 1);
    let message = host.execute_dev_tools_method(0, Some(&"Runtime.evaluate".into()), Some(&mut params));
    if message == 0 { return false; }
    STATE.with_borrow_mut(|s| { s.probes.insert((id, message), closing); });
    post_delayed_task(ThreadId::UI, Some(&mut GiveUp::new(id, message)), PATIENCE_MS);
    true
}

/// Closes a tab, after asking its page.
pub fn close_tab(browser: &Browser) {
    let id = browser.identifier();
    if STATE.with_borrow(|s| s.probes.values().any(|c| *c == Closing::Tab(id))) { return; }
    if !probe(browser, Closing::Tab(id)) { defer(Pending::CloseTab(id)); }
}

/// Whether the window may close now. If not, its pages are being asked, and
/// `Pending::CloseWindow` follows once they all agree.
pub fn window_may_close(tabs: &[BrowserView], closing: Closing) -> bool {
    let (ok, waiting) = STATE.with_borrow(|s| (s.window_ok, s.probes.values().any(|c| !matches!(c, Closing::Tab(_)))));
    if ok || waiting { return ok; }
    if super::asks::leaving() { return false; } // the question is on screen
    if super::content_requests::running_downloads() > 0 && !STATE.with_borrow(|s| s.left.contains(&DOWNLOADS)) {
        defer(Pending::AskLeave(DOWNLOADS, closing));
        return false;
    }
    let mut asked = false;
    for browser in tabs.iter().filter_map(|tab| tab.browser()) {
        if !STATE.with_borrow(|s| s.left.contains(&browser.identifier())) { asked |= probe(&browser, closing); }
    }
    if !asked { STATE.with_borrow_mut(|s| s.window_ok = true); }
    !asked
}

/// The window stays open after all (a restart failed): ask again next time.
pub fn stay() { STATE.with_borrow_mut(|s| s.window_ok = false); }

fn answered(id: i32, message: i32, dirty: bool) {
    let Some((closing, last)) = STATE.with_borrow_mut(|s| {
        let closing = s.probes.remove(&(id, message))?;
        // One "wait" is enough to stop the window: forget the other questions.
        if dirty && !matches!(closing, Closing::Tab(_)) { s.probes.retain(|_, c| matches!(c, Closing::Tab(_))); }
        let last = !s.probes.values().any(|c| !matches!(c, Closing::Tab(_)));
        if !dirty && last && !matches!(closing, Closing::Tab(_)) { s.window_ok = true; }
        Some((closing, last))
    }) else { return };
    match closing {
        _ if dirty => defer(Pending::AskLeave(id, closing)),
        Closing::Tab(tab) => defer(Pending::CloseTab(tab)),
        _ if last => defer(Pending::CloseWindow(closing)),
        _ => {}
    }
}

/// The user's answer to the card.
pub fn decided(id: i32, closing: Closing, leave: bool) {
    match closing {
        Closing::Tab(tab) => { if leave { defer(Pending::CloseTab(tab)); } }
        _ if leave => {
            STATE.with_borrow_mut(|s| { s.left.insert(id); });
            defer(Pending::CloseWindow(closing)); // asks the other tabs
        }
        _ => STATE.with_borrow_mut(|s| s.left.clear()),
    }
}

pub fn forget(id: i32) {
    STATE.with_borrow_mut(|s| { s.observers.remove(&id); s.left.remove(&id); s.probes.retain(|(tab, _), _| *tab != id); });
}

fn says_wait(result: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(result).ok()
        .and_then(|v| v.pointer("/result/value").and_then(|v| v.as_bool())) == Some(true)
}

wrap_task! {
    struct GiveUp { id: i32, message: i32 }
    impl Task {
        fn execute(&self) { answered(self.id, self.message, false); }
    }
}

wrap_dev_tools_message_observer! {
    struct LeaveObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            answered(browser.identifier(), message_id, success != 0 && result.is_some_and(says_wait));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(entries: &[(i32, i32, Closing)]) {
        STATE.with_borrow_mut(|s| { *s = State::default(); for (id, message, closing) in entries { s.probes.insert((*id, *message), *closing); } });
        super::super::PENDING.with_borrow_mut(Vec::clear);
    }
    fn queued() -> Vec<String> {
        super::super::PENDING.with_borrow_mut(std::mem::take).iter().map(|event| match event {
            Pending::CloseTab(id) => format!("close {id}"),
            Pending::AskLeave(id, _) => format!("ask {id}"),
            Pending::CloseWindow(_) => "window".into(),
            _ => "other".into(),
        }).collect()
    }

    #[test]
    fn the_window_closes_only_when_every_page_agrees() {
        waiting(&[(1, 10, Closing::Window), (2, 11, Closing::Window), (3, 12, Closing::Tab(3))]);
        answered(1, 10, false);
        assert!(queued().is_empty());
        answered(2, 11, false);
        assert_eq!(queued(), ["window"]);
        assert!(STATE.with_borrow(|s| s.window_ok));
        answered(3, 12, false);
        assert_eq!(queued(), ["close 3"]);
    }

    #[test]
    fn one_page_holds_the_window_and_late_answers_are_ignored() {
        waiting(&[(1, 10, Closing::Window), (2, 11, Closing::Window)]);
        answered(2, 11, true);
        assert_eq!(queued(), ["ask 2"]);
        answered(1, 10, false);
        assert!(queued().is_empty());
        decided(2, Closing::Window, false);
        assert!(queued().is_empty() && !STATE.with_borrow(|s| s.window_ok));
        decided(2, Closing::Window, true);
        assert_eq!(queued(), ["window"]);
        assert!(STATE.with_borrow(|s| s.left.contains(&2)));
    }

    #[test]
    fn only_a_plain_true_holds_a_page() {
        assert!(says_wait(br#"{"result":{"type":"boolean","value":true}}"#));
        assert!(!says_wait(br#"{"result":{"type":"boolean","value":false}}"#));
        assert!(!says_wait(br#"{"exceptionDetails":{}}"#));
    }
}
