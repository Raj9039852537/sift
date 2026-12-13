//! Subscribed filter lists (EasyList / uBlock / AdGuard style text lists).
//!
//! This is a compact, dependency-free matcher for the common subset of the Adblock Plus
//! syntax. Rules are indexed (host buckets + token buckets) so a request only tests a handful
//! of candidates, not every rule in the list.
//!
//! Supported: `||host^`, `|start`, `end|`, `*` and `^` wildcards, `@@` exceptions, the
//! `third-party` / `domain=` options, plain element hiding (`##sel`, `site##sel`).
//! Not supported (the rule is skipped, never half-applied): resource-type options such as
//! `$script`, `$image`, `$xhr`; `$redirect`, `$csp`, `$removeparam`; procedural cosmetic
//! filters (`:has-text`, `:xpath`, ...); scriptlets (`+js(...)`); cosmetic exceptions.

use std::collections::{HashMap, HashSet};

const MAX_GENERIC_SELECTORS: usize = 4000;

#[derive(Default)]
pub struct ListEngine {
    block_hosts: HashSet<String>,
    block_hosts_3p: HashSet<String>,
    allow_hosts: HashSet<String>,
    block: RuleSet,
    allow: RuleSet,
    generic_css: Vec<String>,
    host_css: HashMap<String, Vec<String>>,
}

impl std::fmt::Debug for ListEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ListEngine(hosts={}, rules={}, generic_css={})",
            self.block_hosts.len() + self.block_hosts_3p.len(),
            self.block.rules.len(),
            self.generic_css.len()
        )
    }
}

#[derive(Default)]
struct RuleSet {
    rules: Vec<Rule>,
    by_token: HashMap<String, Vec<u32>>,
    untokenized: Vec<u32>,
    /// `||host/path` rules, keyed by the host part.
    by_host: HashMap<String, Vec<u32>>,
}

struct Rule {
    pat: String,
    host_anchor: bool,
    start_anchor: bool,
    end_anchor: bool,
    /// Some(true) = third-party only, Some(false) = first-party only.
    third_party: Option<bool>,
    domains: Vec<String>,
    not_domains: Vec<String>,
    /// For `||host<rest>` rules bucketed by host: the part after the host.
    rest: Option<String>,
}

