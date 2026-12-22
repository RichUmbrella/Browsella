// SPDX-License-Identifier: GPL-3.0-or-later
//! Page dialogs and the page's right-click menu, drawn as cards in the popover
//! view instead of Chromium's own boxes. One is open at a time, and every
//! callback is answered exactly once: an unanswered dialog hangs its page.
//! Website logins reach us only with `--disable-chrome-login-prompt` (`privacy::apply`).
use super::{defer, Pending};
use cef::*;
use serde_json::{json, Value};
use std::{cell::RefCell, sync::atomic::{AtomicI32, Ordering}};

/// The tab on screen. Only what is on screen gets our cards: Chromium keeps
/// handling background tabs. Not read from the shell: CEF can ask while it is borrowed.
pub static ACTIVE_TAB: AtomicI32 = AtomicI32::new(-1);
/// The other tab of a split view on screen, or -1.
pub static SPLIT_TAB: AtomicI32 = AtomicI32::new(-1);
/// The open extension pop-up, or -1.
pub static EXT_POPUP: AtomicI32 = AtomicI32::new(-1);

/// True for the tab on screen, the other half of a split view and the open extension pop-up.
pub fn on_screen(id: i32) -> bool { id != -1 && [&ACTIVE_TAB, &SPLIT_TAB, &EXT_POPUP].iter().any(|at| at.load(Ordering::Relaxed) == id) }

#[derive(Clone)]
enum Reply { Menu(RunContextMenuCallback), Dialog(JsdialogCallback), Leave(i32, super::leave::Closing), SavePassword(super::session::StoredPassword),
    /// Offer to fill a sign-in page: (tab, origin, usernames saved for it).
    FillPassword(i32, String, Vec<String>),
    Hung(UnresponsiveProcessCallback), Stuck(Browser),
    /// Open this address in another program.
    External(String),
    /// A website's or proxy's own login (HTTP authentication).
    SignIn(AuthCallback),
    /// A site asks for a permission (camera, location...): item 1 allows, item 0 blocks, Escape dismisses.
    Permission(Browser, String),
    /// This page's process ended: reload it?
    Crashed(i32),
    /// Reloading this page sends its form again: do it?
    Repost(Browser),
    /// Browsella's own message: nothing to answer.
    Notice }

/// Cards that leave the keyboard in the page and give way to any other.
fn passive(reply: &Reply) -> bool { matches!(reply, Reply::FillPassword(..)) }

/// `secret` is a password: never log it or put it in the state.
#[derive(Clone, Default)]
pub struct Answer { pub text: String, pub item: i32, pub secret: String }

/// `page` asked; `tab` is what on screen it belongs to (`owner`).
struct Ask { id: u64, tab: i32, page: i32, kind: String, card: Value, reply: Reply, at: std::time::Instant }
thread_local! {
    /// Logins and dialogs whose tab is not on screen: (page, card, reply), asked when it is.
    static HELD: RefCell<Vec<(i32, Value, Reply)>> = const { RefCell::new(Vec::new()) };
    static ASK: RefCell<Option<Ask>> = const { RefCell::new(None) };
    static LAST_PAGE: std::cell::Cell<i32> = const { std::cell::Cell::new(-1) };
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    /// Dialogs from another page on screen (the other split half) while one is open: shown in turn.
    static WAITING: RefCell<std::collections::VecDeque<(i32, i32, Value, Reply)>> = const { RefCell::new(std::collections::VecDeque::new()) };
}

