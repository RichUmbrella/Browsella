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

/// What to do with one request.
#[derive(Debug, Default, PartialEq)]
pub struct Verdict {
    pub block: bool,
    /// Answer a blocked request with this harmless content (type, body), so the page doesn't break waiting for it.
    pub stand_in: Option<(String, Vec<u8>)>,
    /// The address without its tracking parameters.
    pub cleaned_url: Option<String>,
}

/// Page-specific cosmetic work for one frame URL.
pub struct Cosmetic {
    /// Selectors to hide with `display: none !important`.
    pub hide_selectors: Vec<String>,
    /// JSON procedural/action filters (adblock-rust format).
    pub procedural_actions: Vec<String>,
    /// Scriptlet JavaScript to run in the page's main world before page scripts.
    pub injected_script: String,
    /// The site turned generic rules off (`$generichide`): skip [`Blocker::generic_selectors`].
    pub generichide: bool,
    /// Selectors this site exempts from generic rules; pass back to [`Blocker::generic_selectors`].
    pub exceptions: std::collections::HashSet<String>,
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

    /// Only the lists' `$popup` rules, which adblock rejects, rewritten as `$document` rules:
    /// check a page opened in a new window or tab as a "document" from its opener.
    pub fn popups(lists: &[(&str, bool)]) -> Self {
        let rules: Vec<(String, bool)> = lists.iter().map(|(text, trusted)| (popup_rules(text), *trusted)).collect();
        Self::from_lists(&rules.iter().map(|(text, trusted)| (text.as_str(), *trusted)).collect::<Vec<_>>())
    }

    pub fn bundled() -> Self {
        Self::from_lists(&BUNDLED_LISTS)
    }

    /// The bundled lists' page rules only (hiding, scriptlets, `$generichide`): page processes never check requests.
    pub fn bundled_cosmetic() -> Self {
        let rules: Vec<(String, bool)> = BUNDLED_LISTS.iter().map(|(text, trusted)| (cosmetic_rules(text), *trusted)).collect();
        Self::from_lists(&rules.iter().map(|(text, trusted)| (text.as_str(), *trusted)).collect::<Vec<_>>())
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
        Ok(self.check(url, initiator, resource_type, method)?.block)
    }

    pub fn check(&self, url: &str, initiator: &str, resource_type: &str, method: &str) -> Result<Verdict, RequestError> {
        let request = Request::new(url, initiator, resource_type, method)?;
        let result = self.engine.check_network_request(&request);
        let block = result.should_block();
        Ok(Verdict {
            block,
            stand_in: result.redirect.filter(|_| block).as_deref().and_then(decode_data_url),
            cleaned_url: result.rewritten_url.filter(|clean| !block && clean != url),
        })
    }

    /// Hostname-specific cosmetic filters and scriptlets for `url`.
    pub fn cosmetic(&self, url: &str) -> Cosmetic {
        let resources = self.engine.url_cosmetic_resources(url);
        Cosmetic {
            hide_selectors: resources.hide_selectors.into_iter().collect(),
            procedural_actions: resources.procedural_actions.into_iter().collect(),
            injected_script: resources.injected_script,
            generichide: resources.generichide,
            exceptions: resources.exceptions,
        }
    }

    /// Generic rules (`##.ad`, `###banner`) that match class names and ids seen on a page.
    pub fn generic_selectors(&self, classes: &[String], ids: &[String], exceptions: &std::collections::HashSet<String>) -> Vec<String> {
        self.engine.hidden_class_id_selectors(classes, ids, exceptions)
    }
}

