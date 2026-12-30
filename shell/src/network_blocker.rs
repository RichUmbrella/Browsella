// SPDX-License-Identifier: GPL-3.0-or-later
use browsella_blocker::{Blocker, Skips, Verdict};
use cef::{rc::*, wrapper::{byte_read_handler::{ByteReadHandler, ByteStream}, stream_resource_handler::StreamResourceHandler}, *};
use std::{cell::OnceCell, fs, path::PathBuf, sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, AtomicU64, Ordering}}};

const NO_COSMETIC: &str = "browsella-no-cosmetic-filtering";
const ALLOWED_SWITCH: &str = "browsella-blocking-allowed";
/// The user's own filters, handed to page processes at launch (they cannot read the profile).
const CUSTOM_SWITCH: &str = "browsella-custom-filters";
/// Linux refuses one argument over 128 KiB; longer custom filters stay browser-side only.
const CUSTOM_SWITCH_MAX: usize = 100 * 1024;
/// Browser to running page processes: the three settings below that new ones get as switches.
pub const RULES_MESSAGE: &str = "browsella-blocking-rules";
pub const COSMETIC_MESSAGE: &str = "browsella-profile-cosmetic";
/// The network engine uses the profile's lists (custom filters, updated copies), which renderers can't read.
static PROFILE_RULES: AtomicBool = AtomicBool::new(false);
/// The profile's hiding CSS for pages being loaded (address, CSS), waiting for their frame to start.
static PROFILE_CSS: Mutex<std::collections::VecDeque<(String, String)>> = Mutex::new(std::collections::VecDeque::new());
/// Sites (host names, without "www.") where the user turned blocking off. Browser process:
/// loaded from the profile; renderer: from its launch switch, then updated by message.
static ALLOWED: std::sync::RwLock<Option<std::collections::BTreeSet<String>>> = std::sync::RwLock::new(None);
/// Bumped when the user's own filters change; the IO thread then takes the rebuilt rules.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static SETTINGS: OnceLock<PathBuf> = OnceLock::new();
/// A private window reads the user's settings but saves nothing back.
static READ_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn saved_settings() -> Option<&'static PathBuf> { SETTINGS.get().filter(|_| !READ_ONLY.load(Ordering::Relaxed)) }
static ENABLED: AtomicBool = AtomicBool::new(true);
static BLOCKED: AtomicU64 = AtomicU64::new(0);
static BLOCKED_BY: std::sync::Mutex<std::collections::BTreeMap<i32, u64>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Profile filter lists, compiled from launch so the first page doesn't wait for them.
/// `Blocker` can't cross threads, so the worker hands over its serialized rules (None: no profile lists).
static EARLY: std::sync::Mutex<Option<std::thread::JoinHandle<Option<Vec<u8>>>>> = std::sync::Mutex::new(None);
thread_local! {
    /// Blocked requests about to be answered with harmless content instead, by request id (IO thread).
    static STAND_INS: std::cell::RefCell<std::collections::BTreeMap<u64, (String, Vec<u8>)>> = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
    /// Renderer: the page-rules engine (`page_engine`).
    static ENGINE: OnceCell<Blocker> = const { OnceCell::new() };
    /// Renderer: the user's custom filters (`Some(None)`: there are none), beside the bundled lists.
    static CUSTOM_ENGINE: std::cell::RefCell<Option<Option<Blocker>>> = const { std::cell::RefCell::new(None) };
    /// Renderer: blocking switched on or off since this process started.
    static SWITCHED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// The browser's network engine on the IO thread, with the generation it was built for.
    static NETWORK: std::cell::RefCell<Option<(u64, Blocker)>> = const { std::cell::RefCell::new(None) };
    /// The lists' redirect-skipping rules (IO thread), with their generation.
    static SKIPS: std::cell::RefCell<Option<(u64, Skips)>> = const { std::cell::RefCell::new(None) };
    /// The lists' pop-up rules (UI thread), built on the first new window, with their generation.
    static POPUPS: std::cell::RefCell<Option<(u64, Blocker)>> = const { std::cell::RefCell::new(None) };
}

/// The site a host belongs to for the allow list: lower case, without a leading "www.".
pub fn site_key(host: &str) -> String { host.trim_start_matches("www.").to_ascii_lowercase() }

fn host_of(url: &str) -> Option<String> { url::Url::parse(url).ok()?.host_str().map(site_key) }

/// Is blocking off on the site of `url` (that host or any host under it)?
pub fn allowed_on(url: &str) -> bool {
    let Some(host) = host_of(url) else { return false };
    ALLOWED.read().ok().and_then(|set| set.as_ref().map(|set| set.iter().any(|site| covers(site, &host)))).unwrap_or(false)
}

pub fn allowed_sites() -> Vec<String> { ALLOWED.read().ok().and_then(|set| set.clone()).map(|set| set.into_iter().collect()).unwrap_or_default() }

/// `host` is `site` or under it.
fn covers(site: &str, host: &str) -> bool { host.strip_suffix(site).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')) }

/// Turns blocking off (`allowed`) or back on for one site, and saves the list. Back on also drops
/// an entry for the site above it: otherwise the switch would do nothing on a subdomain.
pub fn set_allowed(site: &str, allowed: bool) -> std::io::Result<()> {
    let site = site_key(site.trim());
    if site.is_empty() || site.len() > 253 || !site.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)) {
        return Err(std::io::Error::other("not a site"));
    }
    let list = {
        let mut set = ALLOWED.write().map_err(|_| std::io::Error::other("lock"))?;
        let set = set.get_or_insert_with(Default::default);
        if allowed { if set.len() < 1000 { set.insert(site); } } else { set.retain(|off| !covers(off, &site)); }
        set.iter().cloned().collect::<Vec<_>>().join("\n")
    };
    if let Some(profile) = saved_settings() { super::vault::write_atomic(&profile.join("blocking-allowed-sites.txt"), list.as_bytes())?; }
    Ok(())
}

