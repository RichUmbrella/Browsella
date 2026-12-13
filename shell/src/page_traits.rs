// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-page traits that decide which adaptive address-bar buttons show:
//! whether the page links a web app manifest (Install app) and whether it
//! looks like an article (Reader). Probed once per main-frame load over
//! DevTools `Runtime.evaluate`, like `tab_freezer`'s busy probe, so no
//! script or bridge is exposed to the page.

use cef::{rc::*, *};
use std::{cell::RefCell, collections::BTreeMap, time::{Duration, Instant}};

// Article test in the spirit of Readability's isProbablyReaderable: a few
// substantial paragraphs and enough prose in the main content.
const PROBE: &str = "(()=>{const m=!!document.querySelector('link[rel~=\"manifest\"][href]');\
const meta=n=>{const e=document.querySelector('meta[name=\"'+n+'\"]');return e?(e.content||''):'';};\
const icons=[...document.querySelectorAll('link[rel~=\"icon\"][href],link[rel~=\"apple-touch-icon\"][href],link[rel~=\"apple-touch-icon-precomposed\"][href]')]\
.slice(0,32).map(l=>[l.href,l.rel||'',l.getAttribute('sizes')||'',l.type||'']);\
const info={title:document.title||'',appName:meta('application-name')||meta('apple-mobile-web-app-title'),themeColor:meta('theme-color'),icons};\
const root=document.querySelector('article,main,[role=main]')||document.body;\
if(!root)return [m,false,info];const ps=[...root.querySelectorAll('p')].filter(p=>(p.textContent||'').trim().length>=80);\
const words=ps.reduce((n,p)=>n+(p.textContent||'').split(/\\s+/).length,0);return [m,ps.length>=3&&words>=250,info];})()";

#[derive(Default)]
struct State {
    /// browser id -> (url probed, installable, looks like an article, probes so far, last answer)
    traits: BTreeMap<i32, (String, bool, bool, u8, Instant)>,
    /// (browser, message) -> (url, is the manifest request)
    probes: BTreeMap<(i32, i32), (String, bool)>,
    /// browser id -> (url, Chromium's parsed manifest verdict) for that URL
    manifests: BTreeMap<i32, (String, bool)>,
    /// browser id -> (page url, manifest url, raw manifest JSON) as Chromium
    /// fetched it from the page's `<link rel=manifest>` (with the page's
    /// cookies, redirects followed). Used by install.
    manifest_data: BTreeMap<i32, (String, String, String)>,
    /// browser id -> (page url, page metadata) from the probe.
    metas: BTreeMap<i32, (String, crate::web_app::PageMeta)>,
    observers: BTreeMap<i32, Registration>,
    /// (browser, message) of pending document.title reads.
    title_reads: std::collections::BTreeSet<(i32, i32)>,
}

thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

fn current_url(browser: &Browser) -> String {
    browser.main_frame().map(|f| CefString::from(&f.url()).to_string()).unwrap_or_default()
}

/// Run the probe for the page now loaded in `browser` (web pages only).
pub fn probe(browser: &Browser) {
    let url = current_url(browser);
    if !url.starts_with("http://") && !url.starts_with("https://") { return; }
    let id = browser.identifier();
    let Some(host) = browser.host() else { return; };
    STATE.with_borrow_mut(|s| {
        if !s.observers.contains_key(&id) {
            if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut TraitObserver::new())) {
                s.observers.insert(id, registration);
            }
        }
    });
    let Some(mut params) = dictionary_value_create() else { return; };
    params.set_string(Some(&"expression".into()), Some(&PROBE.into()));
    params.set_bool(Some(&"returnByValue".into()), 1);
    let message = host.execute_dev_tools_method(0, Some(&"Runtime.evaluate".into()), Some(&mut params));
    if message != 0 { STATE.with_borrow_mut(|s| { s.probes.insert((id, message), (url.clone(), false)); }); }
    // Chromium's own manifest fetch+parse (same parser Chrome's install uses).
    let manifest = host.execute_dev_tools_method(0, Some(&"Page.getAppManifest".into()), None);
    if manifest != 0 { STATE.with_borrow_mut(|s| { s.probes.insert((id, manifest), (url, true)); }); }
}

