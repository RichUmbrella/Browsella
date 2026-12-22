// SPDX-License-Identifier: GPL-3.0-or-later
use cef::{rc::*, wrapper::byte_read_handler::{ByteReadHandler, ByteStream}, *};
use std::{cell::RefCell, collections::BTreeMap, sync::{Arc, LazyLock, Mutex}};

pub const READER: &str = "browsella://reader/";
static ARTICLES: LazyLock<Mutex<BTreeMap<i32, Arc<[u8]>>>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

// The reader, drawn over its tab's page inside the browser window, and whether it is showing.
thread_local! { static OVERLAY: RefCell<Option<(OverlayController, std::cell::Cell<i32>)>> = const { RefCell::new(None) }; }
thread_local! { static READER_VIEW: RefCell<Option<BrowserView>> = const { RefCell::new(None) }; }
thread_local! { static READER_TAB: std::cell::Cell<i32> = const { std::cell::Cell::new(-1) }; }
thread_local! { static READER_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

pub fn open_tab() -> Option<i32> {
    let tab = READER_TAB.with(|c| c.get());
    let open = OVERLAY.with_borrow(|slot| slot.is_some());
    (tab >= 0 && open).then_some(tab)
}

/// Keys go to the reader, not to the page it covers. False when `tab` shows its page.
pub fn take_keyboard(tab: Option<i32>) -> bool {
    if tab.is_none() || open_tab() != tab { return false; }
    let Some(reader) = READER_VIEW.with_borrow(Option::clone) else { return false };
    reader.request_focus();
    if let Some(host) = reader.browser().and_then(|b| b.host()) { host.set_focus(1); }
    true
}

pub fn close() -> bool {
    READER_TAB.with(|c| c.set(-1));
    let overlay = OVERLAY.with_borrow_mut(Option::take);
    READER_VIEW.with_borrow_mut(Option::take);
    if let Some((overlay, _)) = overlay {
        overlay.destroy();
        true
    } else { false }
}

/// Covers its tab's page (`page`: the active tab and its bounds), hidden on other tabs.
pub fn place(page: Option<(i32, Rect)>, raise: bool) {
    let tab = READER_TAB.with(|c| c.get());
    OVERLAY.with(|cell| { let Ok(slot) = cell.try_borrow() else { return }; let Some((overlay, shown)) = slot.as_ref() else { return };
        let on = page.filter(|(active, _)| *active == tab);
        if let Some((_, rect)) = &on { let now = overlay.bounds();
            if (now.x, now.y, now.width, now.height) != (rect.x, rect.y, rect.width, rect.height) { overlay.set_bounds(Some(rect)); } }
        let visible = on.is_some() as i32;
        if raise || shown.replace(visible) != visible { overlay.set_visible(visible); }
    });
}

wrap_task! {
    struct CloseReader;
    impl Task { fn execute(&self) { close(); refocus(); } }
}

pub fn owns(browser: i32) -> bool {
    ARTICLES.lock().is_ok_and(|articles| articles.contains_key(&browser))
}

pub fn article_stream(browser: i32) -> Option<StreamReader> {
    let bytes = ARTICLES.lock().ok()?.get(&browser)?.as_ref().to_vec();
    let mut handler = ByteReadHandler::new(Arc::new(Mutex::new(ByteStream::new(bytes))));
    stream_reader_create_for_handler(Some(&mut handler))
}

fn current_theme() -> &'static str {
    match super::START_THEME.load(std::sync::atomic::Ordering::Relaxed) {
        1 => "sepia",
        2 => "gray",
        3 => "night",
        4 => "midnight",
        _ => "light",
    }
}

pub fn render_reader(root: &std::path::Path) -> Option<StreamReader> {
    let template = std::fs::read_to_string(root.join("reader.html")).ok()?;
    let html = template.replace(
        "<html lang=\"en\">",
        &format!("<html lang=\"en\" data-theme=\"{}\">", current_theme()),
    );
    let mut handler = ByteReadHandler::new(Arc::new(Mutex::new(ByteStream::new(html.into_bytes()))));
    stream_reader_create_for_handler(Some(&mut handler))
}