/// Renderer: the settings changed; the next page load goes by them.
pub fn receive_rules(message: &ProcessMessage) {
    let Some(args) = message.argument_list() else { return };
    receive_allowed(&CefString::from(&args.string(0)).to_string());
    CUSTOM_ENGINE.with_borrow_mut(|slot| *slot = Some(custom_engine(&CefString::from(&args.string(1)).to_string())));
    SWITCHED.set(Some(args.bool(2) != 0));
}

fn custom_engine(text: &str) -> Option<Blocker> { (!text.trim().is_empty()).then(|| Blocker::from_list(text)) }

/// Renderer: the allow list sent by the browser process.
fn receive_allowed(list: &str) {
    if let Ok(mut set) = ALLOWED.write() { *set = Some(list.split(',').filter(|s| !s.is_empty()).map(Into::into).collect()); }
}

/// The user's own rules, always without uBlock's trusted permissions. Saving rebuilds in the background.
static CUSTOM: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub fn custom_filters() -> String { CUSTOM.lock().map(|text| text.clone()).unwrap_or_default() }

pub fn set_custom_filters(text: &str) -> std::io::Result<()> {
    if text.len() > 1024 * 1024 { return Err(std::io::Error::other("too long")); }
    let Some(profile) = SETTINGS.get() else { return Ok(()) };
    if saved_settings().is_some() { super::vault::write_atomic(&profile.join("custom-filters.txt"), text.as_bytes())?; }
    if let Ok(mut custom) = CUSTOM.lock() { *custom = text.to_owned(); }
    // Requests keep the old rules until the new ones are compiled; only the latest save counts.
    rebuild();
    Ok(())
}

/// The profile's lists were updated: requests use them now, page rules from the next start.
pub fn lists_changed() {
    if let (Some(profile), Some(rules)) = (saved_settings(), profile_lists(false, |lists| Blocker::cosmetic_from_lists(lists).serialized_rules())) {
        if let Err(error) = super::list_updates::write(&profile.join(PAGE_RULES_FILE), &[PAGE_RULES_ID, &rules].concat()) { eprintln!("Browsella: page rules not saved: {error}"); }
    }
    rebuild();
}

/// Compiles the rules again in the background.
fn rebuild() {
    static SAVES: AtomicU64 = AtomicU64::new(0);
    let save = SAVES.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let rules = build_engine().serialized_rules();
        let Ok(mut early) = EARLY.lock() else { return };
        if SAVES.load(Ordering::SeqCst) != save { return; }
        *early = Some(std::thread::spawn(|| Some(rules)));
        GENERATION.fetch_add(1, Ordering::Relaxed);
    });
}

/// The updated lists' page rules, compiled. Page processes are sandboxed: the process they are copied
/// from reads the file as it starts, before its sandbox closes (`load_page_rules`).
const PAGE_RULES_FILE: &str = "page-rules.dat";
const PAGE_RULES_ENV: &str = "BROWSELLA_PAGE_RULES";
/// The file starts with this: rules another build compiled are not used.
const PAGE_RULES_ID: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/page-rules.id"));
static PAGE_RULES: OnceLock<Vec<u8>> = OnceLock::new();

/// Start of a child process.
pub fn load_page_rules() {
    let Some(path) = std::env::var_os(PAGE_RULES_ENV) else { return };
    if let Some(rules) = fs::read(path).ok().and_then(own_page_rules) { let _ = PAGE_RULES.set(rules); }
}

fn own_page_rules(mut file: Vec<u8>) -> Option<Vec<u8>> {
    file.starts_with(PAGE_RULES_ID).then(|| { file.drain(..PAGE_RULES_ID.len()); file })
}

/// Another build compiled the saved page rules: `lists_changed` makes them again.
pub fn page_rules_outdated(profile: &std::path::Path) -> bool {
    fs::read(profile.join(PAGE_RULES_FILE)).is_ok_and(|file| own_page_rules(file).is_none())
}

/// A private window: the main profile's blocker settings, never written to.
pub fn configure_read_only(profile: PathBuf) {
    READ_ONLY.store(true, Ordering::Relaxed);
    configure(profile);
}

pub fn configure(profile: PathBuf) {
    ENABLED.store(!profile.join("native-blocking-disabled").is_file(), Ordering::Relaxed);
    if let Ok(mut custom) = CUSTOM.lock() { *custom = fs::read_to_string(profile.join("custom-filters.txt")).unwrap_or_default(); }
    let sites = fs::read_to_string(profile.join("blocking-allowed-sites.txt")).unwrap_or_default();
    if let Ok(mut set) = ALLOWED.write() { *set = Some(sites.lines().map(site_key).filter(|s| !s.is_empty()).take(1000).collect()); }
    // SAFETY: called from main before any thread of ours or Chromium's starts.
    unsafe { std::env::set_var(PAGE_RULES_ENV, profile.join(PAGE_RULES_FILE)); }
    let _ = SETTINGS.set(profile);
    if enabled() { if let Ok(mut early) = EARLY.lock() { *early = Some(std::thread::spawn(|| profile_engine().map(|engine| engine.serialized_rules()))); } }
}