wrap_task! {
    // Posted: answering can call straight back into the shell.
    struct Give { reply: Reply, answer: Option<Answer> }
    impl Task {
        fn execute(&self) {
            match (&self.reply, &self.answer) {
                (Reply::Menu(menu), Some(a)) => menu.cont(a.item, EventFlags::default()),
                (Reply::Menu(menu), None) => menu.cancel(),
                (Reply::Dialog(dialog), answer) => {
                    match answer { Some(a) => dialog.cont(1, Some(&a.text.as_str().into())), None => dialog.cont(0, None) }
                    // The page ignored the keyboard coming back while it waited for this.
                    post_delayed_task(ThreadId::UI, Some(&mut super::Refocus::new()), 200);
                }
                (Reply::Leave(tab, closing), answer) => super::leave::decided(*tab, *closing, answer.is_some()),
                (Reply::Hung(page), Some(_)) => page.terminate(),
                (Reply::Hung(page), None) => page.wait(), // asks again if it stays stuck
                (Reply::Stuck(page), Some(_)) => super::pip::stop(page),
                (Reply::Stuck(_), None) => {}
                (Reply::SavePassword(login), answer) => super::passwords::decided(login.clone(), answer.as_ref().map(|a| a.item)),
                // Item N fills the Nth login; item 0 is "Not now" for this site.
                (Reply::FillPassword(tab, origin, names), Some(a)) => match usize::try_from(a.item).ok().and_then(|n| names.get(n.checked_sub(1)?)) {
                    Some(name) => super::passwords::fill_chosen(*tab, origin, name),
                    None => super::passwords::dismiss_fill(origin),
                },
                // Closed by navigation, typing or another card: the page may offer again.
                (Reply::FillPassword(..), None) => {}
                // `external_scheme` made sure it starts with a plain scheme, so it can't be read as an option.
                (Reply::External(url), Some(_)) => { super::spawn_detached(crate::command("xdg-open").arg(url)); }
                (Reply::External(_), None) => {}
                (Reply::Permission(page, id), Some(a)) => { super::content_requests::resolve_permission(page, id, a.item == 1); }
                (Reply::Permission(page, id), None) => { if let Ok(id) = id.parse() { super::content_requests::dismiss(page.identifier(), id); } }
                (Reply::SignIn(login), Some(a)) => login.cont(Some(&a.text.as_str().into()), Some(&a.secret.as_str().into())),
                (Reply::SignIn(login), None) => login.cancel(), // the page shows its own "not allowed" text
                (Reply::Crashed(page), Some(_)) => { if let Some(browser) = browser_host_get_browser_by_identifier(*page) { reload(&browser); } }
                // Unlike CEF's own reload, this one doesn't stop at a form.
                (Reply::Repost(page), Some(_)) => { if let Some(host) = page.host() { host.execute_dev_tools_method(0, Some(&"Page.reload".into()), None); } }
                (Reply::Repost(_), None) => {}
                (Reply::Crashed(_), None) => {}
                (Reply::Notice, _) => {}
            }
        }
    }
}

thread_local! {
    /// The permission question last answered or closed: until its posted answer lands, the state must not ask it again.
    static GIVEN: RefCell<String> = const { RefCell::new(String::new()) };
}

fn give(reply: Reply, answer: Option<Answer>) {
    if let Reply::Permission(_, id) = &reply { GIVEN.set(id.clone()); }
    post_task(ThreadId::UI, Some(&mut Give::new(reply, answer)));
}

/// What on screen `browser` belongs to: itself, or the tab that opened it when it is a pop-up card.
fn owner(browser: &Browser) -> Option<i32> {
    let id = browser.identifier();
    let tab = if on_screen(id) { id } else { super::popup_opener(id)? };
    on_screen(tab).then_some(tab)
}

fn show(tab: i32, page: i32, mut card: Value, at: Option<(i32, i32)>, reply: Reply) {
    release(false);
    let id = NEXT.with(|next| next.replace(next.get() + 1));
    card["id"] = id.into();
    LAST_PAGE.set(page);
    let kind = at.map_or(format!("ask:{id}"), |(x, y)| format!("ask:{id}:{x}:{y}"));
    ASK.with_borrow_mut(|slot| *slot = Some(Ask { id, tab, page, kind: kind.clone(), card, reply, at: std::time::Instant::now() }));
    defer(Pending::Ask(kind));
}

/// True while another page waits for an answer here: a second question would cancel the first, typed text and all.
fn taken(browser: &Browser) -> bool {
    ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| ask.page != browser.identifier() && !passive(&ask.reply) && !matches!(ask.reply, Reply::Menu(_))))
}

