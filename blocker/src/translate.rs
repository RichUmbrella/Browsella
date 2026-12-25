// SPDX-License-Identifier: GPL-3.0-or-later
//! uBlock Origin rules adblock-rust rejects, rewritten as rules it knows with the same effect.

/// Splits at `at` where it isn't escaped with a backslash.
fn split_plain(text: &str, at: char) -> Vec<&str> {
    let (mut parts, mut start, mut escaped) = (Vec::new(), 0, false);
    for (i, c) in text.char_indices() {
        if escaped { escaped = false; continue; }
        if c == '\\' { escaped = true; }
        else if c == at { parts.push(&text[start..i]); start = i + c.len_utf8(); }
    }
    parts.push(&text[start..]);
    parts
}

/// A network rule's pattern and options. A `$` can also be part of a regular expression, so what follows must look like options.
pub fn split_options(line: &str) -> Option<(&str, Vec<&str>)> {
    line.match_indices('$').find_map(|(at, _)| {
        let options = split_plain(&line[at + 1..], ',');
        let name = |option: &str| option.trim_start_matches('~').split('=').next().unwrap_or_default().to_owned();
        let known = !options[0].is_empty() && name(options[0]).bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        known.then(|| (&line[..at], options))
    })
}

fn value<'a>(options: &[&'a str], names: &[&str]) -> Option<&'a str> {
    options.iter().find_map(|option| option.split_once('=').filter(|(name, _)| names.contains(name)).map(|(_, value)| value))
}

fn escape_commas(text: &str) -> String { split_plain(text, ',').join("\\,") }

/// `text` as one scriptlet argument. Quotes around an argument are dropped, so text that starts with one goes inside another kind.
fn argument(text: &str) -> Option<String> {
    if !text.starts_with(['"', '\'', '`']) { return Some(escape_commas(text)); }
    let quote = ['\'', '"', '`'].into_iter().find(|quote| !text.contains(*quote))?;
    Some(format!("{quote}{}{quote}", text.replace("\\,", ",")))
}

/// `line`, or the rules that stand for it (none: it has no equivalent and adblock-rust drops it anyway).
pub fn translate(line: &str) -> Vec<String> {
    // shortcut: uBO reloads YouTube's player with altered requests as soon as it buffers; YouTube refuses those and the video
    // never starts. Left alone it starts after a few seconds, without the ad. Drop this once uBO's own rule works (2026-12-25).
    if line.starts_with("www.youtube.com##+js(rpnt, script,") && line.contains("serverContract") { return Vec::new(); }
    if let Some((domains, rule)) = line.split_once("##^").or_else(|| line.split_once("#@#^")) {
        return html_filter(domains, rule, line.contains("#@#^")).into_iter().collect();
    }
    if !["denyallow=", "replace=", "reason="].iter().any(|option| line.contains(option)) || line.contains("##") { return vec![line.to_owned()]; }
    let Some((pattern, options)) = split_options(line) else { return vec![line.to_owned()] };
    if let Some(replace) = value(&options, &["replace"]) { return replace_rule(pattern, &options, replace); }
    // `denyallow=a|b` is `to=~a|~b`; `reason=` only words a warning page.
    let denied = value(&options, &["denyallow"]);
    let mut kept: Vec<String> = options.iter().filter(|o| !["denyallow=", "reason=", "to="].iter().any(|name| o.starts_with(name))).map(|o| o.to_string()).collect();
    let to: Vec<String> = value(&options, &["to"]).into_iter().flat_map(|to| to.split('|').map(str::to_owned))
        .chain(denied.into_iter().flat_map(|hosts| hosts.split('|').map(|host| format!("~{host}")))).collect();
    if !to.is_empty() { kept.push(format!("to={}", to.join("|"))); }
    vec![format!("{pattern}${}", kept.join(","))]
}