fn engine() -> Blocker {
    match EARLY.lock().ok().and_then(|mut early| early.take()).and_then(|early| early.join().ok()) {
        Some(Some(rules)) => Blocker::restore_rules(&rules).unwrap_or_else(|_| build_engine()),
        Some(None) => bundled_engine(),
        None => build_engine(),
    }
}

pub fn set_enabled(value: bool) -> std::io::Result<()> {
    if let Some(profile) = saved_settings() {
        let path = profile.join("native-blocking-disabled");
        if value {
            match fs::remove_file(path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        } else {
            fs::write(path, b"")?;
        }
    }
    ENABLED.store(value, Ordering::Relaxed);
    Ok(())
}

pub fn enabled() -> bool { ENABLED.load(Ordering::Relaxed) }
pub fn blocked() -> u64 { BLOCKED.load(Ordering::Relaxed) }
pub fn blocked_for(browser_id: i32) -> u64 {
    BLOCKED_BY.lock().ok().and_then(|m| m.get(&browser_id).copied()).unwrap_or(0)
}
pub fn clear_blocked(browser_id: i32) {
    if let Ok(mut map) = BLOCKED_BY.lock() { map.remove(&browser_id); }
}

fn bundled_engine() -> Blocker {
    const RULES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bundled-rules.dat"));
    Blocker::restore_rules(RULES).unwrap_or_else(|_| Blocker::bundled())
}

/// Renderer: the bundled lists' page rules only, a fraction of the full engine in every page process.
fn page_engine() -> Blocker {
    const RULES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/page-rules.dat"));
    PAGE_RULES.get().and_then(|rules| Blocker::restore_rules(rules).ok())
        .unwrap_or_else(|| Blocker::restore_rules(RULES).unwrap_or_else(|_| Blocker::bundled_cosmetic()))
}

fn build_engine() -> Blocker { profile_engine().unwrap_or_else(bundled_engine) }

fn profile_engine() -> Option<Blocker> {
    let engine = profile_lists(true, Blocker::from_lists);
    PROFILE_RULES.store(engine.is_some(), Ordering::Relaxed);
    engine
}

/// IO thread: notes the profile's site hiding rules for a page or frame about to load.
/// Also called for each redirect, so the page's final address has its rules.
fn note_profile_css(url: &str) {
    if !PROFILE_RULES.load(Ordering::Relaxed) || !enabled() || allowed_on(url) || !(url.starts_with("https://") || url.starts_with("http://")) { return; }
    let selectors = with_network(|engine| engine.cosmetic(url).hide_selectors);
    if selectors.is_empty() { return; }
    if let Ok(mut all) = PROFILE_CSS.lock() {
        all.push_back((url.to_string(), hide_css(&selectors)));
        while all.len() > 32 { all.pop_front(); }
    }
}

/// UI thread: a frame started loading; hand it the profile's hiding rules noted for its address.
pub fn profile_cosmetic(frame: &Frame) {
    let url = CefString::from(&frame.url()).to_string();
    let Some(css) = PROFILE_CSS.lock().ok().and_then(|mut all| { let at = all.iter().position(|(u, _)| *u == url)?; all.remove(at) }).map(|(_, css)| css) else { return };
    if let Some(mut message) = process_message_create(Some(&COSMETIC_MESSAGE.into())) {
        if let Some(args) = message.argument_list() { args.set_string(0, Some(&css.as_str().into())); }
        frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
    }
}

/// Renderer process: adds the profile's hiding CSS the browser sent for this frame.
pub fn apply_profile_css(frame: &Frame, css: &str) {
    let css = serde_json::to_string(css).unwrap_or_default();
    let script = format!("(()=>{{try{{const s=new CSSStyleSheet();s.replaceSync({css});document.adoptedStyleSheets=[...document.adoptedStyleSheets,s]}}catch(e){{}}}})()");
    frame.execute_java_script(Some(&script.as_str().into()), None, 0);
}

/// Is `url`, opened in a new window or tab by a page at `opener`, an ad pop-up?
pub fn popup_blocked(url: &str, opener: &str, browser_id: i32) -> bool {
    if !enabled() || allowed_on(opener) { return false; }
    let generation = GENERATION.load(Ordering::Relaxed);
    let block = POPUPS.with_borrow_mut(|slot| {
        if slot.as_ref().is_none_or(|(built, _)| *built != generation) {
            *slot = Some((generation, profile_lists(true, Blocker::popups).unwrap_or_else(|| Blocker::popups(&browsella_blocker::BUNDLED_LISTS))));
        }
        slot.as_ref().is_some_and(|(_, engine)| engine.matches(url, opener, "document", "GET").unwrap_or(false))
    });
    if block {
        BLOCKED.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut map) = BLOCKED_BY.lock() { *map.entry(browser_id).or_insert(0) += 1; }
    }
    block
}

/// `custom`: with the user's own filters (page processes get those separately).
fn profile_lists<T>(custom: bool, build: fn(&[(&str, bool)]) -> T) -> Option<T> {
    let read = |name: &str| SETTINGS.get().and_then(|profile| {
        let path = profile.join(name);
        if fs::metadata(&path).ok()?.len() > 12 * 1024 * 1024 { return None; }
        fs::read_to_string(path).ok().filter(|rules| !rules.trim().is_empty())
    });
    // Profile copies from scripts/update-filters.sh replace the bundled lists of the same trust.
    let (community, ublock, custom) = (read("network-filters.txt"), read("ublock-filters.txt"), read("custom-filters.txt").filter(|_| custom));
    if community.is_none() && ublock.is_none() && custom.is_none() { return None; }
    let mut lists: Vec<(&str, bool)> = browsella_blocker::BUNDLED_LISTS.iter().copied()
        .filter(|(text, trusted)| *text == browsella_blocker::OWN_LIST || if *trusted { ublock.is_none() } else { community.is_none() }).collect();
    lists.extend(community.as_deref().map(|rules| (rules, false)));
    lists.extend(ublock.as_deref().map(|rules| (rules, true)));
    lists.extend(custom.as_deref().map(|rules| (rules, false)));
    Some(build(&lists))
}