/// The page behind the last card, when that isn't the active tab: it gets the keyboard back.
pub fn other_page() -> Option<BrowserView> {
    let page = LAST_PAGE.get();
    if page == ACTIVE_TAB.load(Ordering::Relaxed) { return None; }
    let mut browser = browser_host_get_browser_by_identifier(page)?;
    owner(&browser)?;
    browser_view_get_for_browser(Some(&mut browser))
}

/// Drops the open card, answering it as the user pressing Escape would.
pub fn cancel() { release(true); }

/// Closes the open card unanswered; `next` then shows the next waiting dialog.
fn release(next: bool) {
    if let Some(ask) = ASK.with_borrow_mut(Option::take) { put_down(ask.tab, ask.page, ask.card, ask.reply); }
    if next { show_next(); }
}

/// The next waiting dialog whose page is still on screen; the others are answered "cancel".
fn show_next() {
    while let Some((tab, page, card, reply)) = WAITING.with_borrow_mut(|queue| queue.pop_front()) {
        if on_screen(tab) { show(tab, page, card, None, reply); return; }
        put_down(tab, page, card, reply);
    }
}

/// A question closed unanswered: "cancel", but a login or a crash waits for the user to come back to its tab.
fn put_down(tab: i32, page: i32, card: Value, reply: Reply) {
    if matches!(reply, Reply::SignIn(_) | Reply::Crashed(_)) && !on_screen(tab) { HELD.with_borrow_mut(|held| held.push((page, card, reply))); }
    else { give(reply, None); }
}

/// Another tab is on screen: ask what it was waiting to.
pub fn tab_shown() {
    for (page, card, reply) in HELD.take() {
        match browser_host_get_browser_by_identifier(page) {
            Some(browser) if owner(&browser).is_none() => HELD.with_borrow_mut(|held| held.push((page, card, reply))),
            Some(browser) => ask(&browser, card, reply),
            None => give(reply, None), // closed meanwhile
        }
    }
}

/// Shows a page's question now, after the open one, or (a login) once its tab is on screen.
fn ask(browser: &Browser, card: Value, reply: Reply) {
    let page = browser.identifier();
    match owner(browser) {
        Some(tab) if taken(browser) => wait(tab, page, card, reply),
        Some(tab) => show(tab, page, card, None, reply),
        None => put_down(-1, page, card, reply),
    }
}

wrap_task! {
    // Posted from the IO thread.
    struct SignIn { browser: Browser, origin: String, proxy: bool, host: String, realm: Option<String>, login: AuthCallback }
    impl Task {
        fn execute(&self) {
            // Like Chromium: a page can't make another site's login appear over it.
            if !self.proxy && !super::content_requests::going_to(self.browser.identifier(), &self.origin) { self.login.cancel(); return; }
            let site = if self.proxy { self.host.clone() } else { login_site(&self.origin) };
            ask(&self.browser, json!({"type": "signIn", "site": site, "realm": self.realm, "proxy": self.proxy}), Reply::SignIn(self.login.clone()));
        }
    }
}

/// A website or proxy wants a username and password (called on the IO thread).
pub fn sign_in(browser: Option<&mut Browser>, origin: Option<&CefString>, proxy: bool, host: Option<&CefString>, port: i32,
               realm: Option<&CefString>, login: Option<&mut AuthCallback>) -> i32 {
    let (Some(browser), Some(login)) = (browser, login) else { return 0 };
    let realm = Some(clip(realm).chars().take(120).collect::<String>()).filter(|realm| !realm.trim().is_empty());
    post_task(ThreadId::UI, Some(&mut SignIn::new(browser.clone(), clip(origin), proxy, format!("{}:{port}", clip(host)), realm, login.clone())))
}

/// A dialog that has to wait for the open one; every waiting callback is still answered exactly once.
fn wait(tab: i32, page: i32, card: Value, reply: Reply) { WAITING.with_borrow_mut(|queue| queue.push_back((tab, page, card, reply))); }