/// HTML filters edit the page's source. A script is emptied as it is added instead (uBO's own way
/// without source editing); other elements are hidden.
fn html_filter(domains: &str, rule: &str, exception: bool) -> Option<String> {
    if domains.is_empty() || rule.starts_with("responseheader(") { return None; }
    let mark = if exception { "#@#" } else { "##" };
    if rule.starts_with("script") {
        let text = rule.split_once(":has-text(")?.1.strip_suffix(')')?;
        if text.contains(":has-text(") { return None; }
        return Some(format!("{domains}{mark}+js(rmnt, script, {})", escape_commas(text)));
    }
    let head = rule.split(['[', '.', '#', ':', ' ', '>']).next().unwrap_or_default();
    (!matches!(head, "html" | "head" | "meta" | "link" | "source" | "template")).then(|| format!("{domains}{mark}{rule}"))
}

/// `$replace` edits a response. In the page: requests of its scripts through uBO's response
/// scriptlets, the page itself through its inline scripts' text.
// shortcut: replaced script files and frames of unnamed sites stay as they are; that needs a response filter in the shell.
fn replace_rule(pattern: &str, options: &[&str], replace: &str) -> Vec<String> {
    let has = |names: &[&str]| options.iter().any(|option| names.contains(option));
    let parts = split_plain(replace, '/');
    let ["", find, with, flags] = parts[..] else { return Vec::new() };
    if pattern.starts_with("@@") { return Vec::new(); }
    let host = pattern.strip_prefix("||").map(|rest| rest.split(['/', '^', '*', '?']).next().unwrap_or_default()).filter(|host| host.contains('.') && !host.ends_with('.'));
    let sites = match value(options, &["domain", "from"]) {
        Some(sites) if sites.contains(['~', '/']) => return Vec::new(),
        Some(sites) => sites.replace('|', ","),
        None if has(&["3p", "third-party"]) => return Vec::new(),
        None => match host { Some(host) => host.to_owned(), None => return Vec::new() },
    };
    let (find, Some(with)) = (format!("/{}/{flags}", escape_commas(find)), argument(with)) else { return Vec::new() };
    if has(&["xhr", "xmlhttprequest"]) {
        let url = if pattern == "*" || pattern.is_empty() { "*".to_owned() } else { format!("/{}/", url_regex(pattern)) };
        ["trusted-replace-xhr-response", "trusted-replace-fetch-response"].iter()
            .map(|name| format!("{sites}##+js({name}, {find}, {with}, {url})")).collect()
    } else if has(&["doc", "document", "frame", "subdocument"]) || !has(&["script", "stylesheet", "css", "image"]) {
        vec![format!("{sites}##+js(trusted-rpnt, script, {find}, {with})")]
    } else { Vec::new() }
}

/// A filter's address pattern as a JavaScript regular expression's source.
fn url_regex(pattern: &str) -> String {
    if let Some(regex) = pattern.strip_prefix('/').and_then(|p| p.strip_suffix('/')).filter(|p| !p.is_empty()) { return escape_commas(regex); }
    let (start, rest) = match pattern.strip_prefix("||") { Some(rest) => ("", rest), None => pattern.strip_prefix('|').map_or(("", pattern), |rest| ("^", rest)) };
    let mut out = start.to_owned();
    for c in rest.chars() {
        match c {
            '*' => out.push_str(".*"),
            '^' => out.push_str("(?:[^\\w.%-]|$)"),
            ',' => out.push_str("\\,"),
            c if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '%' | '=' | '&' | ':' | ';' | '~' | '@' | '!') || !c.is_ascii() => out.push(c),
            c => { out.push('\\'); out.push(c); }
        }
    }
    out
}

/// Where a `$urlskip` rule finds the address a redirecting page leads to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Skip { parameter: String, base64: bool, https: bool }

impl Skip {
    /// The rule without its `urlskip` option, and the steps.
    // shortcut: only `?name` with -base64, -uricomponent and +https (three in four rules); regular expressions are left out.
    pub fn parse(line: &str) -> Option<(String, Self)> {
        let (pattern, options) = split_options(line)?;
        let mut steps = value(&options, &["urlskip"])?.split(' ');
        let mut skip = Skip { parameter: steps.next()?.strip_prefix('?').filter(|name| !name.is_empty())?.to_owned(), base64: false, https: false };
        for step in steps {
            match step { "-base64" => skip.base64 = true, "+https" => skip.https = true, "-uricomponent" => {} _ => return None }
        }
        let mut kept: Vec<&str> = options.into_iter().filter(|o| !o.starts_with("urlskip=") && !matches!(*o, "doc" | "document")).collect();
        kept.push("document");
        Some((format!("{pattern}${}", kept.join(",")), skip))
    }