/// Browser process: tells new renderers whether to apply cosmetic filters and scriptlets.
/// Later changes reach the running ones by `announce_rules`.
pub fn child_process_launch(command_line: Option<&mut CommandLine>) {
    let Some(command_line) = command_line else { return };
    if !enabled() { command_line.append_switch(Some(&NO_COSMETIC.into())); }
    let sites = allowed_sites().join(",");
    if !sites.is_empty() { command_line.append_switch_with_value(Some(&ALLOWED_SWITCH.into()), Some(&sites.as_str().into())); }
    let custom = custom_filters();
    if !custom.trim().is_empty() && custom.len() <= CUSTOM_SWITCH_MAX {
        command_line.append_switch_with_value(Some(&CUSTOM_SWITCH.into()), Some(&custom.as_str().into()));
    }
}

/// Renderer: the custom filters' engine, if this process was given any.
fn with_custom<T>(read: impl FnOnce(&Blocker) -> T) -> Option<T> {
    if CUSTOM_ENGINE.with_borrow(|slot| slot.is_none()) {
        let text = command_line_get_global().map(|line| CefString::from(&line.switch_value(Some(&CUSTOM_SWITCH.into()))).to_string()).unwrap_or_default();
        CUSTOM_ENGINE.set(Some(custom_engine(&text)));
    }
    CUSTOM_ENGINE.with_borrow(|slot| slot.as_ref().and_then(|engine| engine.as_ref()).map(read))
}

/// Browser process: running page processes learn changed settings (new ones get the switches).
// shortcut: a frame from another site inside a page learns them only if a tab shows that site too.
pub fn announce_rules(frames: impl Iterator<Item = Frame>) {
    let (sites, custom) = (allowed_sites().join(","), custom_filters());
    for frame in frames {
        if let Some(mut message) = process_message_create(Some(&RULES_MESSAGE.into())) {
            if let Some(args) = message.argument_list() {
                args.set_string(0, Some(&sites.as_str().into()));
                args.set_string(1, Some(&custom.as_str().into()));
                args.set_bool(2, enabled() as i32);
            }
            frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
        }
    }
}

/// Renderer process: hides ad elements and runs uBlock Origin scriptlets in a new web page
/// context, before any page script. Runs through V8 directly (no `<script>`/`<style>` element),
/// so the page's CSP and Trusted Types stay intact; constructed stylesheets are not CSP-gated.
/// Generic rules (`##.ad`) go by the class names and ids the page uses, asked of the engine as they appear.
// shortcut: renderers are sandboxed and cannot read the profile: they use the lists as of this start
// (`load_page_rules`) plus the custom filters from their launch switch or a later message; site hiding rules updated since
// arrive by message (`profile_cosmetic`), scriptlets, generic and procedural rules at the next start.
pub fn inject_cosmetic(frame: Option<&Frame>, context: Option<&V8Context>) {
    let Some(frame) = frame else { return };
    let (id, url) = (CefString::from(&frame.identifier()).to_string(), CefString::from(&frame.url()).to_string());
    BLANK.with_borrow_mut(|blank| if url.is_empty() || url == "about:blank" { blank.insert(id); } else { blank.remove(&id); });
    inject(frame, context);
}