impl ListEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one list's text; returns how many rules (network + cosmetic) were accepted.
    pub fn add_list(&mut self, text: &str) -> usize {
        let mut accepted = 0;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('!') || line.starts_with('[') {
                continue;
            }
            if self.add_line(line) {
                accepted += 1;
            }
        }
        accepted
    }

    fn add_line(&mut self, line: &str) -> bool {
        // Cosmetic rules.
        if let Some(pos) = find_cosmetic_marker(line) {
            return self.add_cosmetic(&line[..pos], &line[pos + 2..]);
        }
        if line.contains("#@#") || line.contains("#?#") || line.contains("#$#") || line.contains("#%#") {
            return false;
        }
        let (exception, body) = match line.strip_prefix("@@") {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let Some(parsed) = parse_network(body) else {
            return false;
        };
        let set_hosts = if exception { &mut self.allow_hosts } else { &mut self.block_hosts };
        // Pure host rule: ||host^ with no domain restriction.
        if parsed.host_anchor
            && parsed.domains.is_empty()
            && parsed.not_domains.is_empty()
            && parsed.third_party != Some(false)
        {
            if let Some(host) = pure_host(&parsed.pat) {
                if parsed.third_party == Some(true) && !exception {
                    self.block_hosts_3p.insert(host);
                } else {
                    set_hosts.insert(host);
                }
                return true;
            }
        }
        let set = if exception { &mut self.allow } else { &mut self.block };
        set.insert(parsed);
        true
    }

    fn add_cosmetic(&mut self, sites: &str, selector: &str) -> bool {
        let selector = selector.trim();
        if selector.is_empty() || !cosmetic_supported(selector) {
            return false;
        }
        let mut include = Vec::new();
        let mut exclude = false;
        for s in sites.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if s.starts_with('~') {
                exclude = true;
            } else if s.contains('*') || s.contains('/') {
                return false;
            } else {
                include.push(s.to_ascii_lowercase());
            }
        }
        if include.is_empty() {
            // Generic rule. Only simple class/id/attribute selectors, and capped: a huge
            // generic selector list slows every page.
            if exclude || self.generic_css.len() >= MAX_GENERIC_SELECTORS || !simple_generic(selector) {
                return false;
            }
            self.generic_css.push(selector.to_string());
        } else {
            for d in include {
                self.host_css.entry(d).or_default().push(selector.to_string());
            }
        }
        true
    }

    /// True when a subscribed list wants this request blocked and no exception allows it.
    pub fn blocks(&self, url: &str, req_host: &str, page_host: Option<&str>, third_party: bool) -> bool {
        let lower = url.to_ascii_lowercase();
        if self.allowed(&lower, req_host, page_host, third_party) {
            return false;
        }
        if host_in(&self.block_hosts, req_host) {
            return true;
        }
        if third_party && host_in(&self.block_hosts_3p, req_host) {
            return true;
        }
        self.block.matches(&lower, req_host, page_host, third_party)
    }

    fn allowed(&self, lower: &str, req_host: &str, page_host: Option<&str>, third_party: bool) -> bool {
        host_in(&self.allow_hosts, req_host) || self.allow.matches(lower, req_host, page_host, third_party)
    }

    /// Element-hiding CSS for a page host (generic rules plus rules for the host and its parents).
    pub fn cosmetic_for(&self, host: &str) -> String {
        let mut sels: Vec<&str> = self.generic_css.iter().map(String::as_str).collect();
        let mut cur = host;
        loop {
            if let Some(v) = self.host_css.get(cur) {
                sels.extend(v.iter().map(String::as_str));
            }
            match cur.split_once('.') {
                Some((_, rest)) if rest.contains('.') || self.host_css.contains_key(rest) => cur = rest,
                _ => break,
            }
        }
        if sels.is_empty() {
            return String::new();
        }
        // :is() ignores invalid members, so one bad selector never voids the whole chunk.
        sels.chunks(400)
            .map(|c| format!(":is({}) {{ display: none !important; }}", c.join(", ")))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.block_hosts.is_empty()
            && self.block_hosts_3p.is_empty()
            && self.block.rules.is_empty()
            && self.generic_css.is_empty()
            && self.host_css.is_empty()
    }
}

impl RuleSet {
    fn insert(&mut self, mut r: Rule) {
        let idx = self.rules.len() as u32;
        if r.host_anchor {
            if let Some((host, rest)) = split_host_rest(&r.pat) {
                r.rest = Some(rest);
                self.by_host.entry(host).or_default().push(idx);
                self.rules.push(r);
                return;
            }
        }
        match pick_token(&r) {
            Some(t) => self.by_token.entry(t).or_default().push(idx),
            None => self.untokenized.push(idx),
        }
        self.rules.push(r);
    }

    fn matches(&self, lower: &str, req_host: &str, page_host: Option<&str>, third_party: bool) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let bytes = lower.as_bytes();
        // Host-bucketed rules: try the request host and each parent domain.
        if !self.by_host.is_empty() {
            let after_host = after_authority(lower);
            let mut cur = req_host;
            loop {
                if let Some(ids) = self.by_host.get(cur) {
                    for &i in ids {
                        let r = &self.rules[i as usize];
                        if r.options_ok(page_host, third_party)
                            && glob(r.rest.as_deref().unwrap_or("").as_bytes(), after_host.as_bytes(), false, r.end_anchor)
                        {
                            return true;
                        }
                    }
                }
                match cur.split_once('.') {
                    Some((_, rest)) => cur = rest,
                    None => break,
                }
            }
        }
        // Token-bucketed rules.
        let mut seen: HashSet<&str> = HashSet::new();
        for tok in tokens(lower) {
            if !seen.insert(tok) {
                continue;
            }
            if let Some(ids) = self.by_token.get(tok) {
                for &i in ids {
                    if self.rules[i as usize].matches_url(lower, bytes, page_host, third_party) {
                        return true;
                    }
                }
            }
        }
        self.untokenized
            .iter()
            .any(|&i| self.rules[i as usize].matches_url(lower, bytes, page_host, third_party))
    }
}