pub fn remember(reader: BrowserView) {
    READER_VIEW.with_borrow_mut(|slot| *slot = Some(reader));
}

pub fn set_theme(theme: &str) {
    let reader = READER_VIEW.with_borrow(|slot| slot.clone());
    let Some(reader) = reader else { return };
    let Some(browser) = reader.browser() else { return };
    let Some(frame) = browser.main_frame() else { return };
    let encoded = serde_json::to_string(theme).unwrap_or_else(|_| "\"light\"".into());
    let script = format!(
        "document.documentElement.dataset.theme = {encoded}; window.dispatchEvent(new Event('browsella-theme'));"
    );
    let script = CefString::from(script.as_str());
    frame.execute_java_script(Some(&script), None, 0);
}

/// The reader opened, or was closed by the user: it, or its page, takes the keyboard.
fn refocus() { post_delayed_task(ThreadId::UI, Some(&mut super::Refocus::new()), 30); }

pub fn open(browser: &Browser) -> Option<()> {
    // Toggle only for the same tab; a different tab replaces the reader.
    if open_tab() == Some(browser.identifier()) { close(); refocus(); return Some(()); }
    close();
    let frame = browser.main_frame()?;
    let url = CefString::from(&frame.url()).to_string();
    super::web_url(&url)?;
    frame.source(Some(&mut ArticleSource::new(browser.identifier(), url)));
    Some(())
}

wrap_string_visitor! {
    struct ArticleSource { tab: i32, url: String }
    impl CefStringVisitor {
        fn visit(&self, source: Option<&CefString>) {
            let Some(source) = source else { return };
            let current = super::peek(|shell| shell.as_ref().and_then(|shell| {
                let active = shell.tabs.get(shell.active)?.browser()?;
                let url = CefString::from(&active.main_frame()?.url()).to_string();
                Some(active.identifier() == self.tab && url == self.url)
            })).unwrap_or(false);
            if !current { return; }
            let mut source = source.to_string();
            // Too big to extract: the reader opens anyway and says it could not read the page.
            if source.len() > 2 * 1024 * 1024 { source.clear(); }
            let Ok(json) = serde_json::to_vec(&serde_json::json!({"html": source})) else { return };
            close();
            READER_TAB.with(|c| c.set(self.tab));
            READER_GEN.with(|c| c.set(c.get() + 1));
            let reader = super::view(READER, ReaderClient::new(json.into()), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
            let Some(window) = super::peek(|slot| slot.as_ref().map(|shell| shell.window.clone())) else { return };
            let Some(overlay) = window.add_overlay_view(Some(&mut View::from(&reader)), DockingMode::CUSTOM, 1) else { return };
            remember(reader.clone());
            OVERLAY.with_borrow_mut(|slot| *slot = Some((overlay, (-1).into())));
            super::peek(|slot| { if let Some(shell) = slot { shell.layout_views(); } });
            refocus();
        }
    }
}

wrap_request_handler! {
    struct ReaderNavigation;
    impl RequestHandler {
        fn on_before_browse(&self, _b: Option<&mut Browser>, frame: Option<&mut Frame>,
                            request: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            let permitted = frame.is_some_and(|frame| frame.is_main() != 0)
                && request.is_some_and(|request| CefString::from(&request.url()).to_string() == READER);
            (!permitted) as i32
        }
    }
}

wrap_life_span_handler! {
    struct ReaderLife { article: Arc<[u8]> }
    impl LifeSpanHandler {
        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 {
            // Exit or Esc (window.close()): remove the reader. Left alone, CEF would close the browser window.
            if super::CLOSE_ATTEMPTS.load(std::sync::atomic::Ordering::Relaxed) > 0 { return 0; }
            post_task(ThreadId::UI, Some(&mut CloseReader::new()));
            1
        }
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                if let Ok(mut articles) = ARTICLES.lock() { articles.insert(browser.identifier(), self.article.clone()); }
            }
        }
        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                if let Ok(mut articles) = ARTICLES.lock() { articles.remove(&browser.identifier()); }
            }
        }
    }
}

wrap_client! {
    struct ReaderClient { article: Arc<[u8]> }
    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(ReaderLife::new(self.article.clone())) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(ReaderNavigation::new()) }
    }
}

