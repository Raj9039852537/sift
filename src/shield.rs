use regex::Regex;
use crate::filterlist::ListEngine;
use std::collections::HashSet;
use std::sync::Arc;

/// Ad and tracker blocker ("Shield"), ported directly from Search's Shield.swift,
/// YouTubeAds.swift, SoundCloudAds.swift, and FilterRules.swift.
/// Blocks unwanted requests natively in Rust before WebView2 fetches them, and injects
/// lightweight document-start CSS + YouTube player scrubbing scripts.
#[derive(Debug, Clone)]
pub struct Shield {
    pub enabled: bool,
    pub paused_hosts: HashSet<String>,
    pub custom_hosts: HashSet<String>,
    pub custom_url_regexes: Vec<Regex>,
    pub custom_exceptions: Vec<Regex>,
    pub custom_css: Vec<CosmeticRule>,
    /// Subscribed filter lists (EasyList etc.), built off-thread.
    pub lists: Option<Arc<ListEngine>>,
    unwanted_hosts: HashSet<&'static str>,
    yt_ad_paths: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub struct CosmeticRule {
    pub domains: Vec<String>,
    pub excluded_domains: Vec<String>,
    pub selector: String,
}

impl Shield {
    /// Exact third-party tracking/ad domains from Search's Shield.swift.
    const UNWANTED_DOMAINS: &'static [&'static str] = &[
        "doubleclick.net",
        "googlesyndication.com",
        "googleadservices.com",
        "googletagservices.com",
        "google-analytics.com",
        "googletagmanager.com",
        "adservice.google.com",
        "amazon-adsystem.com",
        "adnxs.com",
        "adsrvr.org",
        "criteo.com",
        "criteo.net",
        "taboola.com",
        "outbrain.com",
        "rubiconproject.com",
        "pubmatic.com",
        "openx.net",
        "casalemedia.com",
        "smartadserver.com",
        "sharethrough.com",
        "indexww.com",
        "bidswitch.net",
        "33across.com",
        "teads.tv",
        "moatads.com",
        "adroll.com",
        "scorecardresearch.com",
        "quantserve.com",
        "chartbeat.com",
        "hotjar.com",
        "mouseflow.com",
        "fullstory.com",
        "clarity.ms",
        "mixpanel.com",
        "amplitude.com",
        "segment.com",
        "segment.io",
        "branch.io",
        "appsflyer.com",
        "adjust.com",
        "analytics.tiktok.com",
        "connect.facebook.net",
        "ads-twitter.com",
        "analytics.twitter.com",
        "intergient.com",
        "btloader.com",
        "ad-delivery.net",
        "mentorsticks.com",
        "dns-finder.com",
        "confiant-integrations.net",
        "cloudflareinsights.com",
        "smartclip.net",
        "imrworldwide.com",
    ];

