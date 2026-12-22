// SPDX-License-Identifier: GPL-3.0-or-later
//! Offering to save a password after a sign-in, and keeping the saved ones.
//!
//! Nothing runs in the page: the browser process reads the sign-in request the page itself sends
//! (a form post or a fetch with a form or JSON body), only from an https top page to its own
//! origin. The password then waits in this process until the user answers the card.
use super::*;
use vault::{Contents, Store};
use std::sync::atomic::AtomicBool;

/// Settings -> Passwords -> "Password manager". Off: nothing is read, offered, filled or imported,
/// and the keyring is left alone. What was saved stays in the vault.
static OFF: AtomicBool = AtomicBool::new(false);
static OFF_FILE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn configure(profile: &std::path::Path) {
    let file = profile.join("password-manager-off");
    OFF.store(file.exists(), Ordering::Relaxed);
    let _ = OFF_FILE.set(file);
}
pub fn on() -> bool { !OFF.load(Ordering::Relaxed) }
fn remember(on: bool) -> std::io::Result<()> {
    if let Some(file) = OFF_FILE.get() {
        if !on { std::fs::write(file, "")?; } else if file.exists() { std::fs::remove_file(file)?; }
    }
    OFF.store(!on, Ordering::Relaxed);
    Ok(())
}

wrap_task! {
    // A sign-in seen on the IO thread, on its way to the UI thread.
    pub struct LoginSeen { tab: i32, login: session::StoredPassword }
    impl Task {
        fn execute(&self) {
            let show = SHELL.with_borrow_mut(|slot| {
                let shell = slot.as_mut()?;
                if !on() { return None; }
                // No vault: a private window (or not open yet), never offered.
                shell.vault.as_ref()?;
                let mut login = self.login.clone();
                // A password page on its own: the name came from the page before it.
                // Kept after use, for a second try at a mistyped password.
                if login.username.is_empty() {
                    login.username = NAMES.with_borrow(|all| all.get(&self.tab).filter(|(origin, _, at)| *origin == login.origin && at.elapsed().as_secs() < 600)
                        .map(|(_, name, _)| name.clone())).unwrap_or_default();
                } else { forget(self.tab); }
                if shell.never_save.contains(&login.origin) { return None; }
                if shell.passwords.iter().any(|p| p.origin == login.origin && p.username == login.username && p.password == login.password) { return None; }
                shell.pending_login = Some((self.tab, login.clone()));
                Some(())
            });
            // After the sign-in had a moment to land (and its page to load).
            if show.is_some() { post_delayed_task(ThreadId::UI, Some(&mut OfferSave::new(self.tab)), 1200); }
        }
    }
}

wrap_task! {
    // The first page of a sign-in split over two: only a name so far.
    struct NameSeen { tab: i32, origin: String, name: String }
    impl Task {
        fn execute(&self) { NAMES.with_borrow_mut(|all| { all.insert(self.tab, (self.origin.clone(), self.name.clone(), std::time::Instant::now())); }); }
    }
}
type NameFrom = (String, String, std::time::Instant);
thread_local! { static NAMES: RefCell<std::collections::BTreeMap<i32, NameFrom>> = const { RefCell::new(std::collections::BTreeMap::new()) }; }
pub fn forget(tab: i32) { NAMES.with_borrow_mut(|all| { all.remove(&tab); }); }

wrap_task! {
    struct OfferSave { tab: i32 }
    impl Task {
        fn execute(&self) {
            // The card keeps the login it names: a later sign-in can't swap it.
            let offer = SHELL.with_borrow_mut(|slot| {
                let shell = slot.as_mut()?;
                let (_, login) = shell.pending_login.take_if(|(tab, _)| *tab == self.tab)?;
                let update = shell.passwords.iter().any(|p| p.origin == login.origin && p.username == login.username);
                Some((login, shell.vault.as_ref()?.label(), update))
            });
            if let Some((login, stored, update)) = offer { asks::save_password(self.tab, &site_of(&login.origin), login, stored, update); }
        }
    }
}

thread_local! {
    /// Sites where "Not now" was chosen on the fill offer, until Browsella restarts.
    static NO_FILL_OFFER: RefCell<std::collections::BTreeSet<String>> = const { RefCell::new(std::collections::BTreeSet::new()) };
}

