// SPDX-License-Identifier: GPL-3.0-or-later
use cef::{rc::*, wrapper::byte_read_handler::{ByteReadHandler, ByteStream}, *};
use std::{cell::RefCell, collections::BTreeMap, sync::{Arc, LazyLock, Mutex}};

pub const READER: &str = "browsella://reader/";
static ARTICLES: LazyLock<Mutex<BTreeMap<i32, Arc<[u8]>>>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

thread_local! { static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) }; }
thread_local! { static READER_VIEW: RefCell<Option<BrowserView>> = const { RefCell::new(None) }; }
thread_local! { static READER_TAB: std::cell::Cell<i32> = const { std::cell::Cell::new(-1) }; }
thread_local! { static READER_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

pub fn open_tab() -> Option<i32> {
    let tab = READER_TAB.with(|c| c.get());
    let open = WINDOW.with_borrow(|slot| slot.is_some());
    (tab >= 0 && open).then_some(tab)
}

pub fn close() -> bool {
    READER_TAB.with(|c| c.set(-1));
    let window = WINDOW.with_borrow_mut(Option::take);
    if let Some(window) = window {
        window.close();
        true
    } else { false }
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

pub fn forget(generation: u64) {
    // A replaced reader's late destroy must not clear the new reader.
    if READER_GEN.with(|c| c.get()) != generation { return; }
    READER_TAB.with(|c| c.set(-1));
    READER_VIEW.with_borrow_mut(Option::take);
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

pub fn open(browser: &Browser) -> Option<()> {
    // Toggle only for the same tab; a different tab replaces the reader.
    if open_tab() == Some(browser.identifier()) { close(); return Some(()); }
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
            let current = super::SHELL.with_borrow(|shell| shell.as_ref().and_then(|shell| {
                let active = shell.tabs.get(shell.active)?.browser()?;
                let url = CefString::from(&active.main_frame()?.url()).to_string();
                Some(active.identifier() == self.tab && url == self.url)
            })).unwrap_or(false);
            if !current { return; }
            let source = source.to_string();
            if source.len() > 2 * 1024 * 1024 { return; }
            let Ok(json) = serde_json::to_vec(&serde_json::json!({"html": source})) else { return };
            close();
            READER_TAB.with(|c| c.set(self.tab));
            let generation = READER_GEN.with(|c| { let v = c.get() + 1; c.set(v); v });
            window_create_top_level(Some(&mut ReaderWindow::new(json.into(), generation)));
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

wrap_window_delegate! {
    struct ReaderWindow { article: Arc<[u8]>, generation: u64 }
    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size { Size { width: 880, height: 760 } }
        fn minimum_size(&self, _view: Option<&mut View>) -> Size { Size { width: 440, height: 360 } }
    }
    impl PanelDelegate {}
    impl WindowDelegate {
        fn linux_window_properties(&self, _window: Option<&mut Window>, properties: Option<&mut LinuxWindowProperties>) -> i32 {
            if let Some(p) = properties {
                // Group with the window that opened it (an installed app's
                // Reader belongs under that app's icon).
                let class = crate::app_window_class();
                p.wayland_app_id = class.as_str().into();
                p.wm_class_class = class.as_str().into();
                p.wm_class_name = class.as_str().into();
                p.wm_role_name = "browsella".into();
                1
            } else { 0 }
        }
        fn window_runtime_style(&self) -> RuntimeStyle { RuntimeStyle::ALLOY }
        fn can_resize(&self, _w: Option<&mut Window>) -> i32 { 1 }
        fn can_close(&self, _w: Option<&mut Window>) -> i32 { 1 }
        fn can_minimize(&self, _w: Option<&mut Window>) -> i32 { 1 }
        fn can_maximize(&self, _w: Option<&mut Window>) -> i32 { 1 }
        fn on_window_created(&self, window: Option<&mut Window>) {
            if let Some(window) = window {
                if let Some(mut icon) = super::window_icon_image() { window.set_window_icon(Some(&mut icon)); }
                if let Some(mut icon) = super::window_icon_image() { window.set_window_app_icon(Some(&mut icon)); }
                WINDOW.with_borrow_mut(|slot| *slot = Some(window.clone()));
                let reader = super::view(READER, ReaderClient::new(self.article.clone()), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
                remember(reader.clone());
                window.set_to_fill_layout();
                window.add_child_view(Some(&mut View::from(&reader)));
                window.set_title(Some(&"Browsella Reader".into()));
                // Fit and centre on the browser window, not the screen.
                let parent = super::SHELL.with_borrow(|slot| slot.as_ref().map(|sh| sh.window.bounds()));
                match parent {
                    Some(p) if p.width > 0 && p.height > 0 => {
                        let (w, h) = ((p.width * 9 / 10).clamp(440, 880), (p.height * 9 / 10).clamp(360, 760));
                        window.set_bounds(Some(&Rect { x: p.x + (p.width - w) / 2, y: p.y + (p.height - h) / 2, width: w, height: h }));
                    }
                    _ => window.center_window(Some(&Size { width: 880, height: 760 })),
                }
                // Reader toggle follows the user's binding (default Ctrl+Alt+R);
                // Escape always closes as a fallback if the page JS misses it.
                let binding = super::SHELL.with_borrow(|slot| slot.as_ref()
                    .and_then(|sh| sh.shortcuts.get("reader").cloned()))
                    .and_then(|combo| super::accelerator(&combo));
                match binding {
                    Some(acc) => { window.set_accelerator(1, acc.key, acc.shift as i32, acc.ctrl as i32, acc.alt as i32, 1); }
                    None => { window.set_accelerator(1, i32::from(b'R'), 0, 1, 1, 1); }
                }
                window.set_accelerator(2, 27, 0, 0, 0, 1);
                window.show();
                reader.request_focus();
            }
        }
        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            if READER_GEN.with(|c| c.get()) == self.generation {
                WINDOW.with_borrow_mut(|slot| { slot.take(); });
            }
            forget(self.generation);
        }
        fn on_accelerator(&self, window: Option<&mut Window>, command: i32) -> i32 {
            if command != 1 && command != 2 { return 0; }
            if let Some(window) = window { window.close(); }
            1
        }
    }
}