impl Rule {
    fn options_ok(&self, page_host: Option<&str>, third_party: bool) -> bool {
        if let Some(want) = self.third_party {
            if want != third_party {
                return false;
            }
        }
        if self.domains.is_empty() && self.not_domains.is_empty() {
            return true;
        }
        let Some(ph) = page_host else {
            return self.domains.is_empty();
        };
        if self.not_domains.iter().any(|d| domain_match(d, ph)) {
            return false;
        }
        self.domains.is_empty() || self.domains.iter().any(|d| domain_match(d, ph))
    }

    fn matches_url(&self, lower: &str, bytes: &[u8], page_host: Option<&str>, third_party: bool) -> bool {
        if !self.options_ok(page_host, third_party) {
            return false;
        }
        let pat = self.pat.as_bytes();
        if self.start_anchor {
            return glob(pat, bytes, false, self.end_anchor);
        }
        if self.host_anchor {
            // May start at the beginning of the host or after any '.' inside the authority.
            let auth_start = lower.find("://").map(|p| p + 3).unwrap_or(0);
            let auth_end = lower[auth_start..]
                .find(['/', '?', '#'])
                .map(|p| auth_start + p)
                .unwrap_or(lower.len());
            let mut starts = vec![auth_start];
            for (i, b) in bytes[auth_start..auth_end].iter().enumerate() {
                if *b == b'.' {
                    starts.push(auth_start + i + 1);
                }
            }
            return starts.into_iter().any(|s| glob(pat, &bytes[s..], false, self.end_anchor));
        }
        // Unanchored: may start anywhere.
        (0..=bytes.len()).any(|s| glob(pat, &bytes[s..], false, self.end_anchor))
    }
}

// ---------------------------------------------------------------- parsing

fn find_cosmetic_marker(line: &str) -> Option<usize> {
    // `domains##selector`: everything before "##" must look like a domain list.
    let pos = line.find("##")?;
    line[..pos]
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || ".-,~_*".contains(c))
        .then_some(pos)
}

fn cosmetic_supported(sel: &str) -> bool {
    const BAD: &[&str] = &[
        "+js(", ":has-text(", ":xpath(", ":matches-css", ":upward(", ":remove(", ":style(",
        ":-abp-", ":contains(", ":min-text-length", ":others(", ":watch-attr", ":matches-attr",
        ":matches-path", ":nth-ancestor(", ":not(:has-text", "{", "}",
    ];
    !BAD.iter().any(|b| sel.contains(b))
}

fn simple_generic(sel: &str) -> bool {
    // A single compound selector made of tag / class / id / attribute parts.
    sel.len() <= 120
        && !sel.contains(',')
        && sel.chars().all(|c| c.is_ascii_alphanumeric() || "-_.#[]=\"'^$*~| >+".contains(c))
        && (sel.starts_with('.') || sel.starts_with('#') || sel.starts_with('['))
}