/// Waits for the open card, unless the same page already waits with a card of this type (it would only repeat).
fn wait_once(tab: i32, page: i32, card: Value, reply: Reply) {
    let repeat = WAITING.with_borrow(|queue| queue.iter().any(|w| w.1 == page && w.2["type"] == card["type"]));
    if repeat { give(reply, None); } else { wait(tab, page, card, reply); }
}

/// `page` navigated or closed: its waiting dialogs are gone with it.
fn forget_waiting(page: i32) {
    let gone = WAITING.with_borrow_mut(|queue| {
        let (gone, kept): (std::collections::VecDeque<_>, _) = std::mem::take(queue).into_iter().partition(|w| w.1 == page);
        *queue = kept; gone
    });
    for (.., reply) in gone { give(reply, None); }
    let (gone, kept): (Vec<_>, _) = HELD.take().into_iter().partition(|held| held.0 == page);
    HELD.set(kept);
    for (.., reply) in gone { give(reply, None); }
}

pub fn answer(id: u64, answer: Option<Answer>) -> Option<()> {
    let ask = ASK.with_borrow_mut(|slot| if slot.as_ref()?.id == id { slot.take() } else { None })?;
    give(ask.reply, answer);
    show_next();
    Some(())
}

/// The open card: its popover kind, tab, and what the popover view draws.
pub fn kind() -> Option<String> { ASK.with_borrow(|slot| slot.as_ref().map(|ask| ask.kind.clone())) }
pub fn page() -> Option<i32> { ASK.with_borrow(|slot| slot.as_ref().map(|ask| ask.page)) }
pub fn tab() -> Option<i32> { ASK.with_borrow(|slot| slot.as_ref().map(|ask| ask.tab)) }
pub fn card() -> Option<Value> { ASK.with_borrow(|slot| slot.as_ref().map(|ask| ask.card.clone())) }

/// "Save password for this site?" after a sign-in. Shows the username only, never the password.
/// `stored`: where a save goes (`vault::Store::label`), so the card doesn't promise more. `update`: this login is known with another password.
pub fn save_password(tab: i32, site: &str, login: super::session::StoredPassword, stored: &str, update: bool) {
    // Only the fill offer gives way to it; another card goes first.
    if !on_screen(tab) { return; }
    let card = json!({"type": "savePassword", "site": site, "username": login.username, "stored": stored, "update": update});
    if open() { wait_once(tab, tab, card, Reply::SavePassword(login)); } else { show(tab, tab, card, None, Reply::SavePassword(login)); }
}
/// "Sign in to this site?" on a sign-in page with saved logins. Usernames only; the password stays in the vault until a click.
pub fn fill_password(tab: i32, site: &str, origin: String, usernames: Vec<String>) {
    if quiet() || !on_screen(tab) { return; }
    let card = json!({"type": "fillPassword", "site": site, "usernames": usernames});
    if open() { wait_once(tab, tab, card, Reply::FillPassword(tab, origin, usernames)); } else { show(tab, tab, card, None, Reply::FillPassword(tab, origin, usernames)); }
}
/// The tab the open fill offer belongs to.
pub fn filling() -> Option<i32> { ASK.with_borrow(|slot| slot.as_ref().and_then(|ask| matches!(ask.reply, Reply::FillPassword(..)).then_some(ask.tab))) }
/// The sign-in's own page load resets its dialogs; the save card outlives that.
pub fn saving_password() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::SavePassword(_)))) }
/// "Open in Mail?" is open. A site may move on ("You're signed in") right after asking: the question stays.
pub fn opening_app() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::External(_)))) }
/// A website login is open: it belongs to the page's next address, so its old dialogs going away doesn't close it.
pub fn signing_in() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::SignIn(_)))) }
/// A site's permission question is open: it hangs from the site icon in the address bar.
pub fn asking_permission() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::Permission(..)))) }

/// Another page is in this tab: the login it was asked for is over.
pub fn page_arrived(id: i32) {
    let (gone, kept): (Vec<_>, _) = HELD.take().into_iter().partition(|held| held.0 == id && matches!(held.2, Reply::SignIn(_) | Reply::Crashed(_)));
    HELD.set(kept);
    for (.., reply) in gone { give(reply, None); }
    if signing_in() && page() == Some(id) { defer(Pending::SignInGone(id)); }
    if page() == Some(id) && ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::Crashed(_)))) { defer(Pending::AskGone(id)); }
}

