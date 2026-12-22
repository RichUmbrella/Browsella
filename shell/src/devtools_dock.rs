// SPDX-License-Identifier: GPL-3.0-or-later
//! Developer tools docked under the page: Chromium's own DevTools frontend in an Alloy view of ours
//! (CEF only docks its native DevTools in a Chrome-style window of their own). The renderer gives
//! that page the `DevToolsHost` a real Chromium embedder would, sending its calls here through the
//! message router; protocol traffic goes to the inspected tab with `send_dev_tools_message`.
use cef::{rc::*, wrapper::message_router::*, *};
use serde_json::{json, Value};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, path::PathBuf, sync::{Arc, Mutex}};

/// Marked as ours: CEF gives every devtools:// page a native `DevToolsHost`, wired to nothing outside its own DevTools window.
pub const FRONTEND: &str = "devtools://devtools/bundled/devtools_app.html#browsella-dock";
/// The frontend's message ids, moved above the ones the shell's own DevTools callers use.
const SHIFT: i64 = 1 << 30; // protocol ids are 32-bit
/// A DOM.getNodeForLocation of ours, for Inspect: its reply reveals the node in the frontend.
const LOCATE: i64 = SHIFT - 7;
/// Share of the page area the tools take.
const DEFAULT_SHARE: f64 = 0.42;

struct Dock {
    inspected: i32,
    view: BrowserView,
    overlay: OverlayController,
    _observer: Option<Registration>,
    shown: Cell<i32>,
    placed: Cell<bool>,
    loaded: Cell<bool>,
    /// Inspect at this point (page DIP) once the frontend is up.
    inspect_at: Cell<Option<(i32, i32)>>,
}

thread_local! {
    static DOCK: RefCell<Option<Dock>> = const { RefCell::new(None) };
    /// What the frontend switched on in the tab's (shared) DevTools session, undone on close:
    /// enabling a domain twice sends nothing, so the next tools would start blank.
    static ENABLED: RefCell<std::collections::BTreeSet<String>> = const { RefCell::new(std::collections::BTreeSet::new()) };
    static SESSIONS: RefCell<std::collections::BTreeSet<String>> = const { RefCell::new(std::collections::BTreeSet::new()) };
    static SHARE: Cell<f64> = const { Cell::new(DEFAULT_SHARE) };
}
static PREFS: Mutex<Option<(PathBuf, BTreeMap<String, String>)>> = Mutex::new(None);

pub fn configure(profile: PathBuf) {
    let path = profile.join("devtools-preferences.json");
    let saved = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    if let Ok(mut prefs) = PREFS.lock() { *prefs = Some((path, saved)); }
}

/// The tab the tools are open for.
pub fn inspected() -> Option<i32> { DOCK.with_borrow(|dock| dock.as_ref().map(|d| d.inspected)) }

/// The tools' browser: only it may use the bridge.
fn frontend_id() -> Option<i32> { DOCK.with_borrow(|dock| dock.as_ref()?.view.browser().map(|b| b.identifier())) }

/// Height the tools take below tab `id` in a page area `page_h` tall (with the 2 px gap), if docked there.
pub fn height(id: i32, page_h: i32) -> Option<i32> {
    (inspected() == Some(id) && page_h > 160).then(|| ((f64::from(page_h) * SHARE.with(Cell::get)).round() as i32).clamp(80, page_h - 80) + 2)
}

/// Layout calls these round placing the tabs: `place` for the docked tab when it shows, then `finish`.
pub fn begin() { DOCK.with_borrow(|dock| if let Some(d) = dock { d.placed.set(false); }); }
pub fn place(rect: Rect) {
    DOCK.with_borrow(|dock| {
        let Some(d) = dock else { return };
        let now = d.overlay.bounds();
        if (now.x, now.y, now.width, now.height) != (rect.x, rect.y, rect.width, rect.height) { d.overlay.set_bounds(Some(&rect)); }
        d.placed.set(true);
    });
}
pub fn finish(raise: bool) {
    DOCK.with(|cell| {
        let Ok(dock) = cell.try_borrow() else { return };
        let Some(d) = dock.as_ref() else { return };
        let visible = d.placed.get() as i32;
        if raise || d.shown.replace(visible) != visible { d.overlay.set_visible(visible); }
    });
}

