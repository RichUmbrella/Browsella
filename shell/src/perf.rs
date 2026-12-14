// SPDX-License-Identifier: GPL-3.0-or-later
//! The Performance page's figures: Browsella's own processes read from /proc, and each tab's
//! JavaScript memory asked of its page. Measured only when the page asks (while it is open).
use cef::{rc::*, *};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, fs, time::Instant};

/// /proc reports CPU time in USER_HZ, which the kernel fixes at 100 for user space.
const TICKS_PER_SECOND: f64 = 100.0;

thread_local! {
    /// CPU ticks of each process at the last reading, for the share since then.
    static LAST: RefCell<(Option<Instant>, BTreeMap<u32, u64>)> = const { RefCell::new((None, BTreeMap::new())) };
    /// Each tab's JavaScript heap in bytes, by DevTools message, then by tab.
    static ASKED: RefCell<BTreeMap<i32, i32>> = const { RefCell::new(BTreeMap::new()) };
    /// `None`: the page answered without a figure (not loaded yet, or no `performance.memory`).
    static HEAP: RefCell<BTreeMap<i32, Option<u64>>> = const { RefCell::new(BTreeMap::new()) };
    static OBSERVERS: RefCell<BTreeMap<i32, Registration>> = const { RefCell::new(BTreeMap::new()) };
}

pub fn forget(tab: i32) {
    HEAP.with_borrow_mut(|all| { all.remove(&tab); });
    ASKED.with_borrow_mut(|all| { all.remove(&tab); });
    OBSERVERS.with_borrow_mut(|all| { all.remove(&tab); });
}

/// What a process is, from its command line.
fn kind(cmdline: &str) -> String {
    let flag = |name: &str| cmdline.split('\0').find_map(|arg| arg.strip_prefix(name)).map(str::to_owned);
    match flag("--type=").as_deref() {
        None => "Browser".into(),
        Some("renderer") => if cmdline.contains("--extension-process") { "Extension".into() } else { "Pages".into() },
        Some("gpu-process") => "Graphics".into(),
        Some("zygote") => "Zygote".into(),
        Some("utility") => match flag("--utility-sub-type=").as_deref() {
            Some(sub) if sub.contains("network") => "Network".into(),
            Some(sub) if sub.contains("audio") => "Audio".into(),
            Some(sub) if sub.contains("storage") => "Storage".into(),
            _ => "Utility".into(),
        },
        Some(other) => other.into(),
    }
}

/// `(parent pid, utime + stime)` from /proc/<pid>/stat; the name may hold spaces, so read past its ')'.
fn stat(pid: u32) -> Option<(u32, u64)> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
    // After the name: state(0) ppid(1) ... utime(11) stime(12).
    Some((fields.get(1)?.parse().ok()?, fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?))
}

/// Proportional and resident memory in KiB: PSS splits shared pages between the processes using them.
fn memory(pid: u32) -> (Option<u64>, Option<u64>) {
    let Ok(text) = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) else { return (None, None) };
    let field = |name: &str| text.lines().find_map(|line| line.strip_prefix(name)?.trim().strip_suffix("kB")?.trim().parse().ok());
    (field("Pss:"), field("Rss:"))
}

/// Browsella's process and all its descendants, as (pid, parent, CPU ticks).
fn family(root: u32) -> Vec<(u32, u32, u64)> {
    let mut all: Vec<(u32, u32, u64)> = Vec::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if let Some((parent, ticks)) = stat(pid) { all.push((pid, parent, ticks)); }
    }
    let mut ours = vec![root];
    let mut i = 0;
    while i < ours.len() {
        let parent = ours[i];
        ours.extend(all.iter().filter(|(_, p, _)| *p == parent).map(|(pid, _, _)| *pid));
        i += 1;
    }
    ours.iter().filter_map(|pid| all.iter().find(|(p, _, _)| p == pid).copied()).collect()
}

/// Asks each running tab for its JavaScript heap; answers arrive in `HeapObserver` for the next reading.
fn ask_tabs(tabs: &[(i32, Browser)]) {
    for (id, browser) in tabs {
        let Some(host) = browser.host() else { continue };
        if !OBSERVERS.with_borrow(|all| all.contains_key(id)) {
            if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut HeapObserver::new())) {
                OBSERVERS.with_borrow_mut(|all| { all.insert(*id, registration); });
            }
        }
        let Some(mut params) = dictionary_value_create() else { continue };
        params.set_string(Some(&"expression".into()), Some(&"performance.memory?.usedJSHeapSize ?? null".into()));
        params.set_bool(Some(&"returnByValue".into()), 1);
        let message = host.execute_dev_tools_method(0, Some(&"Runtime.evaluate".into()), Some(&mut params));
        if message != 0 { ASKED.with_borrow_mut(|all| { all.insert(*id, message); }); }
    }
}