fn inject(frame: &Frame, context: Option<&V8Context>) {
    let Some(context) = context else { return };
    let url = CefString::from(&frame.url()).to_string();
    if !url.starts_with("https://") && !url.starts_with("http://") { return; }
    let line = command_line_get_global();
    if !SWITCHED.get().unwrap_or_else(|| line.as_ref().is_none_or(|line| line.has_switch(Some(&NO_COSMETIC.into())) == 0)) { return; }
    if ALLOWED.read().is_ok_and(|set| set.is_none()) {
        receive_allowed(&line.map(|line| CefString::from(&line.switch_value(Some(&ALLOWED_SWITCH.into()))).to_string()).unwrap_or_default());
    }
    if allowed_on(&url) { return; }
    let mut cosmetic = ENGINE.with(|engine| engine.get_or_init(page_engine).cosmetic(&url));
    if let Some(custom) = with_custom(|engine| engine.cosmetic(&url)) {
        cosmetic.hide_selectors.extend(custom.hide_selectors);
        cosmetic.injected_script.push_str(&custom.injected_script);
        cosmetic.generichide |= custom.generichide;
        cosmetic.exceptions.extend(custom.exceptions);
        cosmetic.procedural_actions.extend(custom.procedural_actions);
    }
    // adblock-rust (without its CSS parser) files procedural selectors with no action as plain ones,
    // which a stylesheet would drop: hand them to the procedural script instead.
    let (plain, procedural): (Vec<String>, Vec<String>) = cosmetic.hide_selectors.into_iter().partition(|selector| !procedural_selector(selector));
    cosmetic.hide_selectors = plain;
    cosmetic.procedural_actions.extend(procedural.iter().map(|selector| serde_json::json!({"selector": [{"type": "css-selector", "arg": selector}]}).to_string()));
    // `$csp` rules: a page's own `<meta>` policy, in place before any of its scripts is parsed.
    let mut csp = ENGINE.with(|engine| engine.get_or_init(page_engine).csp(&url));
    csp.extend(with_custom(|engine| engine.csp(&url)).unwrap_or_default());
    let csp = serde_json::to_string(&csp).unwrap_or_else(|_| "[]".into());
    // Each entry is already JSON (adblock-rust's format).
    let procedural = format!("[{}]", cosmetic.procedural_actions.join(","));
    let css = serde_json::to_string(&hide_css(&cosmetic.hide_selectors)).unwrap_or_default();
    // uBO scriptlets expect a `scriptletGlobals` object; the function keeps it, `hide` and helpers off `window`.
    let script = format!("(hide,socket)=>{{{SOCKET_SCRIPT};const scriptletGlobals={{}};{}\n;try{{const s=new CSSStyleSheet(),g=new CSSStyleSheet();s.replaceSync({css});const a=()=>{{const d=document;if(!d.adoptedStyleSheets.includes(s))d.adoptedStyleSheets=[...d.adoptedStyleSheets,s,g]}};a();document.addEventListener('DOMContentLoaded',a);{GENERIC_SCRIPT}\n;({PROCEDURAL_SCRIPT})({procedural},s);({CSP_SCRIPT})({csp})}}catch(e){{}}}}",
        cosmetic.injected_script);
    // CEF's Eval does nothing unless both out-params are supplied.
    let (mut result, mut exception) = (None, None);
    context.eval(Some(&script.as_str().into()), None, 0, Some(&mut result), Some(&mut exception));
    let Some(run) = result.filter(|f| f.is_function() != 0) else { return };
    let mut socket = v8_value_create_function(Some(&"socket".into()), Some(&mut SocketCheck::new(url.clone())));
    let hide = if cosmetic.generichide { v8_value_create_null() } else {
        v8_value_create_function(Some(&"hide".into()), Some(&mut GenericHide::new(Arc::new(cosmetic.exceptions))))
    };
    if run.execute_function_with_context(Some(&mut context.clone()), None, Some(&[hide, socket.take()])).is_none() {
        // CEF can't call into a window that was reused (see BLANK), only run a script there.
        // shortcut: without `hide`, so rules by class name or id for every site are left out in such a window.
        post_task(ThreadId::RENDERER, Some(&mut RunInFrame::new(frame.clone(), format!("({script})(null)"))));
    }
}

thread_local! {
    /// Renderer: frames whose window was made for the empty page they start with. A same-site pop-up's page
    /// loads into that same window, so no new context announces it.
    static BLANK: std::cell::RefCell<std::collections::BTreeSet<String>> = const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
}

/// Renderer process: a page starts to load in `frame`.
pub fn page_started(frame: &Frame) {
    let id = CefString::from(&frame.identifier()).to_string();
    if !CefString::from(&frame.url()).to_string().starts_with("http") || !BLANK.with_borrow(|blank| blank.contains(&id)) { return; }
    let context = frame.v8_context();
    // Asking for the context can announce it after all.
    if BLANK.with_borrow_mut(|blank| blank.remove(&id)) { inject(frame, context.as_ref()); }
}

/// Renderer process: a frame's context is gone.
pub fn frame_gone(frame: &Frame) {
    BLANK.with_borrow_mut(|blank| { blank.remove(&CefString::from(&frame.identifier()).to_string()); });
}

wrap_task! {
    struct RunInFrame { frame: Frame, script: String }
    impl Task {
        fn execute(&self) {
            let fresh = self.frame.browser().and_then(|browser| browser.frame_by_identifier(Some(&CefString::from(&self.frame.identifier()))));
            if let Some(frame) = fresh { frame.execute_java_script(Some(&self.script.as_str().into()), None, 0); }
        }
    }
}

/// uBO's procedural operators, which no stylesheet understands (see procedural.js).
fn procedural_selector(selector: &str) -> bool {
    [":has-text(", ":-abp-contains(", ":contains(", ":upward(", ":xpath(", ":min-text-length(", ":matches-css(", ":matches-css-before(",
        ":matches-css-after(", ":matches-attr(", ":matches-path(", ":watch-attr("].iter().any(|op| selector.contains(op))
}

fn hide_css(selectors: &[String]) -> String { selectors.iter().map(|selector| format!("{selector}{{display:none!important}}\n")).collect() }

/// Runs procedural and action filters (`:has-text`, `:upward`, `:style`, `:remove()`) on the page as it changes.
const PROCEDURAL_SCRIPT: &str = include_str!("procedural.js");

/// Adds each policy to the page's head as soon as there is one.
const CSP_SCRIPT: &str = "all=>{if(!all.length)return;const add=()=>{if(!document.head)return false;for(const p of all){const m=document.createElement('meta');m.httpEquiv='Content-Security-Policy';m.content=p;document.head.prepend(m)}return true};\
if(!add()){const o=new MutationObserver(()=>{if(add())o.disconnect()});o.observe(document,{childList:true,subtree:true})}}";