/// The page on screen shows an empty password field: offer its site's saved logins, unless something else is open.
pub(super) fn offer_fill(shell: &Shell, tab: i32) {
    if !on() || shell.private || asks::kind().is_some() || shell.popover_kind.is_some() || shell.ext_popup.is_some() { return; }
    // In another program: the card would take the keyboard there. The next probe tries again.
    if shell.window.is_active() == 0 { return; }
    // Settings or another full page covers the tab.
    if HEADER_HEIGHT.load(Ordering::Relaxed) >= shell.window.size().height { return; }
    let Some(frame) = shell.tabs.iter().filter_map(|t| t.browser()).find(|b| b.identifier() == tab).and_then(|b| b.main_frame()) else { return };
    let Some(origin) = login_origin(&frame) else { return };
    if NO_FILL_OFFER.with_borrow(|sites| sites.contains(&origin)) { return; }
    let names: Vec<String> = shell.passwords.iter().filter(|p| p.origin == origin).map(|p| p.username.clone()).take(6).collect();
    if names.is_empty() { return; }
    asks::fill_password(tab, &site_of(&origin), origin, names);
}

/// The user picked a login on the fill offer: fill it, if the tab still shows that site.
pub fn fill_chosen(tab: i32, origin: &str, username: &str) {
    SHELL.with_borrow(|slot| {
        let Some(shell) = slot.as_ref() else { return };
        let Some(frame) = shell.tabs.iter().filter_map(|t| t.browser()).find(|b| b.identifier() == tab).and_then(|b| b.main_frame()) else { return };
        if login_origin(&frame).as_deref() != Some(origin) { return; }
        if let Some(login) = shell.passwords.iter().find(|p| p.origin == origin && p.username == username) { content_requests::fill_login(&frame, login); }
    });
}

pub fn dismiss_fill(origin: &str) { NO_FILL_OFFER.with_borrow_mut(|sites| { sites.insert(origin.to_owned()); }); }

/// The origin a typed website stands for: `example.com` and `https://example.com/login` both mean `https://example.com`.
/// Only https: filling never happens elsewhere.
fn typed_site(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 2048 { return None; }
    // Without "://", `host:port` would read as a scheme.
    let url = url::Url::parse(&if text.contains("://") { text.to_owned() } else { format!("https://{text}") }).ok()?;
    (url.scheme() == "https" && url.host_str().is_some_and(|h| !h.is_empty())).then(|| url.origin().ascii_serialization())
}

fn site_of(origin: &str) -> String { url::Url::parse(origin).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| origin.into()) }

/// The user's answer to the save card: 1 save, 2 never for this site, anything else not now.
pub fn decided(login: session::StoredPassword, item: Option<i32>) {
    SHELL.with_borrow_mut(|slot| {
        let Some(shell) = slot.as_mut() else { return };
        match item {
            Some(1) => { vault::merge(&mut shell.passwords, vec![login]); }
            Some(2) => { if !shell.never_save.contains(&login.origin) && shell.never_save.len() < 1000 { shell.never_save.push(login.origin); } }
            _ => return,
        }
        shell.save_vault();
    });
    changed();
}

/// Reads a sign-in from a request the page sends. IO thread.
pub fn capture(request: &Request, top: &str, initiator: &str, tab: i32) {
    if !on() { return; }
    if CefString::from(&request.method()).to_string() != "POST" { return; }
    // Only the top page's own requests, on https, so a frame or another site can't plant a login.
    let Some(origin) = web_url(top).filter(|url| url.scheme() == "https").map(|url| url.origin().ascii_serialization()) else { return };
    // CEF names no initiator for a navigation, and the page around a frame would stand in for it: its `Origin` tells.
    // A page may hide that ("null"): then only a sign-in to the top page's own site counts, and none inside a frame.
    let header = CefString::from(&request.header_by_name(Some(&"Origin".into()))).to_string();
    let sender = match request.resource_type() {
        ResourceType::MAIN_FRAME if !header.starts_with("http") => CefString::from(&request.url()).to_string(),
        ResourceType::MAIN_FRAME | ResourceType::SUB_FRAME => header,
        _ => initiator.to_owned(),
    };
    // It can be the page's address or its bare origin.
    if web_url(&sender).map(|url| url.origin().ascii_serialization()).as_deref() != Some(origin.as_str()) { return; }
    let Some(body) = request.post_data().and_then(|data| post_bytes(&data)) else { return };
    let Some((username, password)) = login_fields(&body) else {
        // A page's own form, or an address that says sign-in: not a search or a newsletter sent in the background.
        let signs_in = request.resource_type() == ResourceType::MAIN_FRAME || sign_in_address(&CefString::from(&request.url()).to_string());
        if let Some(name) = name_only(&body).filter(|_| signs_in) { post_task(ThreadId::UI, Some(&mut NameSeen::new(tab, origin, name))); }
        return;
    };
    post_task(ThreadId::UI, Some(&mut LoginSeen::new(tab, session::StoredPassword { origin, username, password })));
}

