// SPDX-License-Identifier: GPL-3.0-or-later

mod translate;

use adblock::engine::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::{Request, RequestError};
use adblock::resources::{MimeType, PermissionMask, Resource, ResourceType};

/// Bundled lists: (text, trusted). Trusted lists (uBlock Origin's own) may use
/// uBO's `requiresTrust` scriptlets; third-party lists may not.
pub const BUNDLED_LISTS: [(&str, bool); 8] = [
    (include_str!("../lists/easylist.txt"), false),
    (include_str!("../lists/easyprivacy.txt"), false),
    (include_str!("../lists/ublock-filters.txt"), true),
    (include_str!("../lists/ublock-privacy.txt"), true),
    (include_str!("../lists/ublock-unbreak.txt"), true),
    (include_str!("../lists/ublock-quick-fixes.txt"), true),
    (include_str!("../lists/ublock-badware.txt"), true),
    (OWN_LIST, false),
];
/// Browsella's own rules: stays when the others are replaced by updated copies.
pub const OWN_LIST: &str = include_str!("../lists/browsella.txt");
const SCRIPTLETS: &str = include_str!("../lists/ublock-scriptlets.tsv");
const REDIRECTS: &str = include_str!("../lists/ublock-redirects.tsv");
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
    pub fn bundled_cosmetic() -> Self { Self::cosmetic_from_lists(&BUNDLED_LISTS) }

    pub fn cosmetic_from_lists(lists: &[(&str, bool)]) -> Self {
        let rules: Vec<(String, bool)> = lists.iter().map(|(text, trusted)| (cosmetic_rules(text), *trusted)).collect();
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

    /// The lists' extra content security policies for a page or frame (`$csp`), one per entry.
    pub fn csp(&self, url: &str) -> Vec<String> {
        // shortcut: a frame counts as its own page, so `$csp` rules limited to the embedding site miss it.
        Request::new(url, url, "document", "GET").ok().and_then(|request| self.engine.get_csp_directives(&request))
            .map(|all| all.split(',').map(|policy| policy.trim().to_owned()).collect()).unwrap_or_default()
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

/// Harmless content for `$redirect` rules: uBO's own files, converted by `scripts/build-scriptlets.py`.
fn stand_ins() -> Vec<Resource> {
    REDIRECTS.lines().filter_map(|line| {
        let [name, aliases, extension, permission, content] = line.split('\t').collect::<Vec<_>>().try_into().ok()?;
        Some(Resource {
            name: name.to_owned(),
            aliases: aliases.split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect(),
            kind: ResourceType::Mime(MimeType::from_extension(&format!(".{extension}"))),
            content: content.to_owned(),
            dependencies: Vec::new(),
            permission: if permission == "1" { TRUSTED } else { PermissionMask::default() },
        })
    }).collect()
}

/// The engine hands a stand-in over as `data:<type>;base64,<body>`.
fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let (kind, body) = url.strip_prefix("data:")?.split_once(";base64,")?;
    Some((kind.to_owned(), decode_base64(body)?))
}

pub(crate) fn decode_base64(body: &str) -> Option<Vec<u8>> {
    let (mut bytes, mut bits, mut held) = (Vec::new(), 0u32, 0);
    for byte in body.bytes().take_while(|b| *b != b'=') {
        let value = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|c| *c == byte)?;
        bits = (bits << 6) | value as u32;
        held += 6;
        if held >= 8 { held -= 8; bytes.push((bits >> held) as u8); }
    }
    Some(bytes)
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
/// for a Chromium browser without HTML filtering, and rewrites rules it would reject (`translate`).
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
            for rule in translate::translate(line) {
                out.push_str(&rule);
                out.push('\n');
            }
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

/// FNV-1a.
fn hash(host: &str) -> u64 { host.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }

/// The lists' whole-host rules (`||ads.example^`) as sorted 8-byte hashes, for `host_listed`.
/// A host any exception rule names is left out: this table can't tell when the exception applies.
pub fn listed_hosts(lists: &[(&str, bool)]) -> Vec<u8> {
    let (mut hosts, mut kept) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    for (text, _) in lists {
        for line in preprocess(text).lines() {
            if let Some(exception) = line.strip_prefix("@@||") {
                let (pattern, options) = exception.split_once('$').unwrap_or((exception, ""));
                // Exceptions for one path or another kind of request don't concern a socket.
                let every_kind = options.split(',').all(|o| o.is_empty() || o == "important" || o.contains('=') || matches!(o.trim_start_matches('~'), "3p" | "1p" | "third-party" | "first-party"));
                if options.split(',').any(|o| o == "websocket") || every_kind && pattern.ends_with('^') { kept.insert(hash(pattern.split(['^', '/', '*', ':']).next().unwrap_or(""))); }
            }
            else if let Some(host) = ad_domain(line) { hosts.insert(hash(&host[2..host.len() - 1])); }
        }
    }
    hosts.difference(&kept).flat_map(|h| h.to_be_bytes()).collect()
}

/// Is `host`, or a domain it is under, in a `listed_hosts` table?
pub fn host_listed(table: &[u8], host: &str) -> bool {
    let entry = |i: usize| u64::from_be_bytes(table[i * 8..i * 8 + 8].try_into().unwrap());
    let listed = |name: &str| {
        let (mut low, mut high, wanted) = (0, table.len() / 8, hash(name));
        while low < high { let mid = (low + high) / 2; match entry(mid).cmp(&wanted) { std::cmp::Ordering::Equal => return true, std::cmp::Ordering::Less => low = mid + 1, _ => high = mid } }
        false
    };
    std::iter::successors(Some(host), |name| name.split_once('.').map(|(_, rest)| rest)).filter(|name| name.contains('.')).any(listed)
}

/// The lists' `$urlskip` rules: pages that only pass the visitor on, often past a tracker or an ad.
pub struct Skips(Vec<(translate::Skip, Blocker)>);

impl Skips {
    pub fn from_lists(lists: &[(&str, bool)]) -> Self {
        let mut rules: std::collections::BTreeMap<translate::Skip, String> = Default::default();
        for (text, _) in lists.iter().filter(|(_, trusted)| *trusted) {
            // Only the lines that matter: this runs when the first page opens.
            let few: String = text.lines().filter(|line| line.starts_with("!#") || line.contains("urlskip=")).flat_map(|line| [line, "\n"]).collect();
            for (rule, skip) in preprocess(&few).lines().filter(|line| !line.starts_with('!')).filter_map(translate::Skip::parse) {
                let all = rules.entry(skip).or_default();
                all.push_str(&rule);
                all.push('\n');
            }
        }
        Self(rules.into_iter().map(|(skip, rules)| {
            // No scriptlets: a copy of them all in each engine would be slow and large.
            let mut set = FilterSet::new(false);
            set.add_filter_list(rules, ParseOptions::default());
            (skip, Blocker { engine: Engine::new_with_filter_set(set) })
        }).collect())
    }

    /// Where the page at `url` leads.
    pub fn target(&self, url: &str) -> Option<String> {
        self.0.iter().filter(|(_, rules)| rules.matches(url, url, "document", "GET").unwrap_or(false)).find_map(|(skip, _)| skip.target(url))
    }
}

fn cosmetic_rules(list: &str) -> String {
    let page_rule = |line: &str| line.match_indices('#').any(|(at, _)| line[at + 1..].trim_start_matches(['@', '?', '$', '%']).starts_with('#'))
        || line.rsplit_once('$').is_some_and(|(_, options)| options.split(',').any(|o| matches!(o, "generichide" | "ghide" | "elemhide" | "ehide" | "specifichide" | "shide") || o.starts_with("csp")));
    preprocess(list).lines().filter(|line| !line.starts_with('!') && page_rule(line)).map(|line| format!("{line}\n")).collect()
}

fn popup_rules(list: &str) -> String {
    preprocess(list).lines().filter(|line| !line.starts_with('!')).filter_map(|line| {
        if let Some(pattern) = ad_domain(line) { return Some(format!("{pattern}$document,third-party\n")); }
        let (pattern, options) = line.rsplit_once('$')?;
        let options: Vec<&str> = options.split(',').collect();
        // uBO's `$all` includes pop-ups.
        if !options.iter().any(|o| matches!(*o, "popup" | "popunder" | "all")) { return None; }
        let kept: Vec<&str> = options.into_iter().filter(|o| !matches!(*o, "popup" | "popunder" | "all" | "doc" | "document")).collect();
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
    fn listed_hosts_cover_their_subdomains_and_skip_excepted_ones() {
        let table = listed_hosts(&[("||ads.example^\n||track.example^$third-party\n||kept.example^\n@@||kept.example^$websocket\n@@||ads.example/ok$image\n@@||track.example^$script\n||one.example^$script\n||path.example/x", false)]);
        for (host, listed) in [("ads.example", true), ("a.b.ads.example", true), ("track.example", true), ("example", false),
            ("notads.example", false), ("kept.example", false), ("one.example", false), ("path.example", false)] {
            assert_eq!(host_listed(&table, host), listed, "{host}");
        }
        assert!(host_listed(&listed_hosts(&BUNDLED_LISTS), "stats.g.doubleclick.net") && !host_listed(&[], "ads.example"));
    }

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
        let blocker = Blocker::from_list("||ads.example/a.js$script,redirect=noopjs\n||ads.example/p.gif$image,redirect=1x1.gif\n||ads.example/ima.js$script,redirect=no-such-file.js\n$removeparam=utm_source\n||keep.example^$removeparam=id");
        let blocker = Blocker::restore_rules(&blocker.serialized_rules()).unwrap();
        let check = |url: &str, kind: &str| blocker.check(url, "https://news.example/", kind, "GET").unwrap();
        assert_eq!(check("https://ads.example/a.js", "script").stand_in, Some(("application/javascript".into(), check("https://ads.example/a.js", "script").stand_in.unwrap().1)));
        assert!(check("https://ads.example/a.js", "script").stand_in.unwrap().1.starts_with(b"(function() {"));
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
        assert!(!page.injected_script.contains("serverContract"), "player reloads YouTube refuses");
        assert!(page.hide_selectors.iter().any(|s| s.contains("ytd-ad-slot-renderer")), "YouTube ad slot hiding");
        assert!(blocker.matches("https://googleads.g.doubleclick.net/pagead/id", "https://www.youtube.com/", "xmlhttprequest", "GET").unwrap());
        assert!(!blocker.matches("https://i.ytimg.com/vi/x/hqdefault.jpg", "https://www.youtube.com/", "image", "GET").unwrap());
        eprintln!("youtube: {} selectors, {} procedural, {} bytes script",
            page.hide_selectors.len(), page.procedural_actions.len(), page.injected_script.len());
    }

    /// A lost quote here is broken JSON for the page: YouTube then said "You're offline" on every video with ads.
    #[test]
    fn replacements_keep_their_quotes() {
        let script = |rule: &str| Blocker::from_lists(&[(rule, true)]).cosmetic("https://a.example/").injected_script;
        assert!(script(r#"||a.example/api?$xhr,1p,replace=/"adSlots"/"no_ads"/"#).contains(r#""\"no_ads\"""#));
        assert!(script(r#"||a.example/api?$xhr,1p,replace=/"on":true/"on":false\,"b":1/"#).contains(r#""\"on\":false,\"b\":1""#));
    }

    /// A rule for a scriptlet or stand-in we don't have does nothing, silently: 1,900 once did.
    #[test]
    fn every_name_in_the_lists_exists() {
        let names: std::collections::HashSet<String> = scriptlet_resources().into_iter().flat_map(|r| r.aliases.into_iter().chain([r.name])).collect();
        let mut missing = std::collections::BTreeSet::new();
        for (text, trusted) in BUNDLED_LISTS.iter().filter(|(_, trusted)| *trusted) {
            for line in preprocess(text).lines().filter(|line| !line.starts_with('!')) {
                if let Some(call) = line.split_once("##+js(").map(|(_, call)| call.split([',', ')']).next().unwrap_or_default().trim()) {
                    let file = if call.ends_with(".js") { call.to_owned() } else { format!("{call}.js") };
                    if !call.is_empty() && !names.contains(&file) { missing.insert(call.to_owned()); }
                } else if let Some((_, options)) = translate::split_options(line).filter(|_| *trusted && !line.contains("##")) {
                    for name in options.iter().filter_map(|o| o.strip_prefix("redirect=").or_else(|| o.strip_prefix("redirect-rule="))) {
                        let name = name.rsplit_once(':').filter(|(_, n)| n.bytes().all(|b| b.is_ascii_digit() || b == b'-')).map_or(name, |(name, _)| name);
                        if !names.contains(name) && name != "none" { missing.insert(name.to_owned()); }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "no such resource: {missing:?}");
    }

    #[test]
    fn scriptlets_the_lists_use_most_are_injected() {
        for call in ["acs, foo, bar", "aeld, click, x", "acis, foo", "noeval", "nofab", "set-constant, a, 1", "nowoif", "rmnt, script, x"] {
            let page = Blocker::from_lists(&[(&format!("example.com##+js({call})"), true)]).cosmetic("https://example.com/");
            assert!(page.injected_script.len() > 100, "{call}");
        }
    }

    #[test]
    fn translated_rules_work() {
        let blocker = Blocker::from_lists(&[("*$script,3p,denyallow=cdn.example,domain=news.example\n||pay.example^$csp=worker-src 'none'\n||scam.example^$doc", true)]);
        let blocker = Blocker::restore_rules(&blocker.serialized_rules()).unwrap();
        let script = |url: &str| blocker.matches(url, "https://news.example/", "script", "GET").unwrap();
        assert!(script("https://ads.example/a.js") && !script("https://cdn.example/a.js") && !script("https://news.example/a.js"));
        assert_eq!(blocker.csp("https://pay.example/x"), ["worker-src 'none'"]);
        assert!(blocker.csp("https://news.example/").is_empty());
        assert!(blocker.matches("https://scam.example/", "https://scam.example/", "document", "GET").unwrap());
    }

    #[test]
    fn bundled_skips_reach_the_target() {
        let skips = Skips::from_lists(&BUNDLED_LISTS);
        eprintln!("{} kinds of skip", skips.0.len());
        assert!(skips.0.len() > 40);
        assert_eq!(skips.target("https://news.example/?url=https%3A%2F%2Fa.example%2F"), None);
        assert_eq!(Skips::from_lists(&[("||go.example^$doc,urlskip=?to", true)]).target("https://go.example/?to=https%3A%2F%2Fa.example%2F").as_deref(), Some("https://a.example/"));
    }
}