/// Watches the page for class names and ids, a batch at a time, and adds the generic rules that match to `g`.
/// Each batch is flushed in the observer callback, which runs before the next paint, so ads never draw first.
const GENERIC_SCRIPT: &str = "if(hide){const seen=new Set();let C=[],I=[],all='';\
const take=e=>{if(seen.size>20000)return;if(e.id&&!seen.has('#'+e.id)){seen.add('#'+e.id);I.push(e.id)}for(const c of e.classList||[])if(!seen.has('.'+c)){seen.add('.'+c);C.push(c)}};\
const flush=()=>{if(!C.length&&!I.length)return;const css=hide(C,I);C=[];I=[];if(css){all+=css;g.replaceSync(all)}};\
const walk=n=>{if(n.nodeType!==1)return;take(n);for(const e of n.querySelectorAll('[class],[id]'))take(e)};\
new MutationObserver(ms=>{for(const m of ms){if(m.type==='attributes')take(m.target);else for(const n of m.addedNodes)walk(n)}flush()}).observe(document,{childList:true,subtree:true,attributes:true,attributeFilter:['class','id']});\
document.addEventListener('DOMContentLoaded',()=>{walk(document.documentElement);flush()})}";

wrap_v8_handler! {
    struct GenericHide { exceptions: Arc<std::collections::HashSet<String>> }
    impl V8Handler {
        fn execute(&self, _name: Option<&CefString>, _object: Option<&mut V8Value>, arguments: Option<&[Option<V8Value>]>,
                   retval: Option<&mut Option<V8Value>>, _exception: Option<&mut CefString>) -> i32 {
            let strings = |at: usize| -> Vec<String> {
                let Some(list) = arguments.and_then(|args| args.get(at)).and_then(Option::as_ref).filter(|v| v.is_array() != 0) else { return Vec::new() };
                (0..list.array_length().min(5000)).filter_map(|i| list.value_byindex(i)).filter(|v| v.is_string() != 0)
                    .map(|v| CefString::from(&v.string_value()).to_string()).collect()
            };
            let (classes, ids) = (strings(0), strings(1));
            let mut selectors = ENGINE.with(|engine| engine.get_or_init(page_engine).generic_selectors(&classes, &ids, &self.exceptions));
            selectors.extend(with_custom(|engine| engine.generic_selectors(&classes, &ids, &self.exceptions)).unwrap_or_default());
            if let Some(retval) = retval { *retval = v8_value_create_string(Some(&hide_css(&selectors).as_str().into())); }
            1
        }
    }
}

/// The bundled lists' whole-host rules as sorted hashes, part of the program: every page process shares one copy.
const SOCKET_HOSTS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/socket-hosts.dat"));

/// CEF never asks about WebSockets, so the page's own constructor does. A blocked one fails to connect, as if the server were gone.
// shortcut: by whole host only (rules for one path or `$websocket` alone are left out), and not inside workers.
const SOCKET_SCRIPT: &str = "if(socket&&window.WebSocket){const W=WebSocket,P=new Proxy(W,{construct(t,a,n){try{if(a.length&&socket(new URL(a[0],document.baseURI).href))a=['wss://blocked.invalid/']}catch{}\
return Reflect.construct(t,a,n===P?t:n)}});W.prototype.constructor=P;window.WebSocket=P}";

fn socket_listed(url: &str, page: &str) -> bool {
    browsella_blocker::third_party(url, page) && host_of(url).is_some_and(|host| browsella_blocker::host_listed(SOCKET_HOSTS, &host))
}

fn socket_blocked(url: &str, page: &str) -> bool {
    let url = url.replacen("ws", "http", url.starts_with("ws") as usize);
    socket_listed(&url, page) || with_custom(|engine| engine.matches(&url, page, "websocket", "GET").unwrap_or(false)).unwrap_or(false)
}

wrap_v8_handler! {
    struct SocketCheck { page: String }
    impl V8Handler {
        fn execute(&self, _name: Option<&CefString>, _object: Option<&mut V8Value>, arguments: Option<&[Option<V8Value>]>,
                   retval: Option<&mut Option<V8Value>>, _exception: Option<&mut CefString>) -> i32 {
            let url = arguments.and_then(|args| args.first()?.as_ref()).filter(|v| v.is_string() != 0).map(|v| CefString::from(&v.string_value()).to_string()).unwrap_or_default();
            if let Some(retval) = retval { *retval = v8_value_create_bool(socket_blocked(&url, &self.page) as i32); }
            1
        }
    }
}

fn resource_type(kind: ResourceType) -> &'static str {
    match kind {
        ResourceType::SUB_FRAME | ResourceType::NAVIGATION_PRELOAD_SUB_FRAME => "subdocument",
        ResourceType::STYLESHEET => "stylesheet",
        ResourceType::SCRIPT | ResourceType::WORKER | ResourceType::SHARED_WORKER | ResourceType::SERVICE_WORKER => "script",
        ResourceType::IMAGE | ResourceType::FAVICON => "image",
        ResourceType::FONT_RESOURCE => "font",
        ResourceType::MEDIA => "media",
        ResourceType::XHR => "xmlhttprequest",
        ResourceType::PING => "ping",
        ResourceType::OBJECT | ResourceType::PLUGIN_RESOURCE => "object",
        _ => "other",
    }
}

// Returning a ResourceRequestHandler makes CEF load and attach cookies itself,
// bypassing Chromium's third-party cookie block; this filter restores it.
wrap_cookie_access_filter! {
    struct ThirdPartyCookies { top: String }
    impl CookieAccessFilter {
        fn can_send_cookie(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>,
            request: Option<&mut Request>, _cookie: Option<&Cookie>) -> i32 { self.allowed(request) }
        fn can_save_cookie(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>,
            request: Option<&mut Request>, _response: Option<&mut Response>, _cookie: Option<&Cookie>) -> i32 { self.allowed(request) }
    }
}