fn post_bytes(data: &PostData) -> Option<Vec<u8>> {
    let count = data.element_count();
    if count == 0 || count > 8 { return None; }
    let mut elements: Vec<Option<PostDataElement>> = vec![None; count];
    data.elements(Some(&mut elements));
    let mut body = Vec::new();
    for element in elements.into_iter().flatten() {
        if element.get_type() != PostdataelementType::BYTES { return None; }
        let size = element.bytes_count();
        if body.len() + size > 64 * 1024 { return None; }
        let mut chunk = vec![0u8; size];
        element.bytes(size, chunk.as_mut_ptr().cast());
        body.extend(chunk);
    }
    Some(body)
}

fn body_fields(body: &[u8]) -> Vec<(String, String)> {
    match serde_json::from_slice::<serde_json::Value>(body) {
        Ok(serde_json::Value::Object(map)) => {
            let mut fields = Vec::new();
            // One level of nesting covers `{"user": {"email": …, "password": …}}`.
            for (key, value) in map {
                match value {
                    serde_json::Value::String(text) => fields.push((key, text)),
                    serde_json::Value::Object(inner) => fields.extend(inner.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_owned())))),
                    _ => {}
                }
            }
            fields
        }
        _ => url::form_urlencoded::parse(body).into_owned().collect(),
    }
}

fn sign_in_address(url: &str) -> bool {
    let path = url::Url::parse(url).map(|u| u.path().to_ascii_lowercase()).unwrap_or_default();
    ["login", "logon", "signin", "sign-in", "sign_in", "auth", "identif", "session", "sso"].iter().any(|word| path.contains(word))
}

const NAME_FIELDS: [&str; 7] = ["username", "email", "user", "login", "identifier", "log", "account"];

/// The name alone, from a body with no password field at all.
fn name_only(body: &[u8]) -> Option<String> {
    let fields = body_fields(body);
    if fields.iter().any(|(key, value)| !value.is_empty() && key.to_ascii_lowercase().contains("pass")) { return None; }
    NAME_FIELDS.iter().find_map(|name| fields.iter().find(|(key, value)| key.eq_ignore_ascii_case(name) && !value.is_empty()))
        .map(|(_, value)| value.chars().take(512).collect())
}

/// (username, password) from a form or JSON body. The password field is required; the username may be empty.
fn login_fields(body: &[u8]) -> Option<(String, String)> {
    let fields = body_fields(body);
    let lower = |key: &str| key.to_ascii_lowercase();
    // A second password field (confirm, new) means sign-up or change: not offered.
    let passwords: Vec<&(String, String)> = fields.iter().filter(|(key, _)| { let k = lower(key); (k.contains("pass") || k == "pwd") && !k.contains("passkey") }).collect();
    let [(_, password)] = passwords[..] else { return None };
    if password.is_empty() || password.len() > 1024 { return None; }
    // Best match first: a JSON body's keys come sorted, so `clientName` would hide `email`.
    let named = |exact: bool, words: &[&str]| words.iter().find_map(|w| fields.iter().find(|(key, value)| {
        let k = lower(key);
        !value.is_empty() && !k.contains("remember") && if exact { k == *w } else { k.contains(w) }
    }));
    let username = named(true, &NAME_FIELDS)
        .or_else(|| named(false, &["user", "email", "login", "identifier", "account", "name"])).map(|(_, value)| value.chars().take(512).collect()).unwrap_or_default();
    Some((username, password.clone()))
}

impl Shell {
    pub(super) fn set_password_manager(&mut self, on: bool) -> Option<()> {
        remember(on).ok()?;
        if !on { self.pending_login = None; NAMES.with_borrow_mut(|all| all.clear()); }
        // Off since the start, so the vault was never opened.
        else if self.vault.is_none() && !self.private { vault::reopen(self.session_path.as_ref()?.parent()?.to_path_buf(), false); }
        Some(())
    }

    pub(super) fn save_vault(&self) {
        let Some(store) = &self.vault else { return };
        let contents = Contents { logins: self.passwords.clone(), never: self.never_save.clone() };
        if let Err(error) = store.save(&contents) { eprintln!("Unable to save passwords: {error}"); }
    }

    /// Takes the vault once the background open finishes, keeping anything saved meanwhile.
    pub(super) fn vault_ready(&mut self) {
        let Some((contents, store)) = vault::take_loaded() else { return };
        let early = std::mem::replace(&mut self.passwords, contents.logins);
        let added = vault::merge(&mut self.passwords, early);
        let chosen = self.never_save.iter().any(|origin| !contents.never.contains(origin));
        for origin in contents.never { if !self.never_save.contains(&origin) { self.never_save.push(origin); } }
        self.vault = Some(store);
        if added > 0 || chosen { self.save_vault(); }
    }