/// Closing this tab or the window would lose what the user typed here.
pub fn leave(tab: i32, closing: super::leave::Closing) {
    show(tab, tab, json!({"type": "leave"}), None, Reply::Leave(tab, closing));
}
/// Closing the window would cancel `count` downloads.
pub fn leave_downloads(tab: i32, count: usize, closing: super::leave::Closing) {
    show(tab, tab, json!({"type": "leave", "downloads": count}), None, Reply::Leave(super::leave::DOWNLOADS, closing));
}
pub fn leaving() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::Leave(..)))) }

/// `pip` got no answer from the tab on screen for a while: wait for it, or stop it?
pub fn stuck(browser: &Browser) {
    if let Some(tab) = owner(browser) { show(tab, browser.identifier(), json!({"type": "hung"}), None, Reply::Stuck(browser.clone())); }
}
/// A card the page waits for, or that waits for the user. The fill offer does neither.
pub fn open() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| !passive(&ask.reply))) }
/// It opened just now: the address bar's suggestions, still on their way for what was typed before it, don't replace it.
pub fn just_opened() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| !passive(&ask.reply) && ask.at.elapsed().as_millis() < 700)) }
/// The open card leaves the keyboard in the page.
pub fn quiet() -> bool { ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| passive(&ask.reply))) }

/// "Open in Mail?" for a link another program handles. Waits for an open card; a page can't stack them.
pub fn external(browser: &Browser, site: &str, url: String) {
    let (Some(tab), Some(scheme)) = (owner(browser), super::content_requests::external_scheme(&url).map(str::to_ascii_lowercase)) else { return };
    let card = json!({"type": "external", "site": site, "scheme": scheme});
    if open() { wait_once(tab, browser.identifier(), card, Reply::External(url)); } else { show(tab, browser.identifier(), card, None, Reply::External(url)); }
}

/// A permission question as a card. Returns true while its card is the one open.
pub fn permission(browser: &Browser, id: &str, origin: &str, kind: &str) -> bool {
    let shown = ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(&ask.reply, Reply::Permission(_, open) if open == id)));
    if shown || GIVEN.with_borrow(|given| given == id) { return true; }
    if open() { return false; }
    let Some(tab) = owner(browser) else { return false };
    show(tab, browser.identifier(), json!({"type": "permission", "origin": origin, "kind": kind}), None, Reply::Permission(browser.clone(), id.to_owned()));
    true
}

/// The same from Chromium, which reports it only for pages without a DevTools observer (pop-up cards).
pub fn hung(browser: Option<&mut Browser>, callback: Option<&mut UnresponsiveProcessCallback>) -> i32 {
    let (Some(browser), Some(callback)) = (browser, callback) else { return 0 };
    let Some(tab) = owner(browser).filter(|_| !taken(browser)) else { return 0 };
    show(tab, browser.identifier(), json!({"type": "hung"}), None, Reply::Hung(callback.clone()));
    1
}
/// A page's process ended: a card offers to reload it, now or when its tab is next on screen.
pub fn crashed(browser: &Browser) { ask(browser, json!({"type": "crashed"}), Reply::Crashed(browser.identifier())); }

/// Reloads a page, asking first when that sends a form again: CEF's reload then does nothing at all, without a word.
pub fn reload(browser: &Browser) {
    let form = browser.host().and_then(|host| host.visible_navigation_entry()).is_some_and(|entry| entry.has_post_data() != 0);
    if form { ask(browser, json!({"type": "repost"}), Reply::Repost(browser.clone())); } else { browser.reload(); }
}

/// A message from Browsella itself, shown over `browser`'s tab.
pub fn notice(browser: &Browser, title: &str, text: &str) { ask(browser, json!({"type": "notice", "title": title, "text": text}), Reply::Notice); }