/// Harmless content for `$redirect` rules, under uBO's names.
// shortcut: no media and no fakes of whole ad libraries (google-ima.js): those requests are only blocked,
// as before. Upgrade by converting uBO's web_accessible_resources if sites break on them.
fn stand_ins() -> Vec<Resource> {
    // (name, uBO's other name, type, base64 content)
    [
        ("noop.js", "noopjs", MimeType::ApplicationJavascript, "KGZ1bmN0aW9uKCl7fSkoKTs="), // (function(){})();
        ("noop.txt", "nooptext", MimeType::TextPlain, ""),
        ("noop.html", "noopframe", MimeType::TextHtml, "PCFET0NUWVBFIGh0bWw+"), // <!DOCTYPE html>
        ("noop.css", "noopcss", MimeType::TextCss, ""),
        ("noop.json", "noopjson", MimeType::ApplicationJson, "e30="), // {}
        ("empty", "", MimeType::TextPlain, ""),
        ("noop-vast3.xml", "noopvast-3.0", MimeType::TextXml, "PFZBU1QgdmVyc2lvbj0iMy4wIj48L1ZBU1Q+"), // <VAST version="3.0"></VAST>
        ("noop-vmap1.xml", "noopvmap-1.0", MimeType::TextXml, "PHZtYXA6Vk1BUCB4bWxuczp2bWFwPSJodHRwOi8vd3d3LmlhYi5uZXQvdmlkZW9zdWl0ZS92bWFwIiB2ZXJzaW9uPSIxLjAiPjwvdm1hcDpWTUFQPg=="), // <vmap:VMAP xmlns:vmap="http://www.iab.net/videosuite/vmap" version="1.0"></vmap:VMAP>
        ("1x1.gif", "1x1-transparent.gif", MimeType::ImageGif, "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"),
        ("2x2.png", "2x2-transparent.png", MimeType::ImagePng, "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAC0lEQVR42mNgQAcAABIAAeRVjecAAAAASUVORK5CYII="),
        ("3x2.png", "3x2-transparent.png", MimeType::ImagePng, "iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAC0lEQVR42mNgwAUAABoAAS+Yl6YAAAAASUVORK5CYII="),
        ("32x32.png", "32x32-transparent.png", MimeType::ImagePng, "iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAAGklEQVR42u3BAQEAAACCIP+vbkhAAQAAAO8GECAAAcm1w7EAAAAASUVORK5CYII="),
    ].into_iter().map(|(name, alias, kind, content)| Resource {
        name: name.into(),
        aliases: if alias.is_empty() { Vec::new() } else { vec![alias.into()] },
        kind: ResourceType::Mime(kind),
        content: content.into(),
        dependencies: Vec::new(),
        permission: PermissionMask::default(),
    }).collect()
}

/// The engine hands a stand-in over as `data:<type>;base64,<body>`.
fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let (kind, body) = url.strip_prefix("data:")?.split_once(";base64,")?;
    let (mut bytes, mut bits, mut held) = (Vec::new(), 0u32, 0);
    for byte in body.bytes().take_while(|b| *b != b'=') {
        let value = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|c| *c == byte)?;
        bits = (bits << 6) | value as u32;
        held += 6;
        if held >= 8 { held -= 8; bytes.push((bits >> held) as u8); }
    }
    Some((kind.to_owned(), bytes))
}

/// uBO scriptlets converted by `scripts/build-scriptlets.py`, and the stand-ins.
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
    }).chain(stand_ins()).collect()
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

/// A whole ad or tracker domain (`||ads.example^`, maybe `$third-party`): a new window there is only an ad.
fn ad_domain(line: &str) -> Option<&str> {
    let (pattern, options) = line.split_once('$').map_or((line, ""), |(p, o)| (p, o));
    let host = pattern.strip_prefix("||")?.strip_suffix('^')?;
    let plain = !host.is_empty() && host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    (plain && matches!(options, "" | "third-party" | "3p")).then_some(pattern)
}

fn cosmetic_rules(list: &str) -> String {
    let page_rule = |line: &str| line.match_indices('#').any(|(at, _)| line[at + 1..].trim_start_matches(['@', '?', '$', '%']).starts_with('#'))
        || line.rsplit_once('$').is_some_and(|(_, options)| options.split(',').any(|o| matches!(o, "generichide" | "ghide" | "elemhide" | "ehide" | "specifichide" | "shide")));
    preprocess(list).lines().filter(|line| !line.starts_with('!') && page_rule(line)).map(|line| format!("{line}\n")).collect()
}