/// Open the tools for `browser` (or close them if they are open for it), inspecting `at` if given.
pub fn toggle(browser: &Browser, at: Option<(i32, i32)>) {
    let id = browser.identifier();
    if inspected() == Some(id) {
        if let Some(at) = at { return inspect(at); }
        close();
        post_delayed_task(ThreadId::UI, Some(&mut super::Refocus::new()), 30);
        return;
    }
    close();
    let Some(host) = browser.host() else { return };
    let Some(window) = super::peek(|slot| slot.as_ref().map(|shell| shell.window.clone())) else { return };
    let router = BrowserSideRouter::new(MessageRouterConfig::default());
    router.add_handler(Arc::new(Bridge), false);
    let view = super::view(FRONTEND, DevtoolsClient::new(router), RuntimeStyle::ALLOY, ChromeToolbarType::NONE);
    let Some(overlay) = window.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 1) else { return };
    overlay.set_visible(0);
    let observer = host.add_dev_tools_message_observer(Some(&mut Relay::new(id)));
    DOCK.with_borrow_mut(|dock| *dock = Some(Dock {
        inspected: id, view, overlay, _observer: observer, shown: Cell::new(0), placed: Cell::new(false), loaded: Cell::new(false),
        inspect_at: Cell::new(at),
    }));
    relayout();
}

/// `toggle`, from a command (the shell is busy until it returns).
pub fn toggle_later(browser: &Browser) { post_task(ThreadId::UI, Some(&mut ToggleLater::new(browser.clone()))); }

wrap_task! {
    struct ToggleLater { browser: Browser }
    impl Task { fn execute(&self) { toggle(&self.browser, None); } }
}

pub fn close() { if remove() { relayout(); } }

fn remove() -> bool {
    let enabled = ENABLED.with_borrow_mut(std::mem::take);
    let sessions = SESSIONS.with_borrow_mut(std::mem::take);
    if inspected().is_some() {
        let id = || json!(SHIFT - 100);
        for domain in enabled { send(&json!({"id": id(), "method": format!("{domain}.disable")})); }
        send(&json!({"id": id(), "method": "Emulation.clearDeviceMetricsOverride"}));
        send(&json!({"id": id(), "method": "Target.setAutoAttach", "params": {"autoAttach": false, "waitForDebuggerOnStart": false}}));
        for session in sessions { send(&json!({"id": id(), "method": "Target.detachFromTarget", "params": {"sessionId": session}})); }
    }
    let Some(dock) = DOCK.with_borrow_mut(Option::take) else { return false };
    dock.overlay.set_visible(0);
    dock.overlay.destroy();
    true
}

/// Tab `id` is closing (the shell is busy: its layout follows by itself): its tools go with it.
pub fn tab_closed(id: i32) { if inspected() == Some(id) { remove(); } }

fn relayout() { super::peek(|slot| if let Some(shell) = slot { shell.layout_views(); }); }

fn inspected_host() -> Option<BrowserHost> {
    let id = inspected()?;
    super::peek(|slot| slot.as_ref()?.tabs.iter().filter_map(|t| t.browser()).find(|b| b.identifier() == id)?.host())
}

fn to_frontend(script: &str) {
    let frame = DOCK.with_borrow(|dock| dock.as_ref()?.view.browser()?.main_frame());
    if let Some(frame) = frame { frame.execute_java_script(Some(&script.into()), None, 0); }
}

/// A backend message for the frontend (`message` is CDP JSON).
fn dispatch(message: &str) {
    if let Ok(quoted) = serde_json::to_string(message) { to_frontend(&format!("DevToolsAPI.dispatchMessage({quoted})")); }
}

fn send(message: &Value) {
    if let (Some(host), Ok(text)) = (inspected_host(), serde_json::to_vec(message)) { host.send_dev_tools_message(Some(&text)); }
}

fn inspect((x, y): (i32, i32)) {
    send(&json!({"id": LOCATE, "method": "DOM.getNodeForLocation", "params": {"x": x, "y": y, "includeUserAgentShadowDOM": false}}));
}