/// The page answers again: its card goes.
pub fn recovered(browser: Option<&mut Browser>) {
    if !ASK.with_borrow(|slot| slot.as_ref().is_some_and(|ask| matches!(ask.reply, Reply::Hung(_) | Reply::Stuck(_)))) { return; }
    if let Some(browser) = browser { defer(Pending::AskGone(browser.identifier())); }
}

/// Where a menu opens: `ask:<id>:<x>:<y>`. Dialogs (`ask:<id>`) are centred.
pub fn anchor(kind: &str) -> Option<(i32, i32)> {
    let mut parts = kind.strip_prefix("ask:")?.splitn(3, ':').skip(1);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// Page text is the page's own: keep it from growing the card without end.
fn clip(text: Option<&CefString>) -> String { text.map(CefString::to_string).unwrap_or_default().chars().take(2000).collect() }

fn site(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|url| {
        if url.scheme() == "chrome-extension" { return Some("This extension".into()); }
        let host = url.host_str()?.to_owned();
        Some(url.port().map_or(host.clone(), |port| format!("{host}:{port}")))
    }).unwrap_or_else(|| "This page".into())
}

/// The site of a login, without the page's path (CEF sends the whole address). http:// stays in the
/// name, so the card can say the connection isn't secure.
fn login_site(url: &str) -> String {
    if url.starts_with("http://") { format!("http://{}", site(url)) } else { site(url) }
}

wrap_jsdialog_handler! {
    pub struct PageDialogs;
    impl JsdialogHandler {
        fn on_jsdialog(&self, browser: Option<&mut Browser>, origin_url: Option<&CefString>, dialog_type: JsdialogType,
                       message_text: Option<&CefString>, default_prompt_text: Option<&CefString>,
                       callback: Option<&mut JsdialogCallback>, _suppress_message: Option<&mut i32>) -> i32 {
            let (Some(browser), Some(callback)) = (browser, callback) else { return 0 };
            let kind = if dialog_type == JsdialogType::ALERT { "alert" } else if dialog_type == JsdialogType::CONFIRM { "confirm" } else { "prompt" };
            let card = json!({"type": kind, "site": site(&clip(origin_url)), "text": clip(message_text), "value": clip(default_prompt_text)});
            let reply = Reply::Dialog(callback.clone());
            // A background tab's dialog waits until the user is there.
            if owner(browser).is_none() { HELD.with_borrow_mut(|held| held.push((browser.identifier(), card, reply))); }
            else { ask(browser, card, reply); }
            1
        }
        fn on_before_unload_dialog(&self, browser: Option<&mut Browser>, _message_text: Option<&CefString>, is_reload: i32,
                                   callback: Option<&mut JsdialogCallback>) -> i32 {
            let (Some(browser), Some(callback)) = (browser, callback) else { return 0 };
            // The window is already closing: `leave` asked before it started.
            if super::CLOSE_ATTEMPTS.load(Ordering::Relaxed) > 0 { callback.cont(1, None); return 1; }
            // So has a closed tab's page, which now goes to an empty one (`leave_first`).
            if super::CLOSING_TABS.with_borrow(|ids| ids.contains(&browser.identifier())) { callback.cont(1, None); return 1; }
            let Some(tab) = owner(browser) else { return 0 };
            let card = json!({"type": if is_reload != 0 { "reload" } else { "leave" }});
            if taken(browser) { wait(tab, browser.identifier(), card, Reply::Dialog(callback.clone())); }
            else { show(tab, browser.identifier(), card, None, Reply::Dialog(callback.clone())); }
            1
        }
        fn on_reset_dialog_state(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser { forget_waiting(browser.identifier()); defer(Pending::AskGone(browser.identifier())); }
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
    show(tab, browser.identifier(), json!({"type": "menu", "items": items}), Some((x, y)), Reply::Menu(callback.clone()));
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
        assert_eq!(super::login_site("http://example.com:81/bank.com?x"), "http://example.com:81");
        assert_eq!(super::login_site("https://u@example.com/bank.com"), "example.com");
        assert_eq!(super::site("chrome-extension://abcdef/popup.html"), "This extension");
    }
}