fn popup_rules(list: &str) -> String {
    preprocess(list).lines().filter(|line| !line.starts_with('!')).filter_map(|line| {
        if let Some(pattern) = ad_domain(line) { return Some(format!("{pattern}$document,third-party\n")); }
        let (pattern, options) = line.rsplit_once('$')?;
        let options: Vec<&str> = options.split(',').collect();
        // uBO's `$all` includes pop-ups.
        if !options.iter().any(|o| matches!(*o, "popup" | "all")) { return None; }
        let kept: Vec<&str> = options.into_iter().filter(|o| !matches!(*o, "popup" | "all" | "doc" | "document")).collect();
        Some(format!("{pattern}${}\n", kept.into_iter().chain(["document"]).collect::<Vec<_>>().join(",")))
    }).collect()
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
    fn generic_rules_match_seen_classes_and_ids() {
        let blocker = Blocker::from_list("##.ad-box\n###top-banner\nquiet.example#@#.ad-box\n@@||plain.example^$generichide");
        let page = blocker.cosmetic("https://news.example/");
        let found = blocker.generic_selectors(&["ad-box".into(), "story".into()], &["top-banner".into()], &page.exceptions);
        assert!(!page.generichide && found.contains(&".ad-box".into()) && found.contains(&"#top-banner".into()) && found.len() == 2);
        let quiet = blocker.cosmetic("https://quiet.example/");
        assert!(blocker.generic_selectors(&["ad-box".into()], &[], &quiet.exceptions).is_empty());
        assert!(blocker.cosmetic("https://plain.example/").generichide);
        let restored = Blocker::restore_rules(&blocker.serialized_rules()).unwrap();
        assert_eq!(restored.generic_selectors(&["ad-box".into()], &[], &page.exceptions), vec![".ad-box".to_string()]);
        let bundled = Blocker::bundled();
        assert!(!bundled.cosmetic("https://news.example/").generichide);
        assert!(bundled.generic_selectors(&["a-sponsor".into()], &["above-fold-ad".into()], &bundled.cosmetic("https://news.example/").exceptions).len() == 2);
    }

    #[test]
    fn cosmetic_engine_gives_pages_the_same_rules() {
        let (full, page) = (Blocker::bundled(), Blocker::bundled_cosmetic());
        assert!(page.serialized_rules().len() * 2 < full.serialized_rules().len());
        assert!(!page.matches("https://doubleclick.net/ad.js", "https://news.example/", "script", "GET").unwrap());
        for url in ["https://news.example/", "https://www.youtube.com/watch?v=x", "https://www.reddit.com/", "https://www.yahoo.com/", "https://jetzt.de/"] {
            let (a, b) = (full.cosmetic(url), page.cosmetic(url));
            let sorted = |mut v: Vec<String>| { v.sort(); v };
            assert_eq!(sorted(a.hide_selectors), sorted(b.hide_selectors), "{url}");
            let lines = |s: &str| { let mut v: Vec<String> = s.lines().map(str::to_owned).collect(); v.sort(); v };
            assert_eq!(lines(&a.injected_script), lines(&b.injected_script), "{url}");
            assert_eq!((a.generichide, a.exceptions.clone()), (b.generichide, b.exceptions), "{url}");
            let seen = (["ad-box".into(), "a-sponsor".into(), "story".into()], ["above-fold-ad".into(), "top-banner".into()]);
            assert_eq!(full.generic_selectors(&seen.0, &seen.1, &a.exceptions), page.generic_selectors(&seen.0, &seen.1, &a.exceptions), "{url}");
        }
    }

    #[test]
    fn popup_rules_block_new_windows_only() {
        let lists = "||pop.example^$popup,third-party\n&popunder=$popup\n@@||pop.example/ok$popup\n||net.example/path.js\n||ads.example^$third-party\n||all.example^$all\n||swap.example^$doc,removeparam=x\n!#if env_firefox\n||ff.example^$popup\n!#endif";
        let blocker = Blocker::popups(&[(lists, false)]);
        let open = |url: &str| blocker.matches(url, "https://news.example/", "document", "GET").unwrap();
        assert!(open("https://pop.example/x") && open("https://a.example/?x=1&popunder=1"));
        // A whole ad domain, or `$all`: a new window there is an ad too.
        assert!(open("https://ads.example/click?id=1") && open("https://all.example/"));
        assert!(!open("https://pop.example/ok") && !open("https://net.example/path.js") && !open("https://ff.example/") && !open("https://swap.example/"));
        assert!(!blocker.matches("https://ads.example/x", "https://ads.example/", "document", "GET").unwrap());
        assert!(!blocker.matches("https://pop.example/x", "https://pop.example/", "document", "GET").unwrap());
    }

    #[test]
    fn blocked_requests_get_stand_ins_and_tracking_parameters_go() {
        let blocker = Blocker::from_list("||ads.example/a.js$script,redirect=noopjs\n||ads.example/p.gif$image,redirect=1x1.gif\n||ads.example/ima.js$script,redirect=google-ima.js\n$removeparam=utm_source\n||keep.example^$removeparam=id");
        let blocker = Blocker::restore_rules(&blocker.serialized_rules()).unwrap();
        let check = |url: &str, kind: &str| blocker.check(url, "https://news.example/", kind, "GET").unwrap();
        assert_eq!(check("https://ads.example/a.js", "script").stand_in, Some(("application/javascript".into(), b"(function(){})();".to_vec())));
        let gif = check("https://ads.example/p.gif", "image").stand_in.unwrap();
        assert!(gif.0 == "image/gif" && gif.1.starts_with(b"GIF89a") && gif.1.ends_with(b";"));
        // No stand-in: still blocked.
        assert_eq!(check("https://ads.example/ima.js", "script"), Verdict { block: true, ..Default::default() });
        let clean = |url: &str| blocker.check(url, url, "document", "GET").unwrap().cleaned_url;
        assert_eq!(clean("https://shop.example/a?id=1&utm_source=x"), Some("https://shop.example/a?id=1".into()));
        assert_eq!(clean("https://shop.example/a?id=1"), None);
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
