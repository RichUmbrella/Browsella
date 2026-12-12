// SPDX-License-Identifier: GPL-3.0-or-later

use adblock::engine::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::{Request, RequestError};
use adblock::resources::{MimeType, PermissionMask, Resource, ResourceType};

/// Bundled lists: (text, trusted). Trusted lists (uBlock Origin's own) may use
/// uBO's `requiresTrust` scriptlets; third-party lists may not.
pub const BUNDLED_LISTS: [(&str, bool); 6] = [
    (include_str!("../lists/easylist.txt"), false),
    (include_str!("../lists/easyprivacy.txt"), false),
    (include_str!("../lists/ublock-filters.txt"), true),
    (include_str!("../lists/ublock-privacy.txt"), true),
    (include_str!("../lists/ublock-unbreak.txt"), true),
    (include_str!("../lists/ublock-quick-fixes.txt"), true),
];
const SCRIPTLETS: &str = include_str!("../lists/ublock-scriptlets.tsv");
const TRUSTED: PermissionMask = PermissionMask::from_bits(1);

/// Owns the rules for one blocker sequence. Chromium integration must apply
/// the selected profile and site preferences before calling this matcher.
pub struct Blocker {
    engine: Engine,
}

/// Page-specific cosmetic work for one frame URL.
pub struct Cosmetic {
    /// Selectors to hide with `display: none !important`.
    pub hide_selectors: Vec<String>,
    /// JSON procedural/action filters (adblock-rust format).
    pub procedural_actions: Vec<String>,
    /// Scriptlet JavaScript to run in the page's main world before page scripts.
    pub injected_script: String,
}

impl Blocker {
    pub fn from_list(list: &str) -> Self {
        Self::from_lists(&[(list, false)])
    }

    pub fn from_lists(lists: &[(&str, bool)]) -> Self {
        let mut set = FilterSet::new(false);
        for (text, trusted) in lists {
            let permissions = if *trusted { TRUSTED } else { PermissionMask::default() };
            set.add_filter_list(preprocess(text), ParseOptions { permissions, ..Default::default() });
        }
        let mut engine = Engine::new_with_filter_set(set);
        engine.use_resources(scriptlet_resources());
        Self { engine }
    }

    pub fn bundled() -> Self {
        Self::from_lists(&BUNDLED_LISTS)
    }

    pub fn serialized_rules(&self) -> Vec<u8> {
        self.engine.serialize()
    }

    /// The caller must verify a rule snapshot before handing its bytes here.
    pub fn restore_rules(
        snapshot: &[u8],
    ) -> Result<Self, adblock::engine::DeserializationError> {
        let mut engine = Engine::default();
        engine.deserialize(snapshot)?;
        // The serialized engine stores rules only, not their scriptlet resources.
        engine.use_resources(scriptlet_resources());
        Ok(Self { engine })
    }

    pub fn matches(
        &self,
        url: &str,
        initiator: &str,
        resource_type: &str,
        method: &str,
    ) -> Result<bool, RequestError> {
        let request = Request::new(url, initiator, resource_type, method)?;
        Ok(self.engine.check_network_request(&request).should_block())
    }

    /// Hostname-specific cosmetic filters and scriptlets for `url`.
    // shortcut: generic class/id rules (`##.ad`) need a DOM-to-engine round trip
    // (`hidden_class_id_selectors`); not wired yet, so only site-specific hiding applies.
    pub fn cosmetic(&self, url: &str) -> Cosmetic {
        let resources = self.engine.url_cosmetic_resources(url);
        Cosmetic {
            hide_selectors: resources.hide_selectors.into_iter().collect(),
            procedural_actions: resources.procedural_actions.into_iter().collect(),
            injected_script: resources.injected_script,
        }
    }
}

/// uBO scriptlets converted by `scripts/build-scriptlets.py`.
fn scriptlet_resources() -> Vec<Resource> {
    let list = |field: &str| field.split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect();
    SCRIPTLETS.lines().filter_map(|line| {
        let [name, aliases, dependencies, permission, content] =
            line.split('\t').collect::<Vec<_>>().try_into().ok()?;
        Some(Resource {
            name: name.to_owned(),
            aliases: list(aliases),
            // adblock-rust 0.13 injects only `application/javascript`; it detects function-style bodies itself.
            kind: ResourceType::Mime(MimeType::ApplicationJavascript),
            content: content.to_owned(),
            dependencies: list(dependencies),
            permission: if permission == "1" { TRUSTED } else { PermissionMask::default() },
        })
    }).collect()
}