    /// What Settings lists: names only. A password leaves this process only through `reveal`.
    pub(super) fn password_list(&self) -> String {
        json!({
            "passwords": self.passwords.iter().map(|p| json!({"origin": p.origin, "username": p.username})).collect::<Vec<_>>(),
            "neverSave": self.never_save,
            "passwordStore": self.vault.as_ref().map_or("unavailable", Store::label),
            "passwordStoreBusy": super::vault::busy(),
        }).to_string()
    }

    pub(super) fn reveal_password(&self, origin: &str, username: &str) -> Option<String> {
        let login = self.passwords.iter().find(|p| p.origin == origin && p.username == username)?;
        Some(json!({"revealed": {"origin": origin, "username": username, "password": login.password}}).to_string())
    }

    pub(super) fn edit_password(&mut self, origin: &str, username: &str, new_username: Option<String>, password: Option<String>) -> Option<()> {
        if new_username.as_ref().is_some_and(|u| u.len() > 512) || password.as_ref().is_some_and(|p| p.is_empty() || p.len() > 1024) { return None; }
        if let Some(name) = &new_username {
            if name != username && self.passwords.iter().any(|p| p.origin == origin && &p.username == name) { return None; }
        }
        let login = self.passwords.iter_mut().find(|p| p.origin == origin && p.username == username)?;
        if let Some(name) = new_username { login.username = name; }
        if let Some(password) = password { login.password = password; }
        self.save_vault();
        Some(())
    }

    /// A login typed in Settings. Refused: not an https site, an empty or overlong password, or a username the site already has.
    pub(super) fn add_password(&mut self, site: &str, username: String, password: String) -> Option<()> {
        let origin = typed_site(site)?;
        if username.len() > 512 || password.is_empty() || password.len() > 1024 { return None; }
        if self.passwords.iter().any(|p| p.origin == origin && p.username == username) { return None; }
        self.passwords.push(session::StoredPassword { origin, username, password });
        self.save_vault();
        Some(())
    }

    pub(super) fn delete_password(&mut self, origin: &str, username: &str) -> Option<()> {
        let before = self.passwords.len();
        self.passwords.retain(|p| !(p.origin == origin && p.username == username));
        (self.passwords.len() != before).then(|| self.save_vault())
    }

    pub(super) fn forget_never(&mut self, origin: &str) {
        self.never_save.retain(|o| o != origin);
        self.save_vault();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn typed_websites_become_https_origins() {
        assert_eq!(super::typed_site(" example.com ").as_deref(), Some("https://example.com"));
        assert_eq!(super::typed_site("https://Mail.Example.com:8443/login?x=1").as_deref(), Some("https://mail.example.com:8443"));
        assert_eq!(super::typed_site("localhost:28473").as_deref(), Some("https://localhost:28473"));
        assert_eq!(super::typed_site("http://example.com"), None);
        assert_eq!(super::typed_site("ftp://example.com"), None);
        assert_eq!(super::typed_site(""), None);
        assert_eq!(super::typed_site("not a site"), None);
    }

    use super::{login_fields, name_only};

    #[test]
    fn reads_the_name_page_of_a_split_sign_in() {
        assert_eq!(name_only(b"csrf=1&identifier=me%40a.test"), Some("me@a.test".into()));
        assert_eq!(name_only(b"email=me&password=x"), None);
        assert_eq!(name_only(b"q=search"), None);
        assert!(super::sign_in_address("https://a.test/api/v1/SignIn/start") && !super::sign_in_address("https://a.test/newsletter?next=/login"));
    }

    #[test]
    fn finds_sign_ins_but_not_sign_ups() {
        assert_eq!(login_fields(b"username=me%40a.test&password=s3cret&remember=on"), Some(("me@a.test".into(), "s3cret".into())));
        assert_eq!(login_fields(br#"{"user":{"email":"me@a.test","password":"s3cret"}}"#), Some(("me@a.test".into(), "s3cret".into())));
        assert_eq!(login_fields(br#"{"clientName":"web","email":"me@a.test","password":"p"}"#), Some(("me@a.test".into(), "p".into())));
        assert_eq!(login_fields(b"log=me&pwd=x&wp-submit=Log+In"), Some(("me".into(), "x".into())));
        assert_eq!(login_fields(b"pwd=x"), Some((String::new(), "x".into())));
        assert_eq!(login_fields(b"email=a&password=x&password_confirm=x"), None);
        assert_eq!(login_fields(b"q=search&page=2"), None);
        assert_eq!(login_fields(b"password="), None);
    }
}