/// The frontend's call to its embedder: `{id, method, params}`; answers with `embedderMessageAck`.
fn embedder(message: &str) {
    let Ok(call) = serde_json::from_str::<Value>(message) else { return };
    let id = call["id"].as_i64().unwrap_or(0);
    let params = call["params"].as_array().cloned().unwrap_or_default();
    let text = |i: usize| params.get(i).and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut result = Value::Null;
    let prefs = |change: &dyn Fn(&mut BTreeMap<String, String>) -> Value| -> Value {
        let Ok(mut slot) = PREFS.lock() else { return Value::Null };
        let (path, prefs) = slot.get_or_insert_with(Default::default);
        let before = prefs.clone();
        let out = change(prefs);
        if *prefs != before && !path.as_os_str().is_empty() {
            if let Ok(text) = serde_json::to_string(&*prefs) { let _ = std::fs::write(&*path, text); }
        }
        out
    };
    match call["method"].as_str().unwrap_or_default() {
        "dispatchProtocolMessage" => {
            let Ok(mut message) = serde_json::from_str::<Value>(&text(0)) else { return };
            if let Some(n) = message["id"].as_i64() { message["id"] = json!(n + SHIFT); }
            if message.get("sessionId").is_none() {
                if let Some(domain) = message["method"].as_str().and_then(|m| m.strip_suffix(".enable")) {
                    ENABLED.with_borrow_mut(|on| on.insert(domain.to_owned()));
                }
            }
            send(&message);
        }
        "loadCompleted" => {
            DOCK.with_borrow(|dock| if let Some(d) = dock { d.loaded.set(true); });
            if let Some(at) = DOCK.with_borrow(|dock| dock.as_ref()?.inspect_at.take()) {
                // The frontend asks for the document first; inspect once it has.
                post_delayed_task(ThreadId::UI, Some(&mut InspectLater::new(at.0, at.1)), 900);
            }
        }
        "getPreferences" => result = prefs(&|p| json!(p)),
        "getPreference" => { let name = text(0); result = prefs(&|p| p.get(&name).map_or(Value::Null, |v| json!(v))); }
        "setPreference" => { let (name, value) = (text(0), text(1)); prefs(&|p| { p.insert(name.clone(), value.clone()); Value::Null }); }
        "removePreference" => { let name = text(0); prefs(&|p| { p.remove(&name); Value::Null }); }
        "clearPreferences" => { prefs(&|p| { p.clear(); Value::Null }); }
        "getHostConfig" => result = json!({}),
        "getSyncInformation" => result = json!({"isSyncActive": false, "arePreferencesSynced": false}),
        "canShowSurvey" => result = json!({"canShowSurvey": false}),
        // shortcut: no network loads for the tools (source maps, "Save as HAR" imports); they show as unavailable. Fetch through the profile if missed.
        "loadNetworkResource" | "dispatchHttpRequest" => result = json!({"statusCode": 404, "netError": -2, "netErrorName": "net::ERR_FAILED"}),
        "closeWindow" => { post_task(ThreadId::UI, Some(&mut CloseDock::new())); }
        "openInNewTab" => {
            let url = text(0);
            if super::web_url(&url).is_some() {
                if let Some(opener) = inspected() {
                    super::defer(super::Pending::OpenPopupTab { url, made: None, foreground: true, current: false, opener });
                }
            }
        }
        _ => {}
    }
    if id > 0 {
        if let Ok(result) = serde_json::to_string(&result) { to_frontend(&format!("DevToolsAPI.embedderMessageAck({id},{result})")); }
    }
}

wrap_task! {
    struct InspectLater { x: i32, y: i32 }
    impl Task { fn execute(&self) { inspect((self.x, self.y)); } }
}

wrap_task! {
    struct CloseDock;
    impl Task { fn execute(&self) { close(); } }
}

wrap_dev_tools_message_observer! {
    // Everything the inspected page's DevTools agent says: events and the frontend's replies go to the frontend.
    struct Relay { inspected: i32 }
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> i32 {
            let Some(text) = message.and_then(|m| std::str::from_utf8(m).ok()) else { return 0 };
            if inspected() != Some(self.inspected) { return 0; }
            // Replies start `{"id":N,`; events have no top-level id.
            let Some(rest) = text.strip_prefix("{\"id\":") else {
                if text.starts_with("{\"method\":\"Target.attachedToTarget\"") {
                    let session = serde_json::from_str::<Value>(text).ok().and_then(|v| v["params"]["sessionId"].as_str().map(str::to_owned));
                    if let Some(session) = session { SESSIONS.with_borrow_mut(|all| all.insert(session)); }
                }
                dispatch(text);
                return 0;
            };
            let Some((n, tail)) = reply_id(rest) else { return 0 };
            if n == LOCATE {
                let node = serde_json::from_str::<Value>(text).ok().and_then(|v| v["result"]["backendNodeId"].as_i64());
                if let Some(node) = node { dispatch(&json!({"method": "Overlay.inspectNodeRequested", "params": {"backendNodeId": node}}).to_string()); }
            } else if n >= SHIFT {
                dispatch(&format!("{{\"id\":{}{tail}", n - SHIFT));
            }
            0
        }
    }
}