fn parse_network(body: &str) -> Option<Rule> {
    let mut pattern = body;
    let mut third_party = None;
    let mut domains = Vec::new();
    let mut not_domains = Vec::new();

    if let Some((p, opts)) = body.rsplit_once('$') {
        if !opts.is_empty() && opts.chars().all(|c| c.is_ascii_alphanumeric() || "-_=~|,.*".contains(c)) {
            pattern = p;
            for opt in opts.split(',') {
                let opt = opt.trim();
                match opt {
                    "third-party" | "3p" => third_party = Some(true),
                    "~third-party" | "~3p" | "first-party" | "1p" => third_party = Some(false),
                    "important" | "all" | "match-case" => {}
                    _ => {
                        if let Some(list) = opt.strip_prefix("domain=") {
                            for d in list.split('|').filter(|d| !d.is_empty()) {
                                if d.contains('*') {
                                    return None;
                                }
                                match d.strip_prefix('~') {
                                    Some(n) => not_domains.push(n.to_ascii_lowercase()),
                                    None => domains.push(d.to_ascii_lowercase()),
                                }
                            }
                        } else {
                            // Resource-type and other options need request context we do not have.
                            return None;
                        }
                    }
                }
            }
        }
    }
    let mut pat = pattern.trim();
    if pat.is_empty() || (pat.len() > 2 && pat.starts_with('/') && pat.ends_with('/')) {
        return None; // empty, or a regex rule
    }
    let mut host_anchor = false;
    let mut start_anchor = false;
    if let Some(r) = pat.strip_prefix("||") {
        host_anchor = true;
        pat = r;
    } else if let Some(r) = pat.strip_prefix('|') {
        start_anchor = true;
        pat = r;
    }
    let mut end_anchor = false;
    if let Some(r) = pat.strip_suffix('|') {
        end_anchor = true;
        pat = r;
    }
    if pat.is_empty() || pat == "*" || pat == "^" {
        return None;
    }
    // A bare short fragment would match far too much.
    if !host_anchor && !start_anchor && pat.chars().filter(|c| c.is_ascii_alphanumeric()).count() < 3 {
        return None;
    }
    Some(Rule {
        pat: pat.to_ascii_lowercase(),
        host_anchor,
        start_anchor,
        end_anchor,
        third_party,
        domains,
        not_domains,
        rest: None,
    })
}

/// `example.com^` / `example.com` -> the host, when nothing else follows.
fn pure_host(pat: &str) -> Option<String> {
    let host = pat.strip_suffix('^').unwrap_or(pat);
    if host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        Some(host.trim_matches('.').to_string())
    } else {
        None
    }
}

/// `example.com/ads/*` -> ("example.com", "/ads/*"). None if the host part has wildcards.
fn split_host_rest(pat: &str) -> Option<(String, String)> {
    let end = pat.find(['/', '^', '*', ':', '?'])?;
    let host = &pat[..end];
    if end == 0 || !host.contains('.') || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    let rest = &pat[end..];
    if rest.starts_with(':') || rest.starts_with('*') {
        return None;
    }
    Some((host.trim_matches('.').to_string(), rest.to_string()))
}

fn pick_token(r: &Rule) -> Option<String> {
    let p = r.pat.as_bytes();
    let mut best: Option<(usize, usize)> = None;
    let mut i = 0;
    while i < p.len() {
        if !p[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let s = i;
        while i < p.len() && p[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let e = i;
        let left_ok = if s == 0 { r.start_anchor || r.host_anchor } else { p[s - 1] != b'*' };
        let right_ok = if e == p.len() { r.end_anchor } else { p[e] != b'*' };
        if e - s >= 3 && left_ok && right_ok && best.map_or(true, |(bs, be)| e - s > be - bs) {
            best = Some((s, e));
        }
    }
    best.map(|(s, e)| r.pat[s..e].to_string())
}

fn tokens(url: &str) -> impl Iterator<Item = &str> {
    url.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| t.len() >= 3)
}

// ---------------------------------------------------------------- matching helpers

fn after_authority(url: &str) -> &str {
    let start = url.find("://").map(|p| p + 3).unwrap_or(0);
    match url[start..].find(['/', '?', '#']) {
        Some(p) => &url[start + p..],
        None => "",
    }
}

fn host_in(set: &HashSet<String>, host: &str) -> bool {
    if set.is_empty() {
        return false;
    }
    let mut cur = host;
    loop {
        if set.contains(cur) {
            return true;
        }
        match cur.split_once('.') {
            Some((_, rest)) => cur = rest,
            None => return false,
        }
    }
}

fn domain_match(rule: &str, host: &str) -> bool {
    host == rule || host.ends_with(&format!(".{rule}"))
}

fn is_sep(c: u8) -> bool {
    !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'%'))
}