/// Chromium reports the navigation entry's title, which goes stale after a
/// same-document Back/Forward (the page's document.title did not change
/// back). Read the document's own title and let it win when it differs.
pub fn refresh_title(browser: &Browser) {
    let url = current_url(browser);
    if !url.starts_with("http://") && !url.starts_with("https://") { return; }
    let id = browser.identifier();
    let Some(host) = browser.host() else { return; };
    STATE.with_borrow_mut(|s| {
        if !s.observers.contains_key(&id) {
            if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut TraitObserver::new())) {
                s.observers.insert(id, registration);
            }
        }
    });
    let Some(mut params) = dictionary_value_create() else { return; };
    params.set_string(Some(&"expression".into()), Some(&"document.title".into()));
    params.set_bool(Some(&"returnByValue".into()), 1);
    let message = host.execute_dev_tools_method(0, Some(&"Runtime.evaluate".into()), Some(&mut params));
    if message != 0 { STATE.with_borrow_mut(|s| { s.title_reads.insert((id, message)); }); }
}

/// Installable per Chrome's criteria as far as the manifest goes: it parsed,
/// has a name or short_name, and at least one icon. None = no verdict
/// (the method failed), so the caller falls back to the <link> check.
fn manifest_ok(result: &[u8]) -> Option<bool> {
    let value = serde_json::from_slice::<serde_json::Value>(result).ok()?;
    if value.get("url").and_then(|u| u.as_str()).unwrap_or("").is_empty() { return Some(false); }
    let data = value.get("data").and_then(|d| d.as_str()).unwrap_or("");
    if data.trim().is_empty() { return Some(false); }
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(data) else { return Some(false) };
    let named = ["name", "short_name"].iter().any(|k| manifest.get(*k).and_then(|v| v.as_str()).is_some_and(|v| !v.trim().is_empty()));
    let icons = manifest.get("icons").and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty());
    Some(named && icons)
}

/// (installable, article) for the page currently shown in `browser`;
/// false until the probe for this exact URL has answered. Called on every
/// state poll, it re-probes a URL with no answer (single-page navigation
/// never fires load end) and retries a negative answer twice, 2 s apart,
/// for content that renders after load.
pub fn get(browser: &Browser) -> (bool, bool) {
    let url = current_url(browser);
    let id = browser.identifier();
    let (answer, again) = STATE.with_borrow(|s| {
        let busy = s.probes.keys().any(|(b, _)| *b == id);
        match s.traits.get(&id).filter(|t| t.0 == url) {
            Some(&(_, m, a, n, at)) => ((m, a), !busy && !(m && a) && n < 3 && at.elapsed() >= Duration::from_secs(2)),
            None => ((false, false), !busy),
        }
    });
    if again { probe(browser); }
    answer
}

pub fn forget(id: i32) {
    STATE.with_borrow_mut(|s| {
        s.traits.remove(&id); s.observers.remove(&id); s.manifests.remove(&id);
        s.manifest_data.remove(&id); s.metas.remove(&id);
        s.probes.retain(|(b, _), _| *b != id);
    });
}

fn parse(result: &[u8]) -> Option<(bool, bool)> {
    let value = serde_json::from_slice::<serde_json::Value>(result).ok()?;
    let pair = value.pointer("/result/value")?.as_array()?;
    Some((pair.first()?.as_bool()?, pair.get(1)?.as_bool()?))
}

fn parse_meta(result: &[u8]) -> Option<crate::web_app::PageMeta> {
    let value = serde_json::from_slice::<serde_json::Value>(result).ok()?;
    serde_json::from_value(value.pointer("/result/value/2")?.clone()).ok()
}

/// (manifest url + raw JSON if the page links one, page metadata) for the
/// page currently shown, or None until the probe for this URL answered.
pub fn install_info(browser: &Browser) -> Option<(Option<(String, String)>, crate::web_app::PageMeta)> {
    let url = current_url(browser);
    let id = browser.identifier();
    STATE.with_borrow(|s| {
        let meta = s.metas.get(&id).filter(|m| m.0 == url).map(|m| m.1.clone());
        let manifest = s.manifest_data.get(&id).filter(|m| m.0 == url).map(|m| (m.1.clone(), m.2.clone()));
        if meta.is_none() && manifest.is_none() { return None; }
        Some((manifest, meta.unwrap_or_default()))
    })
}