impl ThirdPartyCookies {
    fn allowed(&self, request: Option<&mut Request>) -> i32 {
        let Some(request) = request else { return 1; };
        if matches!(request.resource_type(), ResourceType::MAIN_FRAME | ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME) { return 1; }
        let url = CefString::from(&request.url()).to_string();
        (!browsella_blocker::third_party(&url, &self.top)) as i32
    }
}

/// The IO thread's own engine, rebuilt when the user's filters changed.
fn with_network<T>(read: impl FnOnce(&Blocker) -> T) -> T {
    let generation = GENERATION.load(Ordering::Relaxed);
    NETWORK.with_borrow_mut(|slot| {
        if slot.as_ref().is_none_or(|(built, _)| *built != generation) { *slot = Some((generation, engine())); }
        read(&slot.as_ref().expect("just built").1)
    })
}

/// Where a page that only passes the visitor on leads.
fn skip_target(url: &str) -> Option<String> {
    let generation = GENERATION.load(Ordering::Relaxed);
    SKIPS.with_borrow_mut(|slot| {
        if slot.as_ref().is_none_or(|(built, _)| *built != generation) {
            *slot = Some((generation, profile_lists(true, Skips::from_lists).unwrap_or_else(|| Skips::from_lists(&browsella_blocker::BUNDLED_LISTS))));
        }
        slot.as_ref().and_then(|(_, skips)| skips.target(url))
    })
}

/// Sites whose page was last answered with `blocked_page`: their icon isn't fetched either.
static BLOCKED_SITES: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());
pub fn page_blocked(url: &str) -> bool {
    !allowed_on(url) && enabled() && host_of(url).is_some_and(|host| BLOCKED_SITES.lock().is_ok_and(|sites| sites.contains(&host)))
}

/// Shown instead of a page the lists name as a scam, malware or ad page.
fn blocked_page(url: &str) -> (String, Vec<u8>) {
    let host = host_of(url).unwrap_or_default().replace(['<', '>', '&', '"'], "");
    ("text/html".into(), format!("<!doctype html><meta charset=utf-8><meta name=color-scheme content='light dark'><link rel=icon href='data:,'><title>Page blocked</title>\
<style>html{{background:Canvas;color:CanvasText}}body{{font:16px/1.5 system-ui,sans-serif;max-width:34em;margin:18vh auto;padding:0 24px}}h1{{font-size:26px}}button{{font:inherit;padding:8px 18px;border-radius:10px;border:1px solid #8888;cursor:pointer}}</style>\
<h1>Browsella blocked this page</h1><p><b>{host}</b> is on a filter list of scam, malware and advertising sites.</p>\
<p>To open it anyway, click the shield in the address bar, turn off blocking for this site.</p><button onclick='history.back()'>Go back</button>").into_bytes())
}

/// The rules' answer for one request.
fn verdict(url: &str, initiator: &str, kind: &str, method: &str) -> Verdict {
    with_network(|engine| engine.check(url, initiator, kind, method).ok().unwrap_or_default())
}

/// Sends the request on without its tracking parameters. Only a GET can go again as it was.
fn clean(request: &mut Request, verdict: Verdict) {
    if let Some(url) = verdict.cleaned_url.filter(|_| CefString::from(&request.method()).to_string() == "GET") { request.set_url(Some(&url.as_str().into())); }
}

wrap_request_context_handler! {
    pub struct WorkerRequests;
    impl RequestContextHandler {
        fn resource_request_handler(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _request: Option<&mut Request>,
            _navigation: i32, download: i32, initiator: Option<&CefString>, _disable_default: Option<&mut i32>) -> Option<ResourceRequestHandler> {
            // Only websites' workers: extensions and the browser itself are not filtered.
            let origin = initiator.map(CefString::to_string).filter(|origin| origin.starts_with("https://") || origin.starts_with("http://"))?;
            (browser.is_none() && download == 0).then(|| NetworkFilter::new(origin, String::new()))
        }
    }
}