/// Glob match of an Adblock pattern prefix against `txt`: `*` = any run, `^` = a separator
/// character or the end of the address. With `end`, the whole text must be consumed.
fn glob(pat: &[u8], txt: &[u8], _unused: bool, end: bool) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    loop {
        if p == pat.len() && (!end || t == txt.len()) {
            return true;
        }
        if p < pat.len() {
            let c = pat[p];
            if c == b'*' {
                star = Some((p, t));
                p += 1;
                continue;
            }
            if t < txt.len() && (c == txt[t] || (c == b'^' && is_sep(txt[t]))) {
                p += 1;
                t += 1;
                continue;
            }
            if c == b'^' && t == txt.len() {
                p += 1;
                continue;
            }
        }
        match star {
            Some((sp, st)) if st < txt.len() => {
                star = Some((sp, st + 1));
                p = sp + 1;
                t = st + 1;
            }
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(text: &str) -> ListEngine {
        let mut e = ListEngine::new();
        e.add_list(text);
        e
    }
    fn blocked(e: &ListEngine, url: &str, page: &str) -> bool {
        let host = url.split("://").nth(1).unwrap().split(['/', '?']).next().unwrap().to_string();
        let third = !host.ends_with(page);
        e.blocks(url, &host, Some(page), third)
    }

    #[test]
    fn host_and_path_rules() {
        let e = engine("||ads.example.com^\n||tracker.net/pixel/*\n/banner/ad_\n@@||ads.example.com/ok/\n");
        assert!(blocked(&e, "https://ads.example.com/x.js", "site.org"));
        assert!(blocked(&e, "https://sub.ads.example.com/x.js", "site.org"));
        assert!(blocked(&e, "https://tracker.net/pixel/1.gif", "site.org"));
        assert!(!blocked(&e, "https://tracker.net/other/1.gif", "site.org"));
        assert!(blocked(&e, "https://cdn.site.org/banner/ad_300.png", "site.org"));
        assert!(!blocked(&e, "https://cdn.site.org/banner/photo.png", "site.org"));
    }

    #[test]
    fn exceptions_and_options() {
        let e = engine("||ads.example.com^\n@@||ads.example.com/ok/\n||cdn.com^$third-party\n||only.com/x$domain=a.com|~b.a.com\n||typed.com/x$script\n");
        assert!(blocked(&e, "https://ads.example.com/a", "site.org"));
        assert!(!blocked(&e, "https://ads.example.com/ok/a", "site.org"));
        assert!(blocked(&e, "https://cdn.com/a", "site.org"));
        assert!(!blocked(&e, "https://cdn.com/a", "cdn.com"));
        assert!(blocked(&e, "https://only.com/x", "a.com"));
        assert!(!blocked(&e, "https://only.com/x", "b.a.com"));
        assert!(!blocked(&e, "https://only.com/x", "z.org"));
        assert!(!blocked(&e, "https://typed.com/x", "site.org")); // $script is skipped
    }

    #[test]
    fn wildcard_and_anchors() {
        let e = engine("|https://exact.com/start\n.swf|\n/ads/*/frame^\n");
        assert!(blocked(&e, "https://exact.com/start/more", "s.org"));
        assert!(!blocked(&e, "http://x.com/?u=https://exact.com/start", "s.org"));
        assert!(blocked(&e, "https://x.com/a/movie.swf", "s.org"));
        assert!(!blocked(&e, "https://x.com/a/movie.swf?x=1", "s.org"));
        assert!(blocked(&e, "https://x.com/ads/a/b/frame?x", "s.org"));
        assert!(!blocked(&e, "https://x.com/ads/a/framework", "s.org"));
    }

    #[test]
    fn cosmetic_rules() {
        let e = engine("##.ad-box\nnews.com##.sponsored\n~a.com##.skipme\nsite.org##div:has-text(Ad)\nx.com#@#.ad-box\n");
        let css = e.cosmetic_for("www.news.com");
        assert!(css.contains(".ad-box") && css.contains(".sponsored"));
        assert!(!css.contains("skipme") && !css.contains("has-text"));
        assert!(!e.cosmetic_for("other.org").contains(".sponsored"));
    }

    #[test]
    fn skips_regex_and_short() {
        let e = engine("/ad[0-9]+/\nab\n! comment\n[Adblock Plus 2.0]\n");
        assert!(e.is_empty());
    }
}
