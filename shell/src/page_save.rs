// SPDX-License-Identifier: GPL-3.0-or-later
//! Save page as (one MHTML file) and Screenshot (the visible page, PNG), into the downloads folder.
use cef::*;
use std::{cell::RefCell, collections::BTreeMap, path::PathBuf};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Page, Screenshot }

thread_local! {
    /// (browser, message id) -> what was asked, its folder and file name, and the page.
    static PENDING: RefCell<BTreeMap<(i32, i32), (Kind, PathBuf, String, String)>> = const { RefCell::new(BTreeMap::new()) };
    static OBSERVERS: RefCell<BTreeMap<i32, Registration>> = const { RefCell::new(BTreeMap::new()) };
}

/// A file name from the page title: no path characters, not hidden, not too long.
fn file_name(title: &str, extension: &str) -> String {
    let clean: String = title.chars().map(|c| if c == '/' || c == '\\' || c.is_control() || c == ':' { ' ' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.').chars().take(120).collect::<String>();
    super::content_requests::sanitize_name(&format!("{}.{extension}", if clean.trim().is_empty() { "page" } else { clean.trim() }))
}

pub fn save(browser: &Browser, kind: Kind) -> Option<()> {
    // No folder set means downloads ask each time; these go to the desktop's own folder then.
    let dir = super::content_requests::default_dir().or_else(super::desktop::downloads_folder)?;
    let frame = browser.main_frame()?;
    let url = CefString::from(&frame.url()).to_string();
    if super::web_url(&url).is_none() && !url.starts_with("file://") { return None; }
    let title = browser.host().and_then(|h| h.visible_navigation_entry()).map(|e| CefString::from(&e.title()).to_string()).unwrap_or_default();
    let name = file_name(&title, if kind == Kind::Page { "mhtml" } else { "png" });
    let id = browser.identifier();
    let host = browser.host()?;
    if !OBSERVERS.with_borrow(|all| all.contains_key(&id)) {
        if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut SaveObserver::new())) {
            OBSERVERS.with_borrow_mut(|all| { all.insert(id, registration); });
        }
    }
    let mut params = dictionary_value_create()?;
    let method = match kind {
        Kind::Page => { params.set_string(Some(&"format".into()), Some(&"mhtml".into())); "Page.captureSnapshot" }
        Kind::Screenshot => { params.set_string(Some(&"format".into()), Some(&"png".into())); "Page.captureScreenshot" }
    };
    let message = host.execute_dev_tools_method(0, Some(&method.into()), Some(&mut params));
    (message != 0).then(|| PENDING.with_borrow_mut(|all| { all.insert((id, message), (kind, dir, name, url)); }))
}

wrap_dev_tools_message_observer! {
    struct SaveObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            let Some((kind, dir, name, url)) = PENDING.with_borrow_mut(|all| all.remove(&(browser.identifier(), message_id))) else { return };
            let failed = || super::asks::notice(browser, if kind == Kind::Page { "Couldn’t save this page" } else { "Couldn’t save the screenshot" },
                &format!("Nothing was written to {}. Check that the folder exists and has room.", dir.display()));
            if success == 0 { return failed(); }
            let data = result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())
                .and_then(|v| v["data"].as_str().map(str::to_owned));
            let bytes = match (kind, data) {
                (Kind::Page, Some(text)) => text.into_bytes(),
                (Kind::Screenshot, Some(b64)) => { let Some(bytes) = super::extensions::base64_decode(&b64) else { return failed() }; bytes }
                _ => return failed(),
            };
            // Named only now: two quick screenshots must not pick the same free name.
            let _ = std::fs::create_dir_all(&dir);
            let path = super::content_requests::collision_path(&dir, &name, |_| false);
            if std::fs::write(&path, &bytes).is_err() { return failed(); }
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            super::content_requests::record_saved(name, url, path, bytes.len() as i64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_make_safe_file_names() {
        assert_eq!(file_name("a/b: c", "png"), "a b  c.png");
        assert_eq!(file_name("  ..hidden", "mhtml"), "hidden.mhtml");
        assert_eq!(file_name("", "png"), "page.png");
        let long = file_name(&"😀".repeat(150), "mhtml");
        assert!(long.len() <= 255 && long.ends_with("😀.mhtml"), "{}", long.len());
    }
}