struct Bridge;
impl BrowserSideHandler for Bridge {
    fn on_query_str(&self, browser: Option<Browser>, frame: Option<Frame>, _query_id: i64, request: &str,
                    persistent: bool, callback: Arc<Mutex<dyn BrowserSideCallback>>) -> bool {
        let ours = browser.is_some_and(|b| Some(b.identifier()) == frontend_id())
            && frame.is_some_and(|f| f.is_main() != 0 && CefString::from(&f.url()).to_string().starts_with("devtools://devtools/"));
        if !ours || persistent { return false; }
        let Ok(call) = serde_json::from_str::<Value>(request) else { return false };
        if call["type"] != "devtools" { return false; }
        embedder(call["message"].as_str().unwrap_or_default());
        if let Ok(callback) = callback.lock() { callback.success_str(""); }
        true
    }
}

wrap_request_handler! {
    struct DevtoolsNavigation { router: Arc<BrowserSideRouter> }
    impl RequestHandler {
        fn on_before_browse(&self, b: Option<&mut Browser>, frame: Option<&mut Frame>,
                            request: Option<&mut Request>, _gesture: i32, _redirect: i32) -> i32 {
            // Only the frontend itself: links it shows open as tabs (openInNewTab).
            let main = frame.as_deref().is_some_and(|f| f.is_main() != 0);
            let url = request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default();
            if main && !url.starts_with("devtools://devtools/") { return 1; }
            self.router.on_before_browse(b.cloned(), frame.cloned());
            0
        }
    }
}

wrap_life_span_handler! {
    struct DevtoolsLife { router: Arc<BrowserSideRouter> }
    impl LifeSpanHandler {
        fn do_close(&self, _browser: Option<&mut Browser>) -> i32 { 0 }
        fn on_before_close(&self, browser: Option<&mut Browser>) { self.router.on_before_close(browser.cloned()); }
    }
}

wrap_client! {
    struct DevtoolsClient { router: Arc<BrowserSideRouter> }
    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(DevtoolsLife::new(self.router.clone())) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(DevtoolsNavigation::new(self.router.clone())) }
        fn on_process_message_received(&self, b: Option<&mut Browser>, f: Option<&mut Frame>, source: ProcessId, m: Option<&mut ProcessMessage>) -> i32 {
            if b.as_deref().map(|b| b.identifier()) != frontend_id() { return 0; }
            self.router.on_process_message_received(b.cloned(), f.cloned(), source, m.cloned()) as i32
        }
    }
}

/// The renderer half: a `DevToolsHost` for the frontend in our view, in place of CEF's unwired one.
pub const HOST_SCRIPT: &str = r#"(()=>{if(typeof cefQuery!=='function')return;
const send=s=>cefQuery({request:JSON.stringify({type:'devtools',message:s}),persistent:false,onSuccess(){},onFailure(){}});
const host={sendMessageToEmbedder:send,platform:()=>'linux',isHostedMode:()=>false,zoomFactor:()=>1,
isolatedFileSystem:()=>null,upgradeDraggedFileSystemPermissions(){},showContextMenuAtPoint(){},
copyText(t){const a=document.createElement('textarea');a.value=String(t);document.body.append(a);a.select();document.execCommand('copy');a.remove()}};
// CEF sets its own (unwired) host after this runs: keep ours.
Object.defineProperty(window,'DevToolsHost',{get:()=>host,set(){},configurable:false});
// DevTools hides its own Close button unless it docks itself (which reserves room for the page we place ourselves): show it.
let tries=0;const reveal=()=>{const walk=r=>{for(const e of r.querySelectorAll('*')){if(e.classList.contains('close-devtools'))return e;const f=e.shadowRoot&&walk(e.shadowRoot);if(f)return f}};
const b=document.body&&walk(document);if(!b){if(++tries<120)setTimeout(reveal,250);return}
const show=()=>b.classList.contains('hidden')&&b.classList.remove('hidden');show();new MutationObserver(show).observe(b,{attributeFilter:['class']})};reveal();})()"#;

/// A reply's id and what follows it, from the text after `{"id":`.
fn reply_id(rest: &str) -> Option<(i64, &str)> {
    let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    Some((rest[..digits].parse().ok()?, &rest[digits..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontend_replies_get_their_own_ids_back() {
        let reply = format!("{{\"id\":{},\"result\":{{}}}}", SHIFT + 5);
        let (n, tail) = reply_id(reply.strip_prefix("{\"id\":").unwrap()).unwrap();
        assert_eq!((n - SHIFT, tail), (5, ",\"result\":{}}"));
        assert!(reply_id("x").is_none());
        assert!(SHIFT + 1_000_000 < i64::from(i32::MAX), "protocol ids are 32-bit");
    }
}
