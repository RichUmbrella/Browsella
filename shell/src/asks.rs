// SPDX-License-Identifier: GPL-3.0-or-later
//! Page dialogs and the page's right-click menu, drawn as cards in the popover
//! view instead of Chromium's own boxes. One is open at a time, and every
//! callback is answered exactly once: an unanswered dialog hangs its page.
//! Site logins stay Chromium's: this CEF never calls GetAuthCredentials.
use super::{defer, Pending};
use cef::*;
use serde_json::{json, Value};
use std::{cell::RefCell, sync::atomic::{AtomicI32, Ordering}};

/// The tab on screen. Only it gets our cards: Chromium keeps handling pop-up
/// windows and background tabs. Not read from the shell: CEF can ask while it is borrowed.
pub static ACTIVE_TAB: AtomicI32 = AtomicI32::new(-1);
/// The other tab of a split view on screen, or -1.
pub static SPLIT_TAB: AtomicI32 = AtomicI32::new(-1);

#[derive(Clone)]
enum Reply { Menu(RunContextMenuCallback), Dialog(JsdialogCallback), Leave(i32, super::leave::Closing), SavePassword(super::session::StoredPassword) }

#[derive(Clone, Default)]
pub struct Answer { pub text: String, pub item: i32 }

struct Ask { id: u64, tab: i32, kind: String, card: Value, reply: Reply }
thread_local! {
    static ASK: RefCell<Option<Ask>> = const { RefCell::new(None) };
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

wrap_task! {
    // Posted: answering can call straight back into the shell.
    struct Give { reply: Reply, answer: Option<Answer> }
    impl Task {
        fn execute(&self) {
            match (&self.reply, &self.answer) {
                (Reply::Menu(menu), Some(a)) => menu.cont(a.item, EventFlags::default()),
                (Reply::Menu(menu), None) => menu.cancel(),
                (Reply::Dialog(dialog), Some(a)) => dialog.cont(1, Some(&a.text.as_str().into())),
                (Reply::Dialog(dialog), None) => dialog.cont(0, None),
                (Reply::Leave(tab, closing), answer) => super::leave::decided(*tab, *closing, answer.is_some()),
                (Reply::SavePassword(login), answer) => super::passwords::decided(login.clone(), answer.as_ref().map(|a| a.item)),
            }
        }
    }
}

fn give(reply: Reply, answer: Option<Answer>) { post_task(ThreadId::UI, Some(&mut Give::new(reply, answer))); }

/// The tab on screen when `browser` is it, or one of the pop-up cards it opened.
fn owner(browser: &Browser) -> Option<i32> {
    let id = browser.identifier();
    let tab = if id == ACTIVE_TAB.load(Ordering::Relaxed) { id } else { super::popup_opener(id)? };
    (tab == ACTIVE_TAB.load(Ordering::Relaxed)).then_some(tab)
}

fn show(tab: i32, mut card: Value, at: Option<(i32, i32)>, reply: Reply) {
    cancel();
    let id = NEXT.with(|next| next.replace(next.get() + 1));
    card["id"] = id.into();
    let kind = at.map_or(format!("ask:{id}"), |(x, y)| format!("ask:{id}:{x}:{y}"));
    ASK.with_borrow_mut(|slot| *slot = Some(Ask { id, tab, kind: kind.clone(), card, reply }));
    defer(Pending::Ask(kind));
}

/// Drops the open card, answering it as the user pressing Escape would.
pub fn cancel() {
    if let Some(ask) = ASK.with_borrow_mut(Option::take) { give(ask.reply, None); }
}

pub fn answer(id: u64, answer: Option<Answer>) -> Option<()> {
    let ask = ASK.with_borrow_mut(|slot| if slot.as_ref()?.id == id { slot.take() } else { None })?;
    give(ask.reply, answer);
    Some(())
}

/// The open card: its popover kind, tab, and what the popover view draws.
pub fn kind() -> Option<String> { ASK.with_borrow(|slot| slot.as_ref().map(|ask| ask.kind.clone())) }
pub fn tab() -> Option<i32> { ASK.with_borrow(|slot| slot.as_ref().map(|ask| ask.tab)) }
pub fn card() -> Option<Value> { ASK.with_borrow(|slot| slot.as_ref().map(|ask| ask.card.clone())) }

/// "Save password for this site?" after a sign-in. Shows the username only, never the password.
/// `stored`: where a save goes (`vault::Store::label`), so the card doesn't promise more.
pub fn save_password(tab: i32, site: &str, login: super::session::StoredPassword, stored: &str) {
    if ASK.with_borrow(|slot| slot.is_some()) || tab != ACTIVE_TAB.load(Ordering::Relaxed) { return; }
    show(tab, json!({"type": "savePassword", "site": site, "username": login.username, "stored": stored}), None, Reply::SavePassword(login));
}
/// The sign-in's own page load resets its dialogs; the save card outlives that.
pub fn saving_password() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::SavePassword(_)))) }