wrap_dev_tools_message_observer! {
    struct HeapObserver;
    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(&self, browser: Option<&mut Browser>, message_id: i32, success: i32, result: Option<&[u8]>) {
            let Some(browser) = browser else { return };
            let id = browser.identifier();
            if ASKED.with_borrow(|all| all.get(&id) != Some(&message_id)) { return; }
            ASKED.with_borrow_mut(|all| { all.remove(&id); });
            let bytes = (success != 0).then(|| result.and_then(|r| serde_json::from_slice::<Value>(r).ok())
                .and_then(|v| v.pointer("/result/value").and_then(Value::as_u64))).flatten();
            HEAP.with_borrow_mut(|all| { all.insert(id, bytes); });
        }
    }
}

/// One reading. `tabs` are the open tabs as (id, browser, frozen); frozen tabs are not woken to ask.
pub fn reading(tabs: &[(i32, Browser, bool)]) -> Value {
    let now = Instant::now();
    let processes = family(std::process::id());
    let (elapsed, before) = LAST.with_borrow_mut(|(at, ticks)| {
        let elapsed = at.map(|t| now.duration_since(t).as_secs_f64());
        let before = std::mem::replace(ticks, processes.iter().map(|&(pid, _, t)| (pid, t)).collect());
        *at = Some(now);
        (elapsed, before)
    });
    let cmdlines: BTreeMap<u32, String> = processes.iter()
        .map(|&(pid, _, _)| (pid, fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap_or_default())).collect();
    let rows: Vec<Value> = processes.iter().map(|&(pid, _, ticks)| {
        let cmdline = &cmdlines[&pid];
        let mut name = kind(cmdline);
        // Processes forked from a zygote keep its command line: a leaf under the unsandboxed
        // zygote is the GPU process, one under the sandboxed zygote renders pages.
        if name == "Zygote" && !processes.iter().any(|&(_, parent, _)| parent == pid) {
            let mut at = pid;
            let mut unsandboxed = false;
            while let Some(&(_, parent, _)) = processes.iter().find(|&&(p, _, _)| p == at) {
                if cmdlines.get(&parent).is_some_and(|c| c.contains("--no-zygote-sandbox")) { unsandboxed = true; }
                if !cmdlines.get(&parent).is_some_and(|c| c.contains("--type=zygote")) { break; }
                at = parent;
            }
            name = if unsandboxed { "Graphics".into() } else { "Pages".into() };
        }
        let (pss, rss) = memory(pid);
        // The share of one CPU core since the last reading (none on the first).
        let cpu = elapsed.filter(|s| *s > 0.2).zip(before.get(&pid))
            .map(|(seconds, old)| ticks.saturating_sub(*old) as f64 / TICKS_PER_SECOND / seconds * 100.0);
        json!({"pid": pid, "kind": name, "pssKib": pss, "rssKib": rss, "cpu": cpu.map(|c| (c * 10.0).round() / 10.0)})
    }).collect();
    // A restored tab has no page until it is first shown: nothing to ask.
    let loaded = |b: &Browser| b.main_frame().is_some_and(|f| !CefString::from(&f.url()).to_string().is_empty());
    let running: Vec<(i32, Browser)> = tabs.iter().filter(|(_, b, frozen)| !frozen && loaded(b)).map(|(id, b, _)| (*id, b.clone())).collect();
    ask_tabs(&running);
    let heaps: Vec<Value> = tabs.iter().map(|(id, browser, frozen)| {
        let heap = HEAP.with_borrow(|all| all.get(id).copied());
        let measured = heap.is_some() || !loaded(browser);
        json!({"id": id, "frozen": frozen, "measured": measured, "jsHeapBytes": heap.flatten()})
    }).collect();
    json!({"performance": {"processes": rows, "tabs": heaps}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_processes_from_their_command_line() {
        assert_eq!(kind("/opt/browsella\0--flag"), "Browser");
        assert_eq!(kind("/opt/browsella\0--type=renderer\0--lang=en"), "Pages");
        assert_eq!(kind("/opt/browsella\0--type=renderer\0--extension-process"), "Extension");
        assert_eq!(kind("/opt/browsella\0--type=utility\0--utility-sub-type=network.mojom.NetworkService"), "Network");
        assert_eq!(kind("/opt/browsella\0--type=gpu-process"), "Graphics");
    }

    #[test]
    fn reads_this_process() {
        let me = std::process::id();
        assert!(stat(me).is_some());
        assert!(family(me).iter().any(|(pid, _, _)| *pid == me));
    }
}
