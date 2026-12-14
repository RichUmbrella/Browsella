// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures for the tab hover cards. A hidden tab draws nothing, so the picture is taken while
//! the tab is on screen: when the pointer moves onto the tab strip (about to leave the tab) and
//! every half minute. Kept in memory only, dropped with the tab.
use cef::{rc::*, *};
use std::{cell::{Cell, RefCell}, collections::BTreeMap};

/// Ticks of `PipWatch` (2 s) between background pictures.
const EVERY_TICKS: u32 = 15;

thread_local! {
    static PICTURES: RefCell<BTreeMap<i32, String>> = const { RefCell::new(BTreeMap::new()) };
    static PENDING: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    static OBSERVERS: RefCell<BTreeMap<i32, Registration>> = const { RefCell::new(BTreeMap::new()) };
    static TICKS: Cell<u32> = const { Cell::new(0) };
}

/// The last picture of tab `id`, as a `data:` URL.
pub fn picture(id: i32) -> Option<String> { PICTURES.with_borrow(|all| all.get(&id).cloned()) }

/// Performance-saving mode came on: old pictures would only go stale.
pub fn clear() { PICTURES.with_borrow_mut(BTreeMap::clear); }

pub fn forget(id: i32) {
    PICTURES.with_borrow_mut(|all| { all.remove(&id); });
    OBSERVERS.with_borrow_mut(|all| { all.remove(&id); });
}

/// Every `EVERY_TICKS`th call takes a picture of `browser` (the tab on screen).
pub fn tick(browser: &Browser) {
    let n = TICKS.get() + 1;
    TICKS.set(n % EVERY_TICKS);
    if n == EVERY_TICKS { capture(browser); }
}

/// Takes a picture of `browser`, which must be on screen; the answer arrives in `PictureObserver`.
pub fn capture(browser: &Browser) {
    if super::tab_freezer::saver() { return; }
    let url = browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default();
    // Only web pages and files: the start page and Browsella's own pages have nothing to show.
    if !["http://", "https://", "file://"].iter().any(|scheme| url.starts_with(scheme)) { return; }
    let id = browser.identifier();
    let Some(host) = browser.host() else { return };
    if !OBSERVERS.with_borrow(|all| all.contains_key(&id)) {
        if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut PictureObserver::new())) {
            OBSERVERS.with_borrow_mut(|all| { all.insert(id, registration); });
        }
    }
    let Some(mut params) = dictionary_value_create() else { return };
    params.set_string(Some(&"format".into()), Some(&"jpeg".into()));
    params.set_int(Some(&"quality".into()), 55);
    params.set_bool(Some(&"optimizeForSpeed".into()), 1);
    let message = host.execute_dev_tools_method(0, Some(&"Page.captureScreenshot".into()), Some(&mut params));
    if message != 0 { PENDING.set(Some((id, message))); }
}

wrap_dev_tools_message_observer! {
    struct PictureObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            let id = browser.identifier();
            if PENDING.get() != Some((id, message_id)) { return; }
            PENDING.set(None);
            if success == 0 { return; }
            let data = result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())
                .and_then(|v| v.get("data").and_then(serde_json::Value::as_str).map(str::to_owned));
            // shortcut: full-size JPEG (~100 KB a tab), downscale in the capture if many tabs make memory matter.
            if let Some(data) = data { PICTURES.with_borrow_mut(|all| { all.insert(id, format!("data:image/jpeg;base64,{data}")); }); }
        }
    }
}