/// Closing this tab or the window would lose what the user typed here.
pub fn leave(tab: i32, closing: super::leave::Closing) {
    show(tab, json!({"type": "leave"}), None, Reply::Leave(tab, closing));
}
pub fn leaving() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::Leave(..)))) }

/// Where a menu opens: `ask:<id>:<x>:<y>`. Dialogs (`ask:<id>`) are centred.
pub fn anchor(kind: &str) -> Option<(i32, i32)> {
    let mut parts = kind.strip_prefix("ask:")?.splitn(3, ':').skip(1);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// Page text is the page's own: keep it from growing the card without end.
fn clip(text: Option<&CefString>) -> String { text.map(CefString::to_string).unwrap_or_default().chars().take(2000).collect() }

fn site(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|url| {
        let host = url.host_str()?.to_owned();
        Some(url.port().map_or(host.clone(), |port| format!("{host}:{port}")))
    }).unwrap_or_else(|| "This page".into())
}

wrap_jsdialog_handler! {
    pub struct PageDialogs;
    impl JsdialogHandler {
        fn on_jsdialog(&self, browser: Option<&mut Browser>, origin_url: Option<&CefString>, dialog_type: JsdialogType,
                       message_text: Option<&CefString>, default_prompt_text: Option<&CefString>,
                       callback: Option<&mut JsdialogCallback>, _suppress_message: Option<&mut i32>) -> i32 {
            let (Some(browser), Some(callback)) = (browser, callback) else { return 0 };
            let Some(tab) = owner(browser) else { return 0 };
            let kind = if dialog_type == JsdialogType::ALERT { "alert" } else if dialog_type == JsdialogType::CONFIRM { "confirm" } else { "prompt" };
            show(tab, json!({"type": kind, "site": site(&clip(origin_url)), "text": clip(message_text), "value": clip(default_prompt_text)}),
                None, Reply::Dialog(callback.clone()));
            1
        }
        fn on_before_unload_dialog(&self, browser: Option<&mut Browser>, _message_text: Option<&CefString>, is_reload: i32,
                                   callback: Option<&mut JsdialogCallback>) -> i32 {
            let (Some(browser), Some(callback)) = (browser, callback) else { return 0 };
            // The window is already closing: `leave` asked before it started.
            if super::CLOSE_ATTEMPTS.load(Ordering::Relaxed) > 0 { callback.cont(1, None); return 1; }
            let Some(tab) = owner(browser) else { return 0 };
            show(tab, json!({"type": if is_reload != 0 { "reload" } else { "leave" }}), None, Reply::Dialog(callback.clone()));
            1
        }
        fn on_reset_dialog_state(&self, browser: Option<&mut Browser>) {
            if let Some(tab) = browser.and_then(|b| owner(b)) { defer(Pending::AskGone(tab)); }
        }
    }
}

/// Takes over the menu `on_before_context_menu` filled in.
pub fn menu(browser: Option<&mut Browser>, params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>) -> i32 {
    let (Some(browser), Some(params), Some(model), Some(callback)) = (browser, params, model, callback) else { return 0 };
    let Some(tab) = owner(browser) else { return 0 };
    let Some(view) = browser_view_get_for_browser(Some(browser)) else { return 0 };
    let Some((x, y)) = super::in_window(&View::from(&view), params.xcoord(), params.ycoord()) else { return 0 };
    let items: Vec<Value> = (0..model.count()).map(|at| {
        if model.type_at(at) == MenuItemType::SEPARATOR { return Value::Null; }
        json!({"id": model.command_id_at(at), "label": CefString::from(&model.label_at(at)).to_string(), "enabled": model.is_enabled_at(at) != 0})
    }).collect();
    show(tab, json!({"type": "menu", "items": items}), Some((x, y)), Reply::Menu(callback.clone()));
    1
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_menus_have_a_place() {
        assert_eq!(super::anchor("ask:7:120:340"), Some((120, 340)));
        assert_eq!(super::anchor("ask:7"), None);
        assert_eq!(super::anchor("tabmenu:7:1:2"), None);
        assert_eq!(super::site("https://example.com:8443/a?b"), "example.com:8443");
    }
}