    const YT_AD_PATHS: &'static [&'static str] = &[
        "/api/stats/ads",
        "/pagead/",
        "/ptracking",
        "/get_midroll_info",
        "/youtubei/v1/player/ad_break",
        "/pcs/activeview",
    ];

    const GENERIC_AD_SLOTS: &'static [&'static str] = &[
        ".adsbygoogle",
        "ins.adsbygoogle",
        "[id^=\"google_ads_\"]",
        "[id^=\"div-gpt-ad\"]",
        "[id^=\"taboola-\"]",
        "#taboola-below-article",
        "iframe[src*=\"doubleclick.net\"]",
        "iframe[src*=\"googlesyndication\"]",
        "iframe[src*=\"amazon-adsystem\"]",
        ".ad-slot",
        ".ad-slot-container",
        ".top-banner-ad-container",
        ".ad-leaderboard",
        ".ad-billboard",
        ".ad-giga",
        ".ad-mpu",
        ".ad-mrec",
        ".ad-unit",
        ".adunit",
        ".adslot",
        ".dfp-ad",
        ".gpt-ad",
        ".w_ad",
    ];

    pub fn new(enabled: bool, paused: Vec<String>, custom_text: &str) -> Self {
        let mut s = Self {
            enabled,
            paused_hosts: paused.into_iter().map(|h| normalize_host(&h)).collect(),
            custom_hosts: HashSet::new(),
            custom_url_regexes: Vec::new(),
            custom_exceptions: Vec::new(),
            custom_css: Vec::new(),
            lists: None,
            unwanted_hosts: Self::UNWANTED_DOMAINS.iter().copied().collect(),
            yt_ad_paths: Self::YT_AD_PATHS.to_vec(),
        };
        s.reload_custom_filters(custom_text);
        s
    }

    pub fn is_paused(&self, page_host: Option<&str>) -> bool {
        let Some(host) = page_host.map(normalize_host) else {
            return false;
        };
        self.paused_hosts.iter().any(|p| host_matches(p, &host))
    }

    /// Parses Adblock / EasyList style lines (||domain^, @@exception, ##selector, site##selector).
    pub fn reload_custom_filters(&mut self, text: &str) {
        self.custom_hosts.clear();
        self.custom_url_regexes.clear();
        self.custom_exceptions.clear();
        self.custom_css.clear();

        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('!') || line.starts_with("[Adblock") {
                continue;
            }
            if let Some(rest) = line.strip_prefix("@@") {
                if let Some(re) = adblock_pattern_to_regex(rest) {
                    self.custom_exceptions.push(re);
                }
                continue;
            }
            if let Some((sites, selector)) = line.split_once("##") {
                let selector = selector.trim();
                if selector.is_empty() || selector.starts_with("+js") {
                    continue;
                }
                let mut domains = Vec::new();
                let mut excluded_domains = Vec::new();
                for s in sites.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(neg) = s.strip_prefix('~') {
                        excluded_domains.push(normalize_host(neg));
                    } else {
                        domains.push(normalize_host(s));
                    }
                }
                self.custom_css.push(CosmeticRule {
                    domains,
                    excluded_domains,
                    selector: selector.to_string(),
                });
                continue;
            }
            // Fast path for pure domain filters like `||ads.example.com^`
            if let Some(after) = line.strip_prefix("||") {
                if let Some(host_part) = after.strip_suffix('^') {
                    if !host_part.contains(['*', '/', '$', '|']) && host_part.contains('.') {
                        self.custom_hosts.insert(normalize_host(host_part));
                        continue;
                    }
                }
            }
            if let Some(re) = adblock_pattern_to_regex(line) {
                self.custom_url_regexes.push(re);
            }
        }
    }

    /// Evaluates whether a subresource request should be blocked before leaving the machine.
    pub fn should_block(&self, request_url: &str, page_url: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let Ok(req) = url::Url::parse(request_url) else {
            return false;
        };
        let page = url::Url::parse(page_url).ok();
        let page_host = page.as_ref().and_then(|u| u.host_str()).map(normalize_host);

        if self.is_paused(page_host.as_deref()) {
            return false;
        }

        // Custom @@exceptions take precedence
        if self.custom_exceptions.iter().any(|re| re.is_match(request_url)) {
            return false;
        }

        let Some(req_host_raw) = req.host_str() else {
            return false;
        };
        let req_host = normalize_host(req_host_raw);
        let is_third_party = page_host
            .as_deref()
            .map(|ph| !same_site(ph, &req_host))
            .unwrap_or(false);

        // Allow YouTube's blocker check script static.doubleclick.net/instream/ad_status.js on YouTube
        if req_host == "static.doubleclick.net"
            && req.path() == "/instream/ad_status.js"
            && page_host
                .as_deref()
                .map(|h| h == "youtube.com" || h.ends_with(".youtube.com"))
                .unwrap_or(false)
        {
            return false;
        }

        // YouTube first-party ad endpoints
        if is_youtube_host(&req_host) {
            let path_and_query = match req.query() {
                Some(q) => format!("{}?{}", req.path(), q),
                None => req.path().to_string(),
            };
            if self.yt_ad_paths.iter().any(|p| req.path().starts_with(p))
                || (req.path() == "/api/stats/qoe" && path_and_query.contains("adformat="))
            {
                return true;
            }
        }
        if let Some(ph) = page_host.as_deref() {
            if is_youtube_host(ph)
                && ((req_host == "google.com" && req.path().starts_with("/pagead/"))
                    || req_host == "imasdk.googleapis.com")
            {
                return true;
            }
            // SoundCloud audio ads & ad scripts
            if (ph == "soundcloud.com" || ph.ends_with(".soundcloud.com"))
                && ((req_host == "api-v2.soundcloud.com" && req.path().starts_with("/audio-ads"))
                    || host_matches("adswizz.com", &req_host)
                    || host_matches("htlbid.com", &req_host))
            {
                return true;
            }
        }

        // Third-party tracker/ad host blocklist
        if is_third_party && self.matches_unwanted_host(&req_host) {
            return true;
        }

        // Custom domain or regex filters
        if self.matches_custom_host(&req_host) {
            return true;
        }
        if self.custom_url_regexes.iter().any(|re| re.is_match(request_url)) {
            return true;
        }
        // Subscribed lists. Never applied to the page's own address, so a list cannot block
        // the page you are navigating to.
        match &self.lists {
            Some(l) if !page_url.is_empty() && request_url != page_url => {
                l.blocks(request_url, &req_host, page_host.as_deref(), is_third_party)
            }
            _ => false,
        }
    }

    fn matches_unwanted_host(&self, host: &str) -> bool {
        let mut cur = host;
        loop {
            if self.unwanted_hosts.contains(cur) {
                return true;
            }
            let Some((_, rest)) = cur.split_once('.') else {
                return false;
            };
            cur = rest;
        }
    }

    fn matches_custom_host(&self, host: &str) -> bool {
        let mut cur = host;
        loop {
            if self.custom_hosts.contains(cur) {
                return true;
            }
            let Some((_, rest)) = cur.split_once('.') else {
                return false;
            };
            cur = rest;
        }
    }

    /// Generates document-start CSS hiding selectors for the current host.
    pub fn cosmetic_css_for(&self, page_host: Option<&str>) -> String {
        if !self.enabled || self.is_paused(page_host) {
            return String::new();
        }
        let mut selectors: Vec<String> = Self::GENERIC_AD_SLOTS.iter().map(|s| (*s).to_string()).collect();

        if let Some(host) = page_host.map(normalize_host) {
            if host_matches("as.com", &host) || host_matches("elpais.com", &host) {
                selectors.push(".ad".into());
            } else if host_matches("theguardian.com", &host) {
                selectors.push(".top-fronts-banner-ad-container".into());
            } else if host_matches("independent.co.uk", &host) || host_matches("the-independent.com", &host) {
                selectors.push("#billboard-wrapper".into());
            } else if host_matches("cnn.com", &host) {
                selectors.push(".ad-slot-header__wrapper".into());
            } else if host_matches("albumoftheyear.org", &host) {
                selectors.push(".headerAd, .homePageAdSquare".into());
            } else if is_youtube_host(&host) {
                selectors.extend([
                    "ytd-rich-item-renderer:has(> #content > ytd-ad-slot-renderer)".into(),
                    "ytd-rich-item-renderer:has(ytd-ad-slot-renderer)".into(),
                    "ytd-rich-section-renderer:has(> #content > ytd-statement-banner-renderer)".into(),
                    "ytd-ad-slot-renderer".into(),
                    "ytd-in-feed-ad-layout-renderer".into(),
                    "ytd-display-ad-renderer".into(),
                    "ytd-promoted-sparkles-web-renderer".into(),
                    "ytd-promoted-video-renderer".into(),
                    "ytd-compact-promoted-video-renderer".into(),
                    "ytd-search-pyv-renderer".into(),
                    "ytd-banner-promo-renderer".into(),
                    "ytd-statement-banner-renderer".into(),
                    "ytd-video-masthead-ad-v3-renderer".into(),
                    "#masthead-ad".into(),
                    "ytd-companion-slot-renderer".into(),
                    "ytd-action-companion-ad-renderer".into(),
                    "ytd-player-legacy-desktop-watch-ads-renderer".into(),
                    "ytm-rich-item-renderer:has(> ad-slot-renderer)".into(),
                    "ad-slot-renderer".into(),
                    "ytm-promoted-sparkles-web-renderer".into(),
                    "ytm-companion-ad-renderer".into(),
                ]);
            } else if host_matches("reddit.com", &host) {
                selectors.extend([
                    "shreddit-ad-post".into(),
                    "shreddit-comments-page-ad".into(),
                    "shreddit-sidebar-ad".into(),
                    "shreddit-dynamic-ad-link".into(),
                    "comment-tree-ad".into(),
                    ".promotedlink".into(),
                ]);
            } else if host_matches("soundcloud.com", &host) {
                selectors.push(".bannerAd".into());
            }

            for rule in &self.custom_css {
                let included = rule.domains.is_empty()
                    || rule.domains.iter().any(|d| host_matches(d, &host));
                let excluded = rule.excluded_domains.iter().any(|d| host_matches(d, &host));
                if included && !excluded {
                    selectors.push(rule.selector.clone());
                }
            }
        }

        let extra = match (&self.lists, page_host) {
            (Some(l), Some(h)) => l.cosmetic_for(&normalize_host(h)),
            _ => String::new(),
        };
        if selectors.is_empty() {
            return extra;
        }
        let base = format!(
            ":is({}) {{ display: none !important; }}",
            selectors.join(", ")
        );
        if extra.is_empty() {
            base
        } else {
            format!("{base}\n{extra}")
        }
    }
}