wrap_dev_tools_message_observer! {
    struct TraitObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return; };
            let id = browser.identifier();
            if STATE.with_borrow_mut(|s| s.title_reads.remove(&(id, message_id))) {
                let title = (success != 0).then(|| result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())).flatten()
                    .and_then(|v| v.pointer("/result/value")?.as_str().map(|t| t.chars().take(200).collect::<String>()));
                if let Some(title) = title.filter(|t| !t.trim().is_empty()) {
                    crate::TITLES.with_borrow_mut(|titles| { titles.insert(id, title); });
                }
                return;
            }
            let Some((url, is_manifest)) = STATE.with_borrow_mut(|s| s.probes.remove(&(id, message_id))) else { return; };
            if is_manifest {
                let verdict = if success != 0 { result.and_then(manifest_ok) } else { None };
                let raw = (success != 0).then(|| result.and_then(|r| serde_json::from_slice::<serde_json::Value>(r).ok())).flatten()
                    .and_then(|v| Some((v.get("url")?.as_str()?.to_owned(), v.get("data")?.as_str()?.to_owned())))
                    .filter(|(murl, data)| !murl.is_empty() && !data.trim().is_empty());
                STATE.with_borrow_mut(|s| {
                    match raw { Some((murl, data)) => { s.manifest_data.insert(id, (url.clone(), murl, data)); }
                                None => { s.manifest_data.remove(&id); } }
                    if let Some(ok) = verdict { s.manifests.insert(id, (url.clone(), ok)); }
                    // Refine an answer that already arrived for this URL.
                    if let (Some(ok), Some(t)) = (verdict, s.traits.get_mut(&id).filter(|t| t.0 == url)) { t.1 = ok; }
                });
                return;
            }
            let traits = if success != 0 { result.and_then(parse) } else { None }.unwrap_or((false, false));
            let meta = if success != 0 { result.and_then(parse_meta) } else { None };
            STATE.with_borrow_mut(|s| {
                if let Some(meta) = meta { s.metas.insert(id, (url.clone(), meta)); }
                let n = s.traits.get(&id).filter(|t| t.0 == url).map_or(0, |t| t.3);
                // Prefer Chromium's manifest verdict; the <link> check is the fallback.
                let installable = s.manifests.get(&id).filter(|m| m.0 == url).map_or(traits.0, |m| m.1);
                s.traits.insert(id, (url, installable, traits.1, n.saturating_add(1), Instant::now()));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_probe_pairs_and_rejects_junk() {
        assert_eq!(parse(br#"{"result":{"type":"object","value":[true,false]}}"#), Some((true, false)));
        assert_eq!(parse(br#"{"result":{"type":"object","value":[false,true]}}"#), Some((false, true)));
        assert_eq!(parse(br#"{"exceptionDetails":{}}"#), None);
        assert_eq!(parse(b"garbage"), None);
        // The third element carries page metadata for installs.
        let with_meta = br##"{"result":{"type":"object","value":[true,false,{"title":"T","appName":"","themeColor":"#fff","icons":[["https://a/i.png","apple-touch-icon","180x180",""]]}]}}"##;
        assert_eq!(parse(with_meta), Some((true, false)));
        let meta = parse_meta(with_meta).unwrap();
        assert_eq!(meta.title, "T");
        assert_eq!(meta.icons[0][2], "180x180");
        assert!(parse_meta(br#"{"result":{"type":"object","value":[true,false]}}"#).is_none());
    }

    #[test]
    fn manifest_needs_name_and_icons() {
        let ok = br#"{"url":"https://a/m.json","errors":[],"data":"{\"name\":\"A\",\"icons\":[{\"src\":\"i.png\"}]}"}"#;
        let no_icons = br#"{"url":"https://a/m.json","errors":[],"data":"{\"name\":\"A\"}"}"#;
        let none = br#"{"url":"","errors":[],"data":""}"#;
        assert_eq!(manifest_ok(ok), Some(true));
        assert_eq!(manifest_ok(no_icons), Some(false));
        assert_eq!(manifest_ok(none), Some(false));
        assert_eq!(manifest_ok(b"junk"), None);
    }
}