    /// The address `url` leads to: always another web page.
    pub fn target(&self, url: &str) -> Option<String> {
        let query = url.split_once('?')?.1.split('#').next()?;
        let raw = query.split('&').find_map(|pair| pair.split_once('=').filter(|(name, _)| *name == self.parameter))?.1;
        let mut target = percent_decode(raw)?;
        if self.base64 { target = String::from_utf8(super::decode_base64(&target.replace('-', "+").replace('_', "/"))?).ok()?; }
        // An address encoded twice.
        if target.starts_with("http%3A") || target.starts_with("https%3A") { target = percent_decode(&target)?; }
        if self.https { if let Some(rest) = target.strip_prefix("http://") { target = format!("https://{rest}"); } }
        let web = target.starts_with("https://") || target.starts_with("http://");
        (web && target != url && !target.chars().any(|c| c.is_control() || c == ' ')).then_some(target)
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let (bytes, mut out, mut i) = (text.as_bytes(), Vec::with_capacity(text.len()), 0);
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match hex { Some(byte) => { out.push(byte); i += 3; } None => { out.push(bytes[i]); i += 1; } }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_rules_become_known_ones() {
        let one = |line: &str| { let all = translate(line); assert_eq!(all.len(), 1, "{line}: {all:?}"); all[0].clone() };
        assert_eq!(one("*$script,3p,denyallow=a.com|b.net,domain=x.org"), "*$script,3p,domain=x.org,to=~a.com|~b.net");
        assert_eq!(one("||x.org^$doc,reason=tracker"), "||x.org^$doc");
        assert_eq!(one("a.tv##^script:has-text(/ab{2,4}/)"), "a.tv##+js(rmnt, script, /ab{2\\,4}/)");
        assert_eq!(one("a.tv#@#^script:has-text(x)"), "a.tv#@#+js(rmnt, script, x)");
        assert_eq!(one("a.tv##^.ad"), "a.tv##.ad");
        assert!(translate("a.tv##^responseheader(location)").is_empty());
        assert_eq!(translate(r#"||a.tv/list?$xhr,1p,replace=/"ads":\[.*?\]\,/"none"/g"#), [
            r#"a.tv##+js(trusted-replace-xhr-response, /"ads":\[.*?\]\,/g, '"none"', /a\.tv\/list\?/)"#,
            r#"a.tv##+js(trusted-replace-fetch-response, /"ads":\[.*?\]\,/g, '"none"', /a\.tv\/list\?/)"#]);
        assert_eq!(one("||a.tv^$doc,replace=/popunder//"), "a.tv##+js(trusted-rpnt, script, /popunder/, )");
        assert!(translate("www.youtube.com##+js(rpnt, script, /(\\(function serverContract\\(\\)|^if)/, x)").is_empty());
        // Everything else stays as it is.
        for line in ["||ads.example^", "a.tv##.ad", "/x\\.js$/$script,3p", "@@||a.tv^$ghide"] { assert_eq!(one(line), line); }
    }

    #[test]
    fn redirecting_pages_are_skipped() {
        let (rule, skip) = Skip::parse("||go.example/out?*url=$doc,urlskip=?url").unwrap();
        assert_eq!(rule, "||go.example/out?*url=$document");
        assert_eq!(skip.target("https://go.example/out?a=1&url=https%3A%2F%2Fshop.example%2Fa%3Fb%3D1").as_deref(), Some("https://shop.example/a?b=1"));
        for bad in ["javascript%3Aalert(1)", "%2Fhome", "file%3A%2F%2F%2Fetc", ""] { assert_eq!(skip.target(&format!("https://go.example/out?url={bad}")), None, "{bad}"); }
        let (_, coded) = Skip::parse("||l.example^$doc,urlskip=?u -base64 +https").unwrap();
        assert_eq!(coded.target("https://l.example/?u=aHR0cDovL2EuZXhhbXBsZS8=").as_deref(), Some("https://a.example/"));
        assert!(Skip::parse(r"||l.example^$doc,urlskip=/\/url\/(http.+)/").is_none());
    }
}
