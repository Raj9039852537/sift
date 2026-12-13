use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

use crate::prefs::Preferences;
use crate::shield::{normalize_host, strip_click_ids};

fn default_profile_id() -> String {
    "personal".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub colour: usize,
}

impl Profile {
    pub fn personal() -> Self {
        Self {
            id: "personal".into(),
            name: "Personal".into(),
            icon: "person".into(),
            colour: 1,
        }
    }

    pub fn webview_profile_name(&self) -> String {
        if self.id == "personal" {
            return "Default".into();
        }
        let cleaned: String = self
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if cleaned.is_empty() {
            "Profile".into()
        } else {
            format!("profile_{cleaned}")
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Space {
    pub id: String,
    pub name: String,
    /// Color index matching Search's Spaces.colours (0=None, 1=Blue, 2=Green, 3=Orange, 4=Red, 5=Violet)
    pub colour: usize,
    pub icon: String,
    pub profile_name: String,
    #[serde(default = "default_profile_id")]
    pub profile_id: String,
    pub shares_sign_ins: bool,
}

impl Default for Space {
    fn default() -> Self {
        Self::personal()
    }
}

impl Space {
    pub fn personal() -> Self {
        Self {
            id: "00000000-0000-0000-0000-000000000001".into(),
            name: "Personal".into(),
            colour: 0,
            icon: "house".into(),
            profile_name: "Personal".into(),
            profile_id: "personal".into(),
            shares_sign_ins: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Tab {
    pub id: String,
    pub space_id: String,
    pub url: String,
    pub title: String,
    pub custom_name: Option<String>,
    pub pinned: bool,
    pub pin_listed: bool,
    pub home_url: Option<String>,
    pub folder_id: Option<String>,
    pub group_id: Option<String>,
    pub unread_count: u32,
    pub private: bool,
    pub muted: bool,
    pub playing_audio: bool,
    pub loading: bool,
    pub progress: f64,
    pub sleeping: bool,
    pub awake_pinned: bool,
    pub has_dirty_input: bool,
    pub reader_mode: bool,
    pub zoom: f64,
    pub last_touched: i64,
    pub favicon_data: Option<String>,
    pub memory_mb: Option<f64>,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub opener_id: Option<String>,
    pub is_live: bool,
    #[serde(skip)]
    pub nav_history: Vec<String>,
    #[serde(skip)]
    pub preview_data: Option<String>,
}

impl Default for Tab {
    fn default() -> Self {
        Self::new(&Space::personal().id, "", false)
    }
}

impl Tab {
    pub fn new(space_id: &str, url: &str, private: bool) -> Self {
        let now = Utc::now().timestamp();
        Self {
            id: Uuid::new_v4().to_string(),
            space_id: space_id.to_string(),
            url: url.to_string(),
            title: if url.is_empty() {
                "New Tab".into()
            } else {
                display_host_or_url(url)
            },
            custom_name: None,
            pinned: false,
            pin_listed: false,
            home_url: None,
            folder_id: None,
            group_id: None,
            unread_count: 0,
            private,
            muted: false,
            playing_audio: false,
            // sift:// pages are drawn by the browser UI itself, so nothing ever finishes loading them.
            loading: !url.is_empty() && !url.starts_with("sift://"),
            progress: if url.starts_with("sift://") { 1.0 } else { 0.0 },
            sleeping: false,
            awake_pinned: false,
            has_dirty_input: false,
            reader_mode: false,
            zoom: 1.0,
            last_touched: now,
            favicon_data: None,
            memory_mb: None,
            can_go_back: false,
            can_go_forward: false,
            opener_id: None,
            is_live: false,
            nav_history: if url.is_empty() || url.starts_with("sift://") { Vec::new() } else { vec![url.to_string()] },
            preview_data: None,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.url.trim().is_empty()
    }

    pub fn is_internal(&self) -> bool {
        self.url.starts_with("sift://")
    }

    pub fn display_title(&self) -> String {
        if let Some(name) = &self.custom_name {
            if !name.trim().is_empty() {
                return name.clone();
            }
        }
        if self.title.trim().is_empty() {
            if self.url.is_empty() {
                "New Tab".into()
            } else {
                display_host_or_url(&self.url)
            }
        } else {
            self.title.clone()
        }
    }

    pub fn host(&self) -> Option<String> {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(normalize_host))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PinFolder {
    pub id: String,
    pub space_id: String,
    pub name: String,
    pub collapsed: bool,
    pub feed_url: Option<String>,
    pub last_checked: i64,
    #[serde(skip)]
    pub feed_items: Vec<crate::engine::RssEntry>,
}

impl Default for PinFolder {
    fn default() -> Self {
        Self {
            id: String::new(),
            space_id: Space::personal().id,
            name: "Folder".into(),
            collapsed: false,
            feed_url: None,
            last_checked: 0,
            feed_items: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabGroup {
    pub id: String,
    pub space_id: String,
    pub name: String,
    pub colour: usize,
    pub collapsed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitPair {
    pub id: String,
    pub space_id: String,
    pub left_id: String,
    pub right_id: String,
    pub ratio: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub id: String,
    pub title: String,
    pub url: String,
    pub folder: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visited_at: DateTime<Utc>,
    pub visits: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadItem {
    pub id: String,
    pub filename: String,
    pub url: String,
    pub save_path: String,
    pub received_bytes: u64,
    pub total_bytes: u64,
    pub state: String, // "in_progress", "completed", "interrupted"
    pub started_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VeilShape {
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub dx: Option<f64>,
    pub dy: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Veil {
    pub selector: String,
    pub label: String,
    pub note: Option<String>,
    pub print: Option<String>,
    pub family: Option<String>,
    pub shape: Option<VeilShape>,
    pub date: DateTime<Utc>,
    /// XPath of the hidden element when it was picked (informational; the CSS selector is what hides it).
    #[serde(default)]
    pub xpath: Option<String>,
}

impl Veil {
    pub fn key(&self) -> String {
        let mut hash: u32 = 2_166_136_261;
        let joined = format!("{}\n{}", self.selector, self.print.as_deref().unwrap_or(""));
        for b in joined.as_bytes() {
            hash = (hash ^ (*b as u32)).wrapping_mul(16_777_619);
        }
        format!("v{}", radix36(hash))
    }

    pub fn css_rule(&self) -> String {
        let rule_for = |sel: &str| -> String {
            if let Some(s) = &self.shape {
                let mut parts = Vec::new();
                if s.width.is_some() || s.height.is_some() {
                    parts.push("box-sizing: border-box !important".into());
                }
                if let Some(w) = s.width {
                    parts.push(format!("width: {}px !important", w.round() as i64));
                    parts.push("max-width: none !important; min-width: 0 !important; flex: none !important".into());
                }
                if let Some(h) = s.height {
                    parts.push(format!("height: {}px !important", h.round() as i64));
                    parts.push("max-height: none !important; min-height: 0 !important".into());
                }
                if s.dx.is_some() || s.dy.is_some() {
                    parts.push(format!(
                        "translate: {}px {}px !important",
                        s.dx.unwrap_or(0.0).round() as i64,
                        s.dy.unwrap_or(0.0).round() as i64
                    ));
                }
                format!(
                    ":is({sel}):not(#office-veiled):not(#office-veiled):not(#office-veiled) {{ {}; }}",
                    parts.join("; ")
                )
            } else {
                format!(":is({sel}):not(#office-veiled):not(#office-veiled):not(#office-veiled) {{ display: none !important; }}")
            }
        };

        if let Some(print) = &self.print {
            let key = self.key();
            let guard = serde_json::json!({
                "k": key,
                "s": self.selector,
                "p": print,
                "f": self.family.as_deref().unwrap_or("")
            });
            format!(
                "/*office-guard {}*/\n{}",
                guard,
                rule_for(&format!("[data-office-veiled~=\"{key}\"]"))
            )
        } else {
            rule_for(&self.selector)
        }
    }
}

fn radix36(mut n: u32) -> String {
    if n == 0 {
        return "0".into();
    }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Credential {
    pub id: String,
    pub host: String,
    pub username: String,
    pub password: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeTile {
    pub id: String,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosedTab {
    pub url: String,
    pub title: String,
    pub space_id: String,
    pub pinned: bool,
    pub pin_listed: bool,
    pub home_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchivedTab {
    pub id: String,
    pub title: String,
    pub url: String,
    pub space_id: String,
    pub profile_id: String,
    pub archived_at: i64,
}

pub fn prune_archived_tabs(items: &mut Vec<ArchivedTab>, now: i64) {
    let cutoff = now - 30 * 86_400;
    items.retain(|t| t.archived_at >= cutoff);
    if items.len() > 500 {
        items.truncate(500);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ContactCard {
    pub name: String,
    pub email: String,
    pub phone: String,
    pub street: String,
    pub city: String,
    pub state: String,
    pub zip: String,
    pub country: String,
}

impl ContactCard {
    pub fn is_empty(&self) -> bool {
        self.name.trim().is_empty()
            && self.email.trim().is_empty()
            && self.phone.trim().is_empty()
            && self.street.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentCard {
    pub id: String,
    pub label: String,
    pub holder: String,
    pub number: String,
    pub last4: String,
    pub exp_month: String,
    pub exp_year: String,
    pub network: String,
}

impl PaymentCard {
    pub fn detect_network(num: &str) -> &'static str {
        let digits: String = num.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.starts_with('4') {
            "Visa"
        } else if digits.starts_with("34") || digits.starts_with("37") {
            "Amex"
        } else if digits.starts_with('5') || digits.starts_with('2') {
            "Mastercard"
        } else if digits.starts_with('6') {
            "Discover"
        } else {
            "Card"
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionItem {
    pub id: String,
    pub native_id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub dir_path: String,
    pub store_url: Option<String>,
    pub enabled: bool,
    pub allow_private: bool,
    pub pinned: bool,
    /// Last WebView2 registration error, shown in Settings > Extensions.
    pub last_error: Option<String>,
    /// WebView2 profile names where `dir_path` (this exact version) is registered.
    pub loaded_profiles: Vec<String>,
}

impl Default for ExtensionItem {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            native_id: String::new(),
            name: "Extension".into(),
            version: "1.0".into(),
            description: String::new(),
            dir_path: String::new(),
            store_url: None,
            enabled: true,
            allow_private: false,
            pinned: true,
            last_error: None,
            loaded_profiles: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Suggestion {
    pub kind: String, // "tab", "pin", "bookmark", "history", "search", "command", "url"
    pub title: String,
    pub subtitle: String,
    pub url: String,
    pub tab_id: Option<String>,
    pub command_id: Option<String>,
    pub shortcut: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionFile {
    pub profiles: Vec<Profile>,
    pub active_profile_id: String,
    pub spaces: Vec<Space>,
    pub active_space_id: String,
    pub tabs: Vec<Tab>,
    pub active_tab_by_space: HashMap<String, String>,
    pub pin_folders: Vec<PinFolder>,
    pub tab_groups: Vec<TabGroup>,
    pub splits: Vec<SplitPair>,
    pub home_tiles: Vec<HomeTile>,
    pub archived_tabs: Vec<ArchivedTab>,
}

impl Default for SessionFile {
    fn default() -> Self {
        let p = Space::personal();
        let pid = p.id.clone();
        let t = Tab::new(&pid, "", false);
        let mut active = HashMap::new();
        active.insert(pid.clone(), t.id.clone());
        Self {
            profiles: vec![Profile::personal()],
            active_profile_id: "personal".into(),
            spaces: vec![p],
            active_space_id: pid,
            tabs: vec![t],
            active_tab_by_space: active,
            pin_folders: Vec::new(),
            tab_groups: Vec::new(),
            splits: Vec::new(),
            home_tiles: vec![
                HomeTile { id: Uuid::new_v4().to_string(), title: "GitHub".into(), url: "https://github.com".into() },
                HomeTile { id: Uuid::new_v4().to_string(), title: "YouTube".into(), url: "https://www.youtube.com".into() },
                HomeTile { id: Uuid::new_v4().to_string(), title: "Wikipedia".into(), url: "https://en.wikipedia.org".into() },
            ],
            archived_tabs: Vec::new(),
        }
    }
}

/// Parses leading notification/unread badge like "(3) Inbox" or "[12] Messages" into 3 / 12.
pub fn extract_unread_count(title: &str) -> u32 {
    let s = title.trim_start();
    let inner = if let Some(rest) = s.strip_prefix('(') {
        rest.split(')').next()
    } else if let Some(rest) = s.strip_prefix('[') {
        rest.split(']').next()
    } else {
        None
    };
    inner
        .map(str::trim)
        .and_then(|num| num.trim_end_matches('+').parse::<u32>().ok())
        .filter(|&n| n > 0 && n <= 9999)
        .unwrap_or(0)
}

pub fn display_host_or_url(raw: &str) -> String {
    if let Ok(u) = url::Url::parse(raw) {
        if let Some(h) = u.host_str() {
            return normalize_host(h);
        }
    }
    raw.to_string()
}

/// Resolves user omnibox input into a destination URL (supporting URLs, local host/ports,
/// site keyword shortcuts like `yt cats`, and configured default/shift search engines).
pub fn resolve_input(raw: &str, prefs: &Preferences, shift_pressed: bool) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }

    // Site keyword shortcut (e.g., "yt rust browser")
    if let Some((word, rest)) = text.split_once(char::is_whitespace) {
        let query = rest.trim();
        if !query.is_empty() {
            if let Some(kw) = prefs.keywords.iter().find(|k| k.word.eq_ignore_ascii_case(word)) {
                let encoded = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
                return Some(kw.template.replace("%s", &encoded));
            }
        }
    }

    // `about:extensions` and friends have no `://`, so they would otherwise become a search.
    if crate::crx::parse_extensions_page_url(text).is_some() {
        return Some(text.to_string());
    }

    // Explicit scheme
    if text.contains("://") && !text.contains(char::is_whitespace) {
        let u = if prefs.removes_click_ids { strip_click_ids(text) } else { text.to_string() };
        return Some(u);
    }

    // Localhost / IP / domain-like input
    let looks_like_host = !text.contains(char::is_whitespace)
        && (text.starts_with("localhost")
            || text.starts_with("127.0.0.1")
            || (text.contains('.')
                && !text.starts_with('.')
                && !text.ends_with('.')
                && text.split('.').next_back().map(|tld| tld.len() >= 2).unwrap_or(false)));

    if looks_like_host {
        let is_local = text.starts_with("localhost")
            || text.starts_with("127.0.0.1")
            || text.starts_with("192.168.")
            || text.starts_with("10.");
        let scheme = if is_local || !prefs.tries_https_first { "http" } else { "https" };
        let full = format!("{scheme}://{text}");
        let u = if prefs.removes_click_ids { strip_click_ids(&full) } else { full };
        return Some(u);
    }

    // Otherwise, search with primary or Shift-Return engine
    let (engine, custom) = if shift_pressed {
        if let Some(se) = prefs.shift_engine {
            (se, prefs.shift_custom.as_str())
        } else {
            (prefs.search_engine, prefs.custom_engine.as_str())
        }
    } else {
        (prefs.search_engine, prefs.custom_engine.as_str())
    };
    let encoded = url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
    Some(engine.template(custom).replace("%s", &encoded))
}

/// Builds omnibox suggestions across open tabs, pins, commands, bookmarks, and history.
pub fn build_suggestions(
    query: &str,
    tabs: &[Tab],
    bookmarks: &[Bookmark],
    history: &[HistoryEntry],
    prefs: &Preferences,
) -> Vec<Suggestion> {
    let q = query.trim().to_lowercase();
    let mut out = Vec::new();

    if q.is_empty() {
        // Recent history (top 3 non-open URLs)
        let open_urls: std::collections::HashSet<&str> = tabs.iter().map(|t| t.url.as_str()).collect();
        for h in history.iter().filter(|h| !open_urls.contains(h.url.as_str())).take(3) {
            out.push(Suggestion {
                kind: "history".into(),
                title: if h.title.is_empty() { display_host_or_url(&h.url) } else { h.title.clone() },
                subtitle: h.url.clone(),
                url: h.url.clone(),
                tab_id: None,
                command_id: None,
                shortcut: None,
            });
        }
        return out;
    }

    // 1. Open tabs & pins
    if prefs.arc_tab_popup {
        for tab in tabs {
            if tab.is_blank() {
                continue;
            }
            let title = tab.display_title();
            if title.to_lowercase().contains(&q) || tab.url.to_lowercase().contains(&q) {
                out.push(Suggestion {
                    kind: if tab.pinned { "pin".into() } else { "tab".into() },
                    title,
                    subtitle: format!("Switch to tab · {}", display_host_or_url(&tab.url)),
                    url: tab.url.clone(),
                    tab_id: Some(tab.id.clone()),
                    command_id: None,
                    shortcut: None,
                });
                if out.len() >= 3 {
                    break;
                }
            }
        }
    }

    // 2. Bookmarks
    for bm in bookmarks {
        if bm.title.to_lowercase().contains(&q) || bm.url.to_lowercase().contains(&q) {
            out.push(Suggestion {
                kind: "bookmark".into(),
                title: bm.title.clone(),
                subtitle: bm.url.clone(),
                url: bm.url.clone(),
                tab_id: None,
                command_id: None,
                shortcut: None,
            });
            if out.len() >= 6 {
                break;
            }
        }
    }

    // 3. History
    for h in history {
        if h.title.to_lowercase().contains(&q) || h.url.to_lowercase().contains(&q) {
            if out.iter().any(|s| s.url == h.url) {
                continue;
            }
            out.push(Suggestion {
                kind: "history".into(),
                title: if h.title.is_empty() { display_host_or_url(&h.url) } else { h.title.clone() },
                subtitle: h.url.clone(),
                url: h.url.clone(),
                tab_id: None,
                command_id: None,
                shortcut: None,
            });
            if out.len() >= 8 {
                break;
            }
        }
    }

    // 4. Built-in Arc-style commands
    const COMMANDS: &[(&str, &str, &str)] = &[
        ("open_settings", "Open Settings", "Ctrl+,"),
        ("settings_appearance", "Settings › Appearance", ""),
        ("settings_themes", "Settings › Themes", ""),
        ("settings_tabs", "Settings › Tabs", ""),
        ("settings_spaces", "Settings › Spaces & Pins", ""),
        ("settings_passwords", "Settings › Passwords", ""),
        ("settings_privacy", "Settings › Privacy", ""),
        ("settings_extensions", "Settings › Extensions", ""),
        ("settings_shortcuts", "Settings › Keyboard & Mouse", ""),
        ("sign_in_gmail", "Sign in with Gmail / Google", ""),
        ("create_google_account", "Create Google Account", ""),
        ("toggle_reader", "Toggle Reading Mode", "Ctrl+Shift+R"),
        ("toggle_hide", "Hide Elements on This Page", "Ctrl+Shift+H"),
        ("toggle_dusk", "Toggle Dark Mode for This Site", "Ctrl+Shift+D"),
        ("toggle_sidebar", "Toggle Sidebar", "Ctrl+S"),
        ("open_bookmarks", "Show Bookmarks", "Ctrl+Shift+O"),
        ("open_history", "Show History", "Ctrl+Y"),
        ("open_downloads", "Show Downloads", "Ctrl+Shift+J"),
        ("open_archive", "Show Archived Tabs", ""),
        ("split_current", "Split Current Page", "Ctrl+Alt+N"),
        ("new_private", "New Private Tab", "Ctrl+Shift+N"),
        ("capture_page", "Capture Page Image", "Ctrl+Shift+S"),
        ("toggle_pip", "Picture-in-Picture Video", "Ctrl+Shift+P"),
        ("site_style", "Customize Page Appearance", ""),
        ("open_hidden_list", "Hidden Page Items", ""),
        ("translate_page", "Translate This Page", ""),
        ("arc_setup", "Set Up Like Arc", ""),
        ("shortcuts_sheet", "Keyboard Shortcuts", "Ctrl+/"),
    ];
    for (id, label, key) in COMMANDS {
        if label.to_lowercase().contains(&q) {
            out.push(Suggestion {
                kind: "command".into(),
                title: (*label).into(),
                subtitle: "Command".into(),
                url: String::new(),
                tab_id: None,
                command_id: Some((*id).into()),
                shortcut: if key.is_empty() { None } else { Some((*key).into()) },
            });
        }
    }

    // 5. Direct URL / Search fallback
    if let Some(dest) = resolve_input(query, prefs, false) {
        let is_url = dest.starts_with("http") && !query.contains(' ') && query.contains('.');
        out.push(Suggestion {
            kind: if is_url { "url".into() } else { "search".into() },
            title: query.trim().to_string(),
            subtitle: if is_url {
                dest.clone()
            } else {
                format!("Search with {}", prefs.search_engine.title())
            },
            url: dest,
            tab_id: None,
            command_id: None,
            shortcut: None,
        });
    }

    out.truncate(9);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_urls_keywords_and_searches() {
        let prefs = Preferences::default();
        assert_eq!(resolve_input("example.com", &prefs, false).as_deref(), Some("https://example.com"));
        assert_eq!(resolve_input("localhost:3000", &prefs, false).as_deref(), Some("http://localhost:3000"));
        assert_eq!(
            resolve_input("yt rust browser", &prefs, false).as_deref(),
            Some("https://www.youtube.com/results?search_query=rust+browser")
        );
        assert_eq!(
            resolve_input("fast windows browser", &prefs, false).as_deref(),
            Some("https://www.google.com/search?q=fast+windows+browser")
        );
    }

    #[test]
    fn veil_rule_and_suggestions() {
        let v = Veil {
            selector: "#cookie-banner".into(),
            label: "Cookie banner".into(),
            note: None,
            print: None,
            family: None,
            shape: None,
            date: Utc::now(),
            xpath: None,
        };
        assert!(v.css_rule().contains("display: none !important"));
        let prefs = Preferences::default();
        let tab = Tab::new("00000000-0000-0000-0000-000000000001", "https://rust-lang.org", false);
        let sugs = build_suggestions("rust", &[tab], &[], &[], &prefs);
        assert!(!sugs.is_empty());
        assert_eq!(sugs[0].kind, "tab");
    }

    #[test]
    fn extracts_unread_counts_and_arc_preset() {
        assert_eq!(extract_unread_count("(3) Inbox - Gmail"), 3);
        assert_eq!(extract_unread_count("[12] Slack"), 12);
        assert_eq!(extract_unread_count("(99+) Alerts"), 99);
        assert_eq!(extract_unread_count("Normal Page Title"), 0);

        let mut prefs = Preferences::default();
        prefs.set_up_like_arc();
        assert!(prefs.address_shown);
        assert!(prefs.space_buttons);
        assert!(prefs.floating_new_tab);
    }

    #[test]
    fn prunes_old_archived_tabs_and_profile_names() {
        let now = 1_800_000_000i64;
        let mut archived = vec![
            ArchivedTab {
                id: "recent".into(),
                title: "Recent".into(),
                url: "https://example.com".into(),
                space_id: "s1".into(),
                profile_id: "personal".into(),
                archived_at: now - 5 * 86_400,
            },
            ArchivedTab {
                id: "stale".into(),
                title: "Stale".into(),
                url: "https://old.example".into(),
                space_id: "s1".into(),
                profile_id: "personal".into(),
                archived_at: now - 35 * 86_400,
            },
        ];
        prune_archived_tabs(&mut archived, now);
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].id, "recent");

        assert_eq!(Profile::personal().webview_profile_name(), "Default");
        assert_eq!(
            PaymentCard::detect_network("4111 1111 1111 1111"),
            "Visa"
        );
    }
}
