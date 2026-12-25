// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps the profile's copies of the blocker's filter lists current: once a day, over HTTPS, from the lists' own sites.

use std::{fs, path::Path, time::Duration};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const EASY: &str = "https://easylist.to/easylist/";
const UBO: &str = "https://ublockorigin.github.io/uAssetsCDN/filters/";
/// Per profile file: the lists it joins, as (address, bundled copy).
fn sources() -> [(&'static str, Vec<(String, &'static str)>); 2] {
    let [(easylist, _), (easyprivacy, _), (filters, _), (privacy, _), (unbreak, _), (fixes, _), (badware, _), _] = browsella_blocker::BUNDLED_LISTS;
    [("network-filters.txt", vec![(format!("{EASY}easylist.txt"), easylist), (format!("{EASY}easyprivacy.txt"), easyprivacy)]),
     ("ublock-filters.txt", vec![(format!("{UBO}filters.min.txt"), filters), (format!("{UBO}privacy.min.txt"), privacy),
        (format!("{UBO}unbreak.min.txt"), unbreak), (format!("{UBO}quick-fixes.min.txt"), fixes), (format!("{UBO}badware.min.txt"), badware)])]
}

/// Checks after launch, then hourly whether a day has passed.
pub fn spawn(profile: std::path::PathBuf) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        loop {
            let stamp = profile.join("filter-lists-checked");
            let recent = fs::metadata(&stamp).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < DAY);
            if !recent && super::network_blocker::enabled() {
                // Stamped only when it worked: offline, the next hour tries again.
                match update(&profile, |url| super::updater::fetch(url, None)) {
                    Ok(()) => { let _ = fs::write(&stamp, b""); super::network_blocker::lists_changed(); }
                    Err(error) => eprintln!("Browsella: filter lists not updated: {error}"),
                }
            }
            if super::network_blocker::enabled() && super::network_blocker::page_rules_outdated(&profile) { super::network_blocker::lists_changed(); }
            std::thread::sleep(Duration::from_secs(60 * 60));
        }
    });
}

/// A whole list and not an error page or a cut-off download: it has a list's header and at least half the bundled copy's size.
/// (Quick fixes come and go, so a short bundled list has no such floor.)
fn plausible(text: &str, bundled: &str) -> bool {
    let floor = if bundled.len() > 100 * 1024 { bundled.len() / 2 } else { 64 };
    let head: String = text.chars().take(2000).collect();
    text.len() >= floor && text.len() < 6 * 1024 * 1024 && !head.contains('<') && (head.starts_with("[Adblock") || head.contains("! Title:"))
}

/// All lists or none: the files are replaced only once every list has arrived.
fn update(profile: &Path, fetch: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<(), String> {
    let mut files = Vec::new();
    for (name, lists) in sources() {
        let mut all = String::new();
        for (url, bundled) in lists {
            let text = String::from_utf8(fetch(&url)?).map_err(|_| format!("not text: {url}"))?;
            if !plausible(&text, bundled) { return Err(format!("not a filter list: {url}")); }
            all.push_str(&text);
            all.push('\n');
        }
        files.push((name, all));
    }
    for (name, text) in files { write(&profile.join(name), text.as_bytes()).map_err(|e| e.to_string())?; }
    Ok(())
}

/// Never leaves a half-written file.
pub fn write(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension("part");
    fs::write(&part, content)?;
    fs::rename(part, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_download_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("browsella-lists-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let good = |url: &str| Ok(sources().into_iter().flat_map(|(_, lists)| lists).find(|(u, _)| u == url).unwrap().1.as_bytes().to_vec());
        for bad in ["<!DOCTYPE html><title>Not found</title>", "", "[Adblock Plus 2.0]\n! Title: EasyList\n||cut.example^"] {
            let last = |url: &str| if url.ends_with("badware.min.txt") { Ok(bad.as_bytes().to_vec()) } else { good(url) };
            assert!(update(&dir, last).is_err());
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        }
        assert!(update(&dir, |_| Err("offline".into())).is_err());
        update(&dir, good).unwrap();
        let text = fs::read_to_string(dir.join("ublock-filters.txt")).unwrap();
        assert!(text.contains("uBlock filters – Badware risks") && fs::read_dir(&dir).unwrap().count() == 2);
        fs::remove_dir_all(&dir).unwrap();
    }
}