/// Applies uBO `!#if`/`!#else`/`!#endif` blocks, which adblock-rust treats as comments,
/// for a Chromium browser without HTML filtering.
fn preprocess(list: &str) -> String {
    // Each entry: whether lines inside this block are kept.
    let mut stack: Vec<bool> = Vec::new();
    let mut out = String::with_capacity(list.len());
    for line in list.lines() {
        if let Some(condition) = line.strip_prefix("!#if ") {
            let parent = stack.last().copied().unwrap_or(true);
            stack.push(parent && condition_holds(condition.trim()));
        } else if line.starts_with("!#else") {
            if let Some(top) = stack.pop() {
                let parent = stack.last().copied().unwrap_or(true);
                stack.push(parent && !top);
            }
        } else if line.starts_with("!#endif") {
            stack.pop();
        } else if stack.last().copied().unwrap_or(true) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn condition_holds(condition: &str) -> bool {
    // shortcut: uBO lists only use single tokens today; `&&`/`||`/parentheses count as false.
    let (negated, token) = match condition.strip_prefix('!') {
        Some(token) => (true, token),
        None => (false, condition),
    };
    if !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    let holds = matches!(token, "env_chromium" | "cap_ipaddress" | "ext_ublock");
    holds != negated
}

/// Whether `url` is on a different registrable domain (eTLD+1) than `top`.
/// Unparseable URLs count as third party.
pub fn third_party(url: &str, top: &str) -> bool {
    Request::new(url, top, "other", "GET").map_or(true, |request| request.is_third_party)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn third_party_uses_registrable_domain() {
        assert!(!third_party("https://cdn.example.co.uk/a.js", "https://www.example.co.uk/"));
        assert!(third_party("https://tracker.test/p", "https://news.example/"));
        assert!(third_party("http://localhost:8770/f", "http://127.0.0.1:8765/"));
        assert!(!third_party("http://127.0.0.1:8770/f", "http://127.0.0.1:8765/"));
    }

    #[test]
    fn serialized_rules_preserve_third_party_filters_and_exceptions() {
        let blocker = Blocker::from_list(
            "||ads.example^$script,third-party\n@@||ads.example/checkout.js$script",
        );
        let blocker = Blocker::restore_rules(&blocker.serialized_rules()).unwrap();
        let page = "https://shop.example/cart";
        assert!(blocker.matches("https://ads.example/ad.js", page, "script", "GET").unwrap());
        assert!(!blocker.matches("https://ads.example/checkout.js", page, "script", "GET").unwrap());
        assert!(!blocker.matches("https://ads.example/ad.js", page, "image", "GET").unwrap());
        assert!(!blocker.matches("https://ads.example/ad.js", "https://ads.example/", "script", "GET").unwrap());
    }

    #[test]
    fn preprocessor_keeps_chromium_branches() {
        let list = "a\n!#if env_firefox\nb\n!#if env_chromium\nc\n!#endif\n!#else\nd\n!#endif\n!#if !cap_html_filtering\ne\n!#endif\n!#if (x || y)\nf\n!#endif\n";
        assert_eq!(preprocess(list), "a\nd\ne\n");
    }

    #[test]
    fn scriptlets_respect_trust() {
        let rule = "example.com##+js(trusted-set-constant, a, 1)\nexample.com##+js(set-constant, b, 1)";
        let untrusted = Blocker::from_lists(&[(rule, false)]).cosmetic("https://example.com/");
        assert!(untrusted.injected_script.contains("setConstant("));
        assert!(!untrusted.injected_script.contains("trustedSetConstant("));
        let trusted = Blocker::from_lists(&[(rule, true)]).cosmetic("https://example.com/");
        assert!(trusted.injected_script.contains("trustedSetConstant("));
    }

    #[test]
    fn bundled_lists_cover_youtube_ads() {
        let start = std::time::Instant::now();
        let blocker = Blocker::bundled();
        eprintln!("bundled engine built in {:?}", start.elapsed());
        let page = blocker.cosmetic("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert!(page.injected_script.contains("jsonPrune("), "YouTube player ad pruning scriptlet");
        assert!(page.hide_selectors.iter().any(|s| s.contains("ytd-ad-slot-renderer")), "YouTube ad slot hiding");
        assert!(blocker.matches("https://googleads.g.doubleclick.net/pagead/id", "https://www.youtube.com/", "xmlhttprequest", "GET").unwrap());
        assert!(!blocker.matches("https://i.ytimg.com/vi/x/hqdefault.jpg", "https://www.youtube.com/", "image", "GET").unwrap());
        eprintln!("youtube: {} selectors, {} procedural, {} bytes script",
            page.hide_selectors.len(), page.procedural_actions.len(), page.injected_script.len());
    }
}