pub fn normalize_host(raw: &str) -> String {
    let lower = raw.trim().trim_matches('.').to_ascii_lowercase();
    lower.strip_prefix("www.").unwrap_or(&lower).to_string()
}

pub fn host_matches(rule_domain: &str, host: &str) -> bool {
    let r = normalize_host(rule_domain);
    let h = normalize_host(host);
    h == r || (r.contains('.') && h.ends_with(&format!(".{r}")))
}

fn same_site(a: &str, b: &str) -> bool {
    let etld1 = |s: &str| -> String {
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() >= 2 {
            format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
        } else {
            s.to_string()
        }
    };
    etld1(a) == etld1(b)
}

pub fn is_youtube_host(host: &str) -> bool {
    let h = normalize_host(host);
    h == "youtube.com" || h.ends_with(".youtube.com") || h == "youtube-nocookie.com"
}

/// Strips click-tracker query parameters (`gclid`, `fbclid`, etc.) while keeping `utm_*`.
pub fn strip_click_ids(raw_url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(raw_url) else {
        return raw_url.to_string();
    };
    if parsed.query().is_none() {
        return raw_url.to_string();
    }
    const CLICK_IDS: &[&str] = &[
        "fbclid", "gclid", "dclid", "gbraid", "wbraid", "msclkid", "twclid", "yclid",
        "mc_eid", "igshid", "_hsenc", "_hsmi", "vero_id", "oly_enc_id", "oly_anon_id",
    ];
    let kept: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| !CLICK_IDS.contains(&k.to_ascii_lowercase().as_str()))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.len() == parsed.query_pairs().count() {
        return raw_url.to_string();
    }
    if kept.is_empty() {
        parsed.set_query(None);
    } else {
        let mut qp = parsed.query_pairs_mut();
        qp.clear();
        for (k, v) in kept {
            qp.append_pair(&k, &v);
        }
    }
    parsed.to_string()
}