wrap_resource_request_handler! {
    pub struct NetworkFilter { initiator: String, top: String }
    impl ResourceRequestHandler {
        fn cookie_access_filter(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>,
            _request: Option<&mut Request>) -> Option<CookieAccessFilter> {
            // shortcut: requests with no top-level page (service workers) keep CEF's default cookie handling.
            (!self.top.is_empty()).then(|| ThirdPartyCookies::new(self.top.clone()))
        }
        fn on_before_resource_load(&self, b: Option<&mut Browser>, _f: Option<&mut Frame>,
            request: Option<&mut Request>, _callback: Option<&mut Callback>) -> ReturnValue {
            let Some(request) = request else { return ReturnValue::CONTINUE; };
            let kind = request.resource_type();
            if let Some(browser) = b.as_ref() { super::passwords::capture(request, &self.top, &self.initiator, browser.identifier()); }
            if matches!(kind, ResourceType::MAIN_FRAME | ResourceType::SUB_FRAME) { note_profile_css(&CefString::from(&request.url()).to_string()); }
            if matches!(kind, ResourceType::MAIN_FRAME | ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME) {
                // Reset here, not in OnLoadStart: that arrives after the new page's first
                // subresources may already be blocked. shortcut: back/forward-cache restores
                // make no request, so they keep the previous page's count.
                let bid = b.map_or(-1, |browser| browser.identifier());
                clear_blocked(bid);
                // The page itself is blocked only by rules for whole pages (`$doc`). Its address loses tracking
                // parameters, and a page that only passes the visitor on is skipped.
                let url = CefString::from(&request.url()).to_string();
                if enabled() && !allowed_on(&url) && (url.starts_with("https://") || url.starts_with("http://")) {
                    let method = CefString::from(&request.method()).to_string();
                    let mut verdict = verdict(&url, &url, "document", &method);
                    if verdict.block {
                        BLOCKED.fetch_add(1, Ordering::Relaxed);
                        if let Ok(mut map) = BLOCKED_BY.lock() { map.insert(bid, 1); }
                        if let (Some(host), Ok(mut sites)) = (host_of(&url), BLOCKED_SITES.lock()) { sites.insert(host); }
                        STAND_INS.with_borrow_mut(|all| all.insert(request.identifier(), blocked_page(&url)));
                        return ReturnValue::CONTINUE;
                    }
                    if url.contains('?') {
                        if let Some(target) = skip_target(&url) { verdict.cleaned_url = Some(target); }
                        clean(request, verdict);
                    }
                }
                return ReturnValue::CONTINUE;
            }
            // `top` is read when the request starts and can still be empty or the previous page,
            // so the page's own requests also go by their initiator.
            // shortcut: a frame of an allowed site embedded elsewhere is unblocked too.
            if !enabled() || allowed_on(&self.top) || allowed_on(&self.initiator) { return ReturnValue::CONTINUE; }
            let url = CefString::from(&request.url()).to_string();
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return ReturnValue::CONTINUE;
            }
            let method = CefString::from(&request.method()).to_string();
            let mut verdict = verdict(&url, &self.initiator, resource_type(kind), &method);
            if verdict.block {
                BLOCKED.fetch_add(1, Ordering::Relaxed);
                let bid = b.as_ref().map(|browser| browser.identifier()).unwrap_or(-1);
                if let Ok(mut map) = BLOCKED_BY.lock() { *map.entry(bid).or_insert(0) += 1; }
                let Some(content) = verdict.stand_in.take() else { return ReturnValue::CANCEL };
                STAND_INS.with_borrow_mut(|all| {
                    all.insert(request.identifier(), content);
                    while all.len() > 64 { all.pop_first(); } // requests that ended before asking for it
                });
            } else { clean(request, verdict); }
            ReturnValue::CONTINUE
        }
        fn on_resource_redirect(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>, request: Option<&mut Request>,
            _response: Option<&mut Response>, new_url: Option<&mut CefString>) {
            if request.is_some_and(|r| matches!(r.resource_type(), ResourceType::MAIN_FRAME | ResourceType::SUB_FRAME)) {
                if let Some(url) = new_url { note_profile_css(&url.to_string()); }
            }
        }
        fn resource_handler(&self, _b: Option<&mut Browser>, _f: Option<&mut Frame>, request: Option<&mut Request>) -> Option<ResourceHandler> {
            let (kind, body) = STAND_INS.with_borrow_mut(|all| all.remove(&request?.identifier()))?;
            let mut stream = ByteReadHandler::new(Arc::new(Mutex::new(ByteStream::new(body))));
            let mut headers = CefStringMultimap::new();
            // Pages may ask for it across sites, as they could for the real one.
            let origin = url::Url::parse(&self.initiator).map_or_else(|_| "*".into(), |url| url.origin().ascii_serialization());
            headers.append("Access-Control-Allow-Origin", &origin);
            if origin != "*" { headers.append("Access-Control-Allow-Credentials", "true"); }
            headers.append("Cache-Control", "no-store");
            Some(StreamResourceHandler::new(200, "OK".into(), kind, Some(headers), stream_reader_create_for_handler(Some(&mut stream))))
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_covers_itself_and_its_subdomains_only() {
        for (host, want) in [("a.com", true), ("news.a.com", true), ("ba.com", false), ("com", false)] { assert_eq!(super::covers("a.com", host), want, "{host}"); }
    }

    #[test]
    fn page_rules_from_another_build_are_not_used() {
        assert_eq!(super::own_page_rules([super::PAGE_RULES_ID, b"rules"].concat()).as_deref(), Some(&b"rules"[..]));
        assert_eq!(super::own_page_rules(b"rules from an older build".to_vec()), None);
    }

    #[test]
    fn embedded_rules_match_live_network_and_cosmetic_filters() {
        let t = std::time::Instant::now();
        let parsed = Blocker::bundled();
        let parse_time = t.elapsed();
        let t = std::time::Instant::now();
        let cached = Blocker::restore_rules(include_bytes!(concat!(env!("OUT_DIR"), "/bundled-rules.dat"))).unwrap();
        eprintln!("rules: parse {:?}, restore {:?}", parse_time, t.elapsed());
        let site = "https://www.youtube.com/watch?v=example";
        let expected = parsed.cosmetic(site);
        let actual = cached.cosmetic(site);
        assert!(actual.injected_script.contains("jsonPrune("));
        assert!(actual.hide_selectors.iter().any(|rule| rule.contains("ytd-ad-slot-renderer")));
        assert_eq!(expected.hide_selectors.len(), actual.hide_selectors.len());
        assert!(socket_listed("https://stats.g.doubleclick.net/live", "https://news.example/") && !socket_listed("https://chat.news.example/", "https://news.example/"));
        for url in ["https://googleads.g.doubleclick.net/pagead/id", "https://i.ytimg.com/vi/x/hqdefault.jpg"] {
            assert_eq!(cached.matches(url, site, "xmlhttprequest", "GET").unwrap(),
                       parsed.matches(url, site, "xmlhttprequest", "GET").unwrap());
        }
    }
}