fn adblock_pattern_to_regex(line: &str) -> Option<Regex> {
    let (pattern, _) = line.split_once('$').unwrap_or((line, ""));
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern.contains("##") {
        return None;
    }
    if pattern.len() > 2 && pattern.starts_with('/') && pattern.ends_with('/') {
        return Regex::new(&pattern[1..pattern.len() - 1]).ok();
    }
    let mut rest = pattern;
    let mut out = String::new();
    if let Some(after) = rest.strip_prefix("||") {
        rest = after;
        out.push_str(r"^[a-z][a-z0-9+.-]*://([^/?#@]+@)?([^/:?#@]+\.)?");
    } else if let Some(after) = rest.strip_prefix('|') {
        rest = after;
        out.push('^');
    }
    let end_anchor = rest.ends_with('|');
    if end_anchor {
        rest = &rest[..rest.len() - 1];
    }
    for ch in rest.chars() {
        match ch {
            '*' => out.push_str(".*"),
            '^' => out.push_str(r"([^A-Za-z0-9_.%-]|$)"),
            _ if r"\.[]{}()+?$".contains(ch) => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    if end_anchor {
        out.push('$');
    }
    Regex::new(&out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_third_party_trackers_and_respects_pause() {
        let mut s = Shield::new(true, vec![], "");
        assert!(s.should_block("https://doubleclick.net/pixel.js", "https://example.com/news"));
        assert!(!s.should_block("https://example.com/app.js", "https://example.com/news"));

        s.paused_hosts.insert("example.com".into());
        assert!(!s.should_block("https://doubleclick.net/pixel.js", "https://www.example.com/news"));
    }

    #[test]
    fn blocks_youtube_and_soundcloud_ads_but_keeps_ad_status() {
        let s = Shield::new(true, vec![], "");
        assert!(s.should_block(
            "https://www.youtube.com/api/stats/ads?v=1",
            "https://www.youtube.com/watch?v=1"
        ));
        assert!(!s.should_block(
            "https://static.doubleclick.net/instream/ad_status.js",
            "https://www.youtube.com/watch?v=1"
        ));
        assert!(s.should_block(
            "https://api-v2.soundcloud.com/audio-ads?track=1",
            "https://soundcloud.com/artist"
        ));
    }

    #[test]
    fn custom_filter_rules_and_exceptions() {
        let rules = "||ads.example.org^\n@@||ads.example.org/allow.js\nnews.site##.promo-rail";
        let s = Shield::new(true, vec![], rules);
        assert!(s.should_block("https://sub.ads.example.org/banner.js", "https://other.com"));
        assert!(!s.should_block("https://ads.example.org/allow.js", "https://other.com"));
        let css = s.cosmetic_css_for(Some("www.news.site"));
        assert!(css.contains(".promo-rail"));
    }

    #[test]
    fn strips_click_tracking_params_but_keeps_utm() {
        let cleaned = strip_click_ids("https://example.com/post?utm_source=x&fbclid=123&gclid=abc");
        assert_eq!(cleaned, "https://example.com/post?utm_source=x");
    }
}
