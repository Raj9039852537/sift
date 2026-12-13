use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use chrono::Utc;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde_json::{json, Value};
use tao::dpi::{LogicalPosition, LogicalSize, Position, Size};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::WindowBuilderExtWindows;
use tao::window::{Window, WindowBuilder};
use uuid::Uuid;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
use wry::{
    NewWindowResponse, PageLoadEvent, Rect, Theme, WebView, WebViewBuilder,
    WebViewBuilderExtWindows, WebViewExtWindows,
};

use tao::platform::windows::WindowExtWindows;
use crate::engine::{
    apply_dwm_window_style, attach_accelerator_hook,
    attach_tab_com_hooks, bring_webview_to_front, capture_preview_async, create_shared_environment,
    encode_png_data_url, fetch_rss_feed_async, fetch_suggestions_async, go_back, go_forward,
    inspect_unpacked_extension, install_extension_from_store_async, runtime_browser_version,
    query_renderer_memory_mb, query_total_tree_memory_mb, query_webview_favicon, reload,
    set_chrome_transparent, set_low_memory, set_muted, set_preferred_color_scheme,
    set_window_class_bg, set_zoom, stop_loading, sync_profile_extensions,
    trim_process_tree_working_set, EngineEvent, ExtSyncEntry, FilterContext, PreviewPurpose,
};
use crate::prefs::{
    AddressPlace, GpuMode, Look, NewTabPlace, Preferences, TabsLayout, WindowControlsStyle,
};
use crate::scripts;
use crate::shield::{normalize_host, strip_click_ids, Shield};
use crate::state::{
    build_suggestions, display_host_or_url, extract_unread_count, prune_archived_tabs,
    resolve_input, ArchivedTab, Bookmark, ClosedTab, ContactCard, Credential, ExtensionItem,
    HistoryEntry, HomeTile, PaymentCard, PinFolder, Profile, SessionFile, Space, SplitPair,
    Suggestion, Tab, TabGroup, Veil,
};
use crate::store;
use crate::ui;

/// What to do with a URL typed or opened before it reaches a WebView.
enum UrlRoute {
    /// Already handled (e.g. opened Sift's own Extensions page).
    Handled,
    /// Navigate to this URL instead.
    Rewrite(String),
    /// Load as given.
    Pass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingPreview {
    OverlayBackdrop,
    PageContextMenu,
    PeekBackdrop,
    MorphBackdrop,
}

struct App {
    main_window: Window,
    chrome_wv: WebView,
    env: ICoreWebView2Environment,
    proxy: EventLoopProxy<EngineEvent>,
    filter_ctx: Arc<RwLock<FilterContext>>,
    tab_wvs: HashMap<String, WebView>,
    peek_wv: Option<WebView>,
    peek_url: Option<String>,

    prefs: Preferences,
    session: SessionFile,
    bookmarks: Vec<Bookmark>,
    history: Vec<HistoryEntry>,
    downloads: Vec<crate::state::DownloadItem>,
    hidden: HashMap<String, Vec<Veil>>,
    site_styles: HashMap<String, String>,
    credentials: Vec<Credential>,
    contact: ContactCard,
    cards: Vec<PaymentCard>,
    extensions: Vec<ExtensionItem>,
    /// Native WebView2 IDs removed in Sift; purged from each profile on its next sync.
    ext_tombstones: Vec<String>,
    /// WebView2 profiles reconciled since the last extension change.
    ext_synced_profiles: HashSet<String>,
    /// Profiles with a sync pass in flight, and ones that changed again meanwhile.
    ext_sync_inflight: HashSet<String>,
    ext_sync_dirty: HashSet<String>,
    /// Item IDs whose next successful registration should toast "Installed ...".
    ext_announce: HashSet<String>,
    /// Toolbar metadata (icon, popup, options page) per extension; rebuilt when extensions change.
    ext_ui: Vec<Value>,
    /// Extension flyout (menu or popup) child webview, shown under the toolbar button.
    ext_flyout_wv: Option<WebView>,
    /// `"menu"`, or the item id of the extension whose popup the flyout shows.
    ext_flyout_kind: Option<String>,
    /// Toolbar button rect (x, y, w, h) in logical px that the flyout hangs from.
    ext_flyout_anchor: (f64, f64, f64, f64),
    ext_flyout_size: (f64, f64),
    /// Compiled subscribed filter lists (shared with the request filter).
    list_engine: Arc<crate::filterlist::ListEngine>,

    closed_tabs: Vec<ClosedTab>,
    recent_tab_ids: Vec<String>,
    overlay_mode: Option<String>,
    overlay_initial_text: String,
    overlay_force_new_tab: bool,
    overlay_target_tab_id: Option<String>,
    overlay_backdrop_snap: Option<String>,
    peek_backdrop_snap: Option<String>,

    find_open: bool,
    find_count: usize,
    page_ctx_open: bool,
    /// True once chrome has painted the snapshot that stands in for the native page views;
    /// they are only hidden after that, so no blank frame shows between the two.
    snap_painted: bool,
    pending_page_ctx: Option<Value>,
    pending_credential: Option<(String, String, String)>,
    active_autofill_items: Vec<Value>,

    browser_sources: Vec<store::BrowserImportSource>,
    last_import_summary: Option<String>,
    arc_undo_snapshot: Option<Preferences>,
    arc_report: Option<String>,

    preview_seq: u64,
    overlay_seq: u64,
    pending_previews: HashMap<u64, PendingPreview>,
    /// Command id whose new shortcut is being captured in Settings.
    shortcut_capture: Option<String>,

    suggest_seq: u64,
    pending_suggest_target: HashMap<u64, String>,
    last_local_suggestions: HashMap<u64, Vec<Suggestion>>,

    fullscreen: bool,
    gpu_restart_needed: bool,
    site_strip_open: bool,
    morph_omni_open: bool,
    morph_snap_ready: bool,
    pending_split_ratio: Option<f64>,
    anim_side_w: Option<f64>,
    anim_start_w: f64,
    anim_target_w: f64,
    anim_step: u8,
    anim_gen: u64,
    theme_image_shared: Arc<RwLock<Option<String>>>,
    window_revealed: bool,
    last_ram_trim_ts: i64,
    verify_dir: Option<PathBuf>,
    verify_log: Vec<Value>,
    record_dir: Option<PathBuf>,
    record_clip: String,
    record_active: bool,
    record_start: std::time::Instant,
    record_timestamps: Vec<(u32, u64)>,
}

impl App {
    fn effective_dark(&self) -> bool {
        match self.prefs.look {
            Look::Light => false,
            Look::Dark => true,
            Look::System => store::windows_prefers_dark(),
        }
    }

    fn wry_theme(&self) -> Theme {
        match self.prefs.look {
            Look::Light => Theme::Light,
            Look::Dark => Theme::Dark,
            Look::System => Theme::Auto,
        }
    }

    fn active_space_id(&self) -> String {
        self.session.active_space_id.clone()
    }

    fn active_tab_id(&self) -> Option<String> {
        self.session
            .active_tab_by_space
            .get(&self.session.active_space_id)
            .cloned()
            .or_else(|| {
                self.session
                    .tabs
                    .iter()
                    .find(|t| t.space_id == self.session.active_space_id)
                    .map(|t| t.id.clone())
            })
    }

    fn active_tab(&self) -> Option<&Tab> {
        let id = self.active_tab_id()?;
        self.session.tabs.iter().find(|t| t.id == id)
    }

    fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        let id = self.active_tab_id()?;
        self.session.tabs.iter_mut().find(|t| t.id == id)
    }

    fn touch_tab_mru(&mut self, tab_id: &str) {
        self.recent_tab_ids.retain(|id| id != tab_id);
        self.recent_tab_ids.insert(0, tab_id.to_string());
        if self.recent_tab_ids.len() > 40 {
            self.recent_tab_ids.truncate(40);
        }
        let now = Utc::now().timestamp();
        if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tab_id) {
            t.last_touched = now;
        }
    }

    fn active_profile_id(&self) -> String {
        self.session
            .spaces
            .iter()
            .find(|s| s.id == self.session.active_space_id)
            .map(|s| s.profile_id.clone())
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| self.session.active_profile_id.clone())
    }

    fn profile_by_id(&self, id: &str) -> Profile {
        self.session
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .unwrap_or_else(Profile::personal)
    }

    fn save_all(&self) {
        let pid = self.active_profile_id();
        store::save_json("settings.json", &self.prefs);
        store::save_json("session.json", &self.session);
        store::save_json(&store::scoped_store_name("bookmarks", &pid), &self.bookmarks);
        store::save_json(&store::scoped_store_name("history", &pid), &self.history);
        store::save_json("downloads.json", &self.downloads);
        store::save_json("hidden.json", &self.hidden);
        store::save_json("styles.json", &self.site_styles);
        store::save_json("me.json", &self.contact);
        store::save_json("extensions.json", &self.extensions);
        store::save_json("extension_tombstones.json", &self.ext_tombstones);
        store::save_vault("vault.bin", &self.credentials);
        store::save_vault("cards.bin", &self.cards);
    }

    // ---- subscribed filter lists -------------------------------------------------

    fn filter_list_cache(id: &str) -> std::path::PathBuf {
        let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        store::data_dir().join("filterlists").join(format!("{safe}.txt"))
    }

    /// Downloads the given lists on a worker thread, then reports back.
    fn fetch_filter_lists(&mut self, ids: Vec<String>) {
        let mut jobs: Vec<(String, String)> = Vec::new();
        for l in &mut self.prefs.filter_lists {
            if ids.contains(&l.id) && !l.url.is_empty() {
                l.busy = true;
                l.error.clear();
                jobs.push((l.id.clone(), l.url.clone()));
            }
        }
        if jobs.is_empty() {
            self.build_filter_lists();
            return;
        }
        self.push_chrome_state();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let mut done = Vec::new();
            for (id, url) in jobs {
                let res = crate::engine::fetch_http_bytes(&url, 24 * 1024 * 1024).and_then(|bytes| {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let head: String = text.chars().take(400).collect::<String>().to_ascii_lowercase();
                    if text.len() < 64 || head.contains("<html") || head.contains("<!doctype") {
                        return Err("The address did not return a filter list".to_string());
                    }
                    let path = Self::filter_list_cache(&id);
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    std::fs::write(&path, text).map_err(|e| e.to_string())
                });
                done.push((id, res.err().unwrap_or_default()));
            }
            let _ = proxy.send_event(EngineEvent::FilterListsFetched { done });
        });
    }

    /// Re-downloads enabled lists that are missing or older than four days.
    fn refresh_stale_filter_lists(&mut self) {
        let now = Utc::now().timestamp();
        let ids: Vec<String> = self
            .prefs
            .filter_lists
            .iter()
            .filter(|l| {
                l.enabled
                    && !l.url.is_empty()
                    && (now - l.updated > 4 * 86_400 || !Self::filter_list_cache(&l.id).exists())
            })
            .map(|l| l.id.clone())
            .collect();
        if !ids.is_empty() {
            self.fetch_filter_lists(ids);
        }
    }

    /// Compiles every enabled list on a worker thread and swaps the result in.
    fn build_filter_lists(&mut self) {
        let jobs: Vec<(String, std::path::PathBuf)> = self
            .prefs
            .filter_lists
            .iter()
            .filter(|l| l.enabled)
            .map(|l| {
                let path = if l.file.is_empty() {
                    Self::filter_list_cache(&l.id)
                } else {
                    std::path::PathBuf::from(&l.file)
                };
                (l.id.clone(), path)
            })
            .collect();
        if jobs.is_empty() {
            self.list_engine = Arc::new(crate::filterlist::ListEngine::new());
            self.sync_filter_context();
            return;
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let mut engine = crate::filterlist::ListEngine::new();
            let mut counts = Vec::new();
            for (id, path) in jobs {
                let n = match std::fs::read(&path) {
                    Ok(bytes) => engine.add_list(&String::from_utf8_lossy(&bytes)),
                    Err(_) => 0,
                };
                counts.push((id, n));
            }
            let _ = proxy.send_event(EngineEvent::FilterListsBuilt { engine: Arc::new(engine), counts });
        });
    }

    fn on_filter_lists_fetched(&mut self, done: Vec<(String, String)>) {
        let now = Utc::now().timestamp();
        for (id, err) in done {
            if let Some(l) = self.prefs.filter_lists.iter_mut().find(|l| l.id == id) {
                l.busy = false;
                if err.is_empty() {
                    l.updated = now;
                    l.error.clear();
                } else {
                    l.error = err;
                }
            }
        }
        self.save_all();
        self.build_filter_lists();
        self.push_chrome_state();
    }

    fn on_filter_lists_built(&mut self, engine: Arc<crate::filterlist::ListEngine>, counts: Vec<(String, usize)>) {
        for (id, n) in counts {
            if let Some(l) = self.prefs.filter_lists.iter_mut().find(|l| l.id == id) {
                l.rules = n;
                if n == 0 && l.error.is_empty() {
                    let missing = if l.file.is_empty() {
                        !Self::filter_list_cache(&l.id).exists()
                    } else {
                        !Path::new(&l.file).exists()
                    };
                    if missing {
                        l.error = "List file not found - use Update".into();
                    }
                }
            }
        }
        self.list_engine = engine;
        self.sync_filter_context();
        self.save_all();
        self.push_chrome_state();
    }

    /// Re-sends the cosmetic CSS for the page a tab has just finished loading, because the
    /// script injected at webview creation only knows the host the tab started on.
    fn refresh_shield_css(&self, tab_id: &str) {
        let Some(t) = self.session.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        if t.is_internal() || t.is_blank() {
            return;
        }
        let css = match self.filter_ctx.read() {
            Ok(c) => c.shield.cosmetic_css_for(t.host().as_deref()),
            Err(_) => return,
        };
        if let (Some(wv), Ok(lit)) = (self.tab_wvs.get(tab_id), serde_json::to_string(&css)) {
            let _ = wv.evaluate_script(&format!(
                "window.__officeSheet && window.__officeSheet('office-shield', {lit});"
            ));
        }
    }

    fn handle_filter_list_action(&mut self, action: &str, msg: &Value) {
        let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        match action {
            "filterListToggle" => {
                let on = msg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
                let mut need_fetch = false;
                if let Some(l) = self.prefs.filter_lists.iter_mut().find(|l| l.id == id) {
                    l.enabled = on;
                    need_fetch = on && !l.url.is_empty() && !Self::filter_list_cache(&l.id).exists();
                }
                if need_fetch {
                    self.fetch_filter_lists(vec![id]);
                } else {
                    self.build_filter_lists();
                }
            }
            "filterListAddUrl" => {
                let url = msg.get("url").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                let ok = url::Url::parse(&url).map(|u| matches!(u.scheme(), "http" | "https")).unwrap_or(false);
                if !ok {
                    self.show_toast("Enter a full http(s) address for the list");
                    return;
                }
                if self.prefs.filter_lists.iter().any(|l| l.url == url) {
                    self.show_toast("That list is already added");
                    return;
                }
                let host = url::Url::parse(&url)
                    .ok()
                    .and_then(|u| u.host_str().map(ToString::to_string))
                    .unwrap_or_else(|| "Custom list".into());
                let name = msg
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or(host);
                let new_id = format!("custom-{}", Utc::now().timestamp_millis());
                self.prefs.filter_lists.push(crate::prefs::FilterListSub {
                    id: new_id.clone(),
                    name,
                    url,
                    enabled: true,
                    ..Default::default()
                });
                self.fetch_filter_lists(vec![new_id]);
            }
            "filterListAddFile" => {
                let Some(p) = rfd::FileDialog::new()
                    .add_filter("Filter lists", &["txt", "list", "adblock"])
                    .add_filter("All files", &["*"])
                    .pick_file()
                else {
                    return;
                };
                let file = p.to_string_lossy().to_string();
                if self.prefs.filter_lists.iter().any(|l| l.file == file) {
                    self.show_toast("That file is already added");
                    return;
                }
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Local list".into());
                self.prefs.filter_lists.push(crate::prefs::FilterListSub {
                    id: format!("file-{}", Utc::now().timestamp_millis()),
                    name,
                    file,
                    enabled: true,
                    updated: Utc::now().timestamp(),
                    ..Default::default()
                });
                self.build_filter_lists();
            }
            "filterListRemove" => {
                if let Some(pos) = self.prefs.filter_lists.iter().position(|l| l.id == id && !l.builtin) {
                    let removed = self.prefs.filter_lists.remove(pos);
                    if removed.file.is_empty() {
                        let _ = std::fs::remove_file(Self::filter_list_cache(&removed.id));
                    }
                    self.build_filter_lists();
                }
            }
            "filterListUpdate" => {
                // One list, or every enabled downloaded list; local-file lists are simply re-read.
                let ids: Vec<String> = self
                    .prefs
                    .filter_lists
                    .iter()
                    .filter(|l| if id.is_empty() { l.enabled } else { l.id == id })
                    .filter(|l| !l.url.is_empty())
                    .map(|l| l.id.clone())
                    .collect();
                if ids.is_empty() {
                    self.build_filter_lists();
                } else {
                    self.fetch_filter_lists(ids);
                }
            }
            _ => {}
        }
        self.save_all();
        self.push_chrome_state();
    }

    fn sync_filter_context(&self) {
        if let Ok(mut ctx) = self.filter_ctx.write() {
            ctx.shield = Shield::new(
                self.prefs.shielded,
                self.prefs.paused_shield_hosts.clone(),
                &self.prefs.custom_filters,
            );
            ctx.shield.lists = if self.list_engine.is_empty() {
                None
            } else {
                Some(self.list_engine.clone())
            };
            ctx.sends_gpc = self.prefs.sends_privacy_signal;
        }
        if let Ok(mut img) = self.theme_image_shared.write() {
            *img = self.prefs.home_tuning.image_path.clone();
        }
    }

    fn is_dusk_active(&self, host: Option<&str>) -> bool {
        if self.prefs.dusk_paused_everywhere {
            return false;
        }
        if let Some(h) = host {
            if let Some(&override_val) = self.prefs.dusk_sites.get(h) {
                return override_val;
            }
        }
        self.prefs.darkens_pages && self.effective_dark()
    }

    fn curtain_css_for(&self, host: Option<&str>) -> String {
        let Some(h) = host else { return String::new() };
        self.hidden
            .get(h)
            .map(|list| list.iter().map(|v| v.css_rule()).collect::<Vec<_>>().join("\n"))
            .unwrap_or_default()
    }

    fn site_css_for(&self, host: Option<&str>) -> String {
        if !self.prefs.sites_styles {
            return String::new();
        }
        host.and_then(|h| self.site_styles.get(h).cloned())
            .unwrap_or_default()
    }

    fn sidebar_rest_width(&self) -> f64 {
        let is_icons = self.prefs.tabs_layout == TabsLayout::Icons
            || (self.prefs.narrows_to_icons && self.prefs.narrowed);
        let side_hidden = self.prefs.tabs_layout == TabsLayout::Top
            || (self.prefs.sidebar_folded && !self.prefs.fold_to_icons);
        if side_hidden {
            0.0
        } else if is_icons || (self.prefs.sidebar_folded && self.prefs.fold_to_icons) {
            54.0
        } else {
            self.prefs.side_width
        }
    }

    fn toggle_sidebar_animated(&mut self) {
        let start_w = self.anim_side_w.unwrap_or_else(|| self.sidebar_rest_width());
        self.prefs.sidebar_folded = !self.prefs.sidebar_folded;
        let target_w = self.sidebar_rest_width();

        if !self.prefs.reduce_animations
            && (start_w - target_w).abs() > 1.0
            && self.prefs.tabs_layout != TabsLayout::Top
        {
            self.anim_gen = self.anim_gen.wrapping_add(1);
            self.anim_start_w = start_w;
            self.anim_target_w = target_w;
            self.anim_step = 0;
            self.anim_side_w = Some(start_w);
            let anim_id = self.anim_gen;
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                for _ in 0..14 {
                    std::thread::sleep(Duration::from_millis(14));
                    if proxy.send_event(EngineEvent::AnimTick(anim_id)).is_err() {
                        break;
                    }
                }
            });
        } else {
            self.anim_side_w = None;
        }
        self.layout_webviews();
        self.push_chrome_state();
        self.save_all();
    }

    fn step_animation(&mut self, anim_id: u64) {
        if anim_id != self.anim_gen || self.anim_side_w.is_none() {
            return;
        }
        self.anim_step += 1;
        const TOTAL: u8 = 14;
        if self.anim_step >= TOTAL {
            self.anim_side_w = None;
        } else {
            let t = self.anim_step as f64 / TOTAL as f64;
            let ease = 1.0 - (1.0 - t).powi(3);
            let cur = self.anim_start_w + (self.anim_target_w - self.anim_start_w) * ease;
            self.anim_side_w = Some(cur);
        }
        self.layout_webviews();
    }

    /// Computes exact `#card-shell` logical bounds inside `main_window`.
    fn card_logical_rect(&self) -> (f64, f64, f64, f64) {
        let scale = self.main_window.scale_factor();
        let size = self.main_window.inner_size().to_logical::<f64>(scale);
        let w = size.width.max(200.0);
        let h = size.height.max(120.0);

        if self.fullscreen {
            return (0.0, 0.0, w, h);
        }

        let side_hidden = self.prefs.tabs_layout == TabsLayout::Top
            || (self.prefs.sidebar_folded && !self.prefs.fold_to_icons);
        let side_w = self.anim_side_w.unwrap_or_else(|| self.sidebar_rest_width());

        let show_stage_toolbar = self.prefs.tabs_layout != TabsLayout::Top
            && (side_hidden || (self.prefs.address_shown && self.prefs.address_place == AddressPlace::Page));
        let mut top_h = if self.prefs.tabs_layout == TabsLayout::Top {
            if self.prefs.compact_strip { 36.0 } else { 52.0 }
        } else if show_stage_toolbar {
            40.0
        } else {
            0.0
        };

        let active_tab = self.active_tab();
        let active_blank = active_tab.map(|t| t.is_blank()).unwrap_or(true);
        let active_internal = active_tab.map(|t| t.is_internal()).unwrap_or(false);
        let show_bm = self.prefs.bookmarks_bar
            && !self.prefs.bookmarks_side
            && (!self.prefs.bookmarks_new_tab_only || active_blank)
            && !self.bookmarks.is_empty();
        if show_bm {
            top_h += 30.0;
        }
        if self.site_strip_open && !active_blank && !active_internal {
            top_h += 44.0;
        }
        if self.morph_omni_open && !active_blank {
            top_h += 48.0;
        }
        let space_id = self.active_space_id();
        let active_split = self.active_tab_id().is_some_and(|aid| {
            self.session
                .splits
                .iter()
                .any(|s| s.space_id == space_id && (s.left_id == aid || s.right_id == aid))
        });
        if active_split && self.prefs.split_controls {
            top_h += 32.0;
        }
        if self.find_open {
            top_h += 40.0;
        }

        let use_card = self.prefs.cards && self.prefs.tabs_layout != TabsLayout::Top;
        let gap = if use_card { 8.0 } else { 0.0 };
        let border = if use_card { 1.0 } else { 0.0 };

        let x = match self.prefs.tabs_layout {
            TabsLayout::Right => gap + border,
            TabsLayout::Top => 0.0,
            TabsLayout::Left | TabsLayout::Icons => {
                if side_w > 0.0 {
                    side_w + border
                } else {
                    gap + border
                }
            }
        };

        let right_margin = if use_card { gap + border } else { 0.0 };
        let right_side_w = if self.prefs.tabs_layout == TabsLayout::Right {
            side_w
        } else {
            0.0
        };
        let left_taken = if self.prefs.tabs_layout == TabsLayout::Right {
            gap + border
        } else {
            x
        };

        let y = top_h + gap + border;
        let card_w = (w - left_taken - right_side_w - right_margin).max(10.0);
        let card_h = (h - y - gap - border).max(10.0);
        (x, y, card_w, card_h)
    }

    fn make_rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect {
            position: Position::Logical(LogicalPosition::new(x, y)),
            size: Size::Logical(LogicalSize::new(w.max(1.0), h.max(1.0))),
        }
    }

    fn next_preview_seq(&mut self, purpose: PendingPreview) -> u64 {
        self.preview_seq += 1;
        let seq = self.preview_seq;
        self.pending_previews.insert(seq, purpose);
        seq
    }

    fn layout_webviews(&mut self) {
        let scale = self.main_window.scale_factor();
        let win_l = self.main_window.inner_size().to_logical::<f64>(scale);
        let _ = self
            .chrome_wv
            .set_bounds(Self::make_rect(0.0, 0.0, win_l.width, win_l.height));

        let (cx, cy, cw, ch) = self.card_logical_rect();
        let space_id = self.active_space_id();
        let active_id = self.active_tab_id();

        let split = active_id.as_ref().and_then(|aid| {
            self.session
                .splits
                .iter()
                .find(|s| s.space_id == space_id && (&s.left_id == aid || &s.right_id == aid))
                .cloned()
        });

        let mut visible_ids: Vec<(String, Rect)> = Vec::new();
        if let Some(sp) = split {
            let ratio = self.pending_split_ratio.unwrap_or(sp.ratio).clamp(0.2, 0.8);
            let left_w = (cw * ratio - 5.0).max(20.0);
            let right_x = cx + left_w + 10.0;
            let right_w = (cw - left_w - 10.0).max(20.0);
            if self.session.tabs.iter().any(|t| t.id == sp.left_id && !t.is_blank() && !t.is_internal()) {
                self.ensure_tab_webview(&sp.left_id);
                visible_ids.push((sp.left_id, Self::make_rect(cx, cy, left_w, ch)));
            }
            if self.session.tabs.iter().any(|t| t.id == sp.right_id && !t.is_blank() && !t.is_internal()) {
                self.ensure_tab_webview(&sp.right_id);
                visible_ids.push((sp.right_id, Self::make_rect(right_x, cy, right_w, ch)));
            }
        } else if let Some(aid) = active_id {
            if self.session.tabs.iter().any(|t| t.id == aid && !t.is_blank() && !t.is_internal()) {
                self.ensure_tab_webview(&aid);
                visible_ids.push((aid, Self::make_rect(cx, cy, cw, ch)));
            }
        }

        // Hide all child page webviews whenever unified chrome overlay, page context menu, Peek, or Morph Omnibox backdrop hides them
        let chrome_covers_stage = ((self.overlay_mode.is_some() || self.page_ctx_open)
            && self.snap_painted)
            || self.peek_wv.is_some()
            || (self.morph_omni_open && self.morph_snap_ready);

        for (tid, wv) in &self.tab_wvs {
            if let Some((_, rect)) = visible_ids.iter().find(|(id, _)| id == tid) {
                let _ = wv.set_bounds(*rect);
                let _ = wv.set_visible(!chrome_covers_stage);
                if self.prefs.low_memory_mode {
                    set_low_memory(wv, false);
                }
                if !chrome_covers_stage {
                    bring_webview_to_front(wv);
                }
            } else {
                let _ = wv.set_visible(false);
                if self.prefs.low_memory_mode {
                    set_low_memory(wv, true);
                }
            }
        }

        if self.prefs.low_memory_mode {
            let viewing_web = !visible_ids.is_empty()
                && !chrome_covers_stage
                && !self.morph_omni_open
                && !self.site_strip_open
                && !self.find_open;
            set_low_memory(&self.chrome_wv, viewing_web);
        }

        if let Some(pwv) = &self.peek_wv {
            let show_peek = self.overlay_mode.is_none() && !self.page_ctx_open;
            let pw = (cw * 0.82).max(240.0);
            let px = cx + (cw - pw) * 0.5;
            let py = cy + 14.0 + 36.0;
            let ph = (ch - 72.0).max(180.0);
            let _ = pwv.set_bounds(Self::make_rect(px, py, pw, ph));
            let _ = pwv.set_visible(show_peek);
            if show_peek {
                bring_webview_to_front(pwv);
            }
        }

        if let Some(fwv) = &self.ext_flyout_wv {
            let show = self.overlay_mode.is_none() && !self.page_ctx_open && !self.morph_omni_open;
            let _ = fwv.set_bounds(self.ext_flyout_rect());
            let _ = fwv.set_visible(show);
            if show {
                bring_webview_to_front(fwv);
            }
        }
    }

    fn ensure_tab_webview(&mut self, tab_id: &str) {
        if self.tab_wvs.contains_key(tab_id) {
            return;
        }
        let Some(tab) = self.session.tabs.iter().find(|t| t.id == tab_id).cloned() else {
            return;
        };
        if tab.is_blank() || tab.is_internal() {
            return;
        }
        self.enforce_live_tab_cap();
        let host = tab.host();
        let shield_css = {
            let ctx = self.filter_ctx.read().unwrap();
            ctx.shield.cosmetic_css_for(host.as_deref())
        };
        let yt_block = self.prefs.shielded
            && !host
                .as_deref()
                .map(|h| {
                    let ctx = self.filter_ctx.read().unwrap();
                    ctx.shield.is_paused(Some(h))
                })
                .unwrap_or(false);
        let curtain_css = self.curtain_css_for(host.as_deref());
        let site_css = self.site_css_for(host.as_deref());
        let dusk_active = self.is_dusk_active(host.as_deref());

        let init_js = scripts::build_page_init_script(
            &tab.id,
            &shield_css,
            yt_block,
            &curtain_css,
            &site_css,
            dusk_active,
            self.prefs.backspace_back,
            false,
        );

        let (cx, cy, cw, ch) = self.card_logical_rect();
        let tid_title = tab.id.clone();
        let proxy_title = self.proxy.clone();
        let tid_load = tab.id.clone();
        let proxy_load = self.proxy.clone();
        let tid_ipc = tab.id.clone();
        let proxy_ipc = self.proxy.clone();
        let space_nw = tab.space_id.clone();
        let proxy_nw = self.proxy.clone();
        let tid_nav = tab.id.clone();
        let filter_nav = self.filter_ctx.clone();
        let dl_dir = PathBuf::from(&self.prefs.downloads_dir);
        let ask_save = self.prefs.asks_where_to_save;
        let proxy_dl1 = self.proxy.clone();
        let proxy_dl2 = self.proxy.clone();

        let mut builder = WebViewBuilder::new()
            .with_environment(self.env.clone())
            .with_bounds(Self::make_rect(cx, cy, cw, ch))
            .with_theme(self.wry_theme())
            .with_browser_extensions_enabled(true)
            .with_default_context_menus(false)
            .with_browser_accelerator_keys(false)
            .with_url(&tab.url)
            .with_initialization_script(&init_js)
            .with_document_title_changed_handler(move |title| {
                let _ = proxy_title.send_event(EngineEvent::TabTitle {
                    tab_id: tid_title.clone(),
                    title,
                });
            })
            .with_on_page_load_handler(move |ev, url| {
                let started = matches!(ev, PageLoadEvent::Started);
                let _ = proxy_load.send_event(EngineEvent::TabLoad {
                    tab_id: tid_load.clone(),
                    started,
                    url,
                });
            })
            .with_navigation_handler(move |url| {
                if let Ok(mut ctx) = filter_nav.write() {
                    ctx.tab_urls.insert(tid_nav.clone(), url);
                }
                true
            })
            .with_new_window_req_handler(move |url, _features| {
                let lower = url.to_ascii_lowercase();
                if lower.contains("accounts.google.com")
                    || lower.contains("accounts.youtube.com")
                    || lower.contains("/oauth")
                    || lower.contains("oauth2")
                    || lower.contains("login.microsoftonline.com")
                    || lower.contains("appleid.apple.com")
                    || lower.contains("github.com/login")
                {
                    return NewWindowResponse::Allow;
                }
                let _ = proxy_nw.send_event(EngineEvent::OpenLinkInTab {
                    url,
                    space_id: space_nw.clone(),
                    background: false,
                });
                NewWindowResponse::Deny
            })
            .with_download_started_handler(move |url, dest| {
                let filename = dest
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("download")
                    .to_string();
                let final_path = if ask_save {
                    if let Some(chosen) = rfd::FileDialog::new().set_file_name(&filename).save_file()
                    {
                        chosen
                    } else {
                        return false;
                    }
                } else {
                    let _ = std::fs::create_dir_all(&dl_dir);
                    dl_dir.join(&filename)
                };
                *dest = final_path.clone();
                let _ = proxy_dl1.send_event(EngineEvent::DownloadStarted {
                    id: Uuid::new_v4().to_string(),
                    url,
                    filename,
                    save_path: final_path.to_string_lossy().to_string(),
                });
                true
            })
            .with_download_completed_handler(move |url, path, success| {
                let _ = proxy_dl2.send_event(EngineEvent::DownloadFinished {
                    url,
                    path: path.map(|p| p.to_string_lossy().to_string()),
                    success,
                });
            })
            .with_ipc_handler(move |req| {
                let _ = proxy_ipc.send_event(EngineEvent::PageMessage {
                    raw: req.body().clone(),
                });
                let _ = &tid_ipc;
            });

        let ext_profile = self.tab_profile_name(&tab);
        if tab.private {
            builder = builder.with_incognito(true);
        } else if let Some(prof_name) = &ext_profile {
            builder = builder.with_profile_name(prof_name);
            // "Add to Sift" button on Chrome Web Store detail pages (no-op on every other host).
            builder = builder.with_initialization_script(&scripts::store_install_button_script(&tab.id));
        }
        // Extensions run natively through WebView2 (`AddBrowserExtension`, synced per profile below).
        // The old fallback that injected every content script into every page's main world is gone:
        // it ignored `matches`, had no `chrome.*` APIs, and double-ran scripts once native loading works.

        if let Ok(mut ctx) = self.filter_ctx.write() {
            ctx.tab_urls.insert(tab.id.clone(), tab.url.clone());
        }

        if let Ok(wv) = builder.build_as_child(&self.main_window) {
            let dark = self.effective_dark();
            let _ = wv.set_background_color(if dark { (15, 15, 18, 255) } else { (255, 255, 255, 255) });
            set_preferred_color_scheme(&wv, if dark { Look::Dark } else { Look::Light });
            attach_tab_com_hooks(
                tab.id.clone(),
                &wv,
                &self.env,
                self.filter_ctx.clone(),
                self.proxy.clone(),
            );
            if (tab.zoom - 1.0).abs() > 0.01 {
                set_zoom(&wv, tab.zoom);
            }
            if tab.muted {
                set_muted(&wv, true);
            }
            self.tab_wvs.insert(tab.id.clone(), wv);
            if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                t.is_live = true;
                t.sleeping = false;
            }
            // First live WebView of this profile since the last change: reconcile its extensions.
            if let Some(prof) = ext_profile {
                if !self.ext_synced_profiles.contains(&prof) {
                    self.sync_extensions_for_profile(&prof);
                }
            }
        }
    }

    /// WebView2 profile name a tab runs in; `None` for private (InPrivate) tabs, whose profile
    /// shares Chromium's extension registry with the regular one and must never be modified.
    fn tab_profile_name(&self, tab: &Tab) -> Option<String> {
        if tab.private {
            return None;
        }
        let space_profile = self
            .session
            .spaces
            .iter()
            .find(|s| s.id == tab.space_id)
            .map(|s| s.profile_id.clone())
            .unwrap_or_else(|| Space::personal().profile_id);
        let prof_id = if space_profile.is_empty() {
            self.session.active_profile_id.clone()
        } else {
            space_profile
        };
        Some(self.profile_by_id(&prof_id).webview_profile_name())
    }

    /// Distinct profile names that currently have at least one live tab WebView.
    fn live_extension_profiles(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for tab_id in self.tab_wvs.keys() {
            if let Some(tab) = self.session.tabs.iter().find(|t| &t.id == tab_id) {
                if let Some(p) = self.tab_profile_name(tab) {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }

    fn sync_extensions_for_profile(&mut self, profile: &str) {
        if self.ext_sync_inflight.contains(profile) {
            self.ext_sync_dirty.insert(profile.to_string());
            return;
        }
        let wv_tab = self.tab_wvs.keys().find(|tid| {
            self.session
                .tabs
                .iter()
                .find(|t| &t.id == *tid)
                .and_then(|t| self.tab_profile_name(t))
                .as_deref()
                == Some(profile)
        });
        let Some(wv) = wv_tab.and_then(|tid| self.tab_wvs.get(tid)) else {
            // Nothing live in this profile; it syncs when its first tab opens.
            self.ext_synced_profiles.remove(profile);
            return;
        };
        let entries: Vec<ExtSyncEntry> = self
            .extensions
            .iter()
            .filter(|e| !e.dir_path.is_empty())
            .map(|e| ExtSyncEntry {
                item_id: e.id.clone(),
                dir: PathBuf::from(&e.dir_path),
                native_id: e.native_id.clone(),
                enabled: e.enabled,
                loaded_here: e.loaded_profiles.iter().any(|p| p == profile),
            })
            .collect();
        match sync_profile_extensions(
            wv,
            profile.to_string(),
            entries,
            self.ext_tombstones.clone(),
            self.proxy.clone(),
        ) {
            Ok(()) => {
                self.ext_sync_inflight.insert(profile.to_string());
                self.ext_synced_profiles.insert(profile.to_string());
            }
            Err(e) => {
                for ext in &mut self.extensions {
                    ext.last_error = Some(e.clone());
                }
                self.ext_announce.clear();
                self.show_toast(&format!("Extensions unavailable: {e}"));
                self.push_overlay_state();
            }
        }
    }

    /// Re-reconciles every live profile now; profiles without live tabs sync when they next open one.
    fn resync_all_extensions(&mut self) {
        self.rebuild_ext_ui();
        self.ext_synced_profiles.clear();
        for p in self.live_extension_profiles() {
            self.sync_extensions_for_profile(&p);
        }
    }

    fn has_live_extension_profile(&self) -> bool {
        !self.live_extension_profiles().is_empty()
    }

    /// Unpacked folders load in place (live-editable for developers), unless they contain
    /// reserved `_` entries Chromium refuses, e.g. `_metadata` in a folder copied out of another
    /// browser's profile: then a sanitized copy managed by Sift is loaded instead.
    fn loadable_unpacked_dir(picked: &Path) -> Result<PathBuf, String> {
        if crate::crx::illegal_reserved_names(picked).is_empty() {
            return Ok(picked.to_path_buf());
        }
        let copy = store::data_dir()
            .join("extensions")
            .join(format!("unpacked-{}", Uuid::new_v4().simple()));
        crate::crx::copy_dir_recursive(picked, &copy)
            .map_err(|e| format!("Could not copy extension folder: {e}"))?;
        let _ = crate::crx::sanitize_unpacked_dir(&copy);
        let bad = crate::crx::illegal_reserved_names(&copy);
        if !bad.is_empty() {
            let _ = std::fs::remove_dir_all(&copy);
            return Err(format!(
                "Can't load: file names starting with \"_\" are reserved by Chromium ({})",
                bad.join(", ")
            ));
        }
        Ok(copy)
    }

    fn start_store_install(&mut self, input: &str) {
        let input = input.trim();
        if input.is_empty() {
            return;
        }
        self.show_toast("Downloading extension from Chrome Web Store...");
        install_extension_from_store_async(
            input.to_string(),
            store::data_dir().join("extensions"),
            runtime_browser_version(&self.env),
            self.proxy.clone(),
        );
    }

    /// Adds or updates an extension item (matched by `id`, else by folder) and loads it everywhere.
    fn upsert_extension(
        &mut self,
        id: String,
        info: crate::engine::ExtensionManifestInfo,
        dir: &Path,
        store_url: Option<String>,
    ) -> String {
        let dir_s = dir.to_string_lossy().into_owned();
        let pos = self
            .extensions
            .iter()
            .position(|e| e.id == id)
            .or_else(|| self.extensions.iter().position(|e| e.dir_path == dir_s));
        let item_id = if let Some(pos) = pos {
            let e = &mut self.extensions[pos];
            e.name = info.name;
            e.version = info.version;
            e.description = info.description;
            e.dir_path = dir_s;
            if store_url.is_some() {
                e.store_url = store_url;
            }
            e.last_error = None;
            e.loaded_profiles.clear(); // new folder/version: re-register in every profile
            e.id.clone()
        } else {
            self.extensions.push(ExtensionItem {
                id: id.clone(),
                native_id: String::new(),
                name: info.name,
                version: info.version,
                description: info.description,
                dir_path: dir_s,
                store_url,
                enabled: true,
                allow_private: false,
                pinned: true,
                last_error: None,
                loaded_profiles: Vec::new(),
            });
            id
        };
        self.ext_announce.insert(item_id.clone());
        item_id
    }

    /// Rebuilds the toolbar/flyout metadata (icon, popup, options page) from each manifest.
    fn rebuild_ext_ui(&mut self) {
        self.ext_ui = self
            .extensions
            .iter()
            .map(|e| {
                let dir = Path::new(&e.dir_path);
                let info = crate::crx::read_action_info(dir);
                let icon = info
                    .icon
                    .as_deref()
                    .and_then(|r| crate::crx::icon_data_url(dir, r))
                    .filter(|u| u.len() <= 100_000);
                json!({
                    "id": e.id,
                    "nativeId": e.native_id,
                    "name": e.name,
                    "enabled": e.enabled,
                    "icon": icon,
                    "popup": info.popup,
                    "options": info.options,
                    "title": info.title,
                })
            })
            .collect();
    }

    /// Handles `chrome://extensions`-style URLs and `chrome-extension://` URLs before they reach
    /// a WebView: the former open Sift's Extensions settings, the latter get their ID mapped to the
    /// ID WebView2 assigned (IDs copied from another browser differ for imported folders).
    fn route_special_url(&mut self, url: &str) -> UrlRoute {
        if let Some(focus) = crate::crx::parse_extensions_page_url(url) {
            self.open_extensions_page(focus.as_deref());
            return UrlRoute::Handled;
        }
        if let Some(id) = crate::crx::parse_extension_url_id(url) {
            if self.extensions.iter().any(|e| e.enabled && e.native_id == id) {
                return UrlRoute::Pass;
            }
            if let Some(e) = self
                .extensions
                .iter()
                .find(|e| e.enabled && !e.native_id.is_empty() && e.id == id)
            {
                return UrlRoute::Rewrite(crate::crx::replace_extension_url_id(url, &e.native_id));
            }
            self.show_toast(&format!(
                "No enabled extension with ID {id} - see Settings > Extensions for the IDs Sift uses"
            ));
            self.open_extensions_page(None);
            return UrlRoute::Handled;
        }
        UrlRoute::Pass
    }

    /// Opens Settings > Extensions, scrolled to and highlighting `focus_id` when given.
    fn open_extensions_page(&mut self, focus_id: Option<&str>) {
        let lit = serde_json::to_string(focus_id.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
        let _ = self.chrome_wv.evaluate_script(&format!(
            "window.__focusExtension && window.__focusExtension({lit});"
        ));
        self.open_settings_section("extensions");
    }

    /// WebView2 profile the flyout must run in so it sees the extensions loaded for the active tab.
    fn ext_profile_name(&self) -> String {
        self.active_tab()
            .and_then(|t| self.tab_profile_name(t))
            .unwrap_or_else(|| {
                self.profile_by_id(&self.session.active_profile_id)
                    .webview_profile_name()
            })
    }

    fn ext_flyout_rect(&self) -> Rect {
        let scale = self.main_window.scale_factor();
        let win = self.main_window.inner_size().to_logical::<f64>(scale);
        let (ax, ay, aw, ah) = self.ext_flyout_anchor;
        let (w0, h0) = self.ext_flyout_size;
        let w = w0.min((win.width - 16.0).max(200.0));
        let y = (ay + ah + 6.0).min((win.height - 140.0).max(0.0));
        let h = h0.min((win.height - y - 8.0).max(120.0));
        // Hang from the button's right edge when it sits in the right half of the window.
        let x = if ax + aw * 0.5 > win.width * 0.5 { ax + aw - w } else { ax };
        let x = x.clamp(8.0, (win.width - w - 8.0).max(8.0));
        Self::make_rect(x, y, w, h)
    }

    fn ext_menu_html(&self) -> String {
        let data = serde_json::to_string(&self.ext_ui)
            .unwrap_or_else(|_| "[]".into())
            .replace("</", "<\\/")
            .replace("<!--", "<\\!--");
        ui::EXT_MENU_HTML.replace("__EXT_DATA__", &data)
    }

    /// Opens the flyout: the extension list (`popup == None`) or one extension's popup page
    /// (`popup == Some((item_id, url))`).
    fn open_ext_flyout(&mut self, anchor: (f64, f64, f64, f64), popup: Option<(String, String)>) {
        self.ext_flyout_wv = None;
        self.ext_flyout_anchor = anchor;
        let proxy_nw = self.proxy.clone();
        let sid = self.active_space_id();
        let mut builder = WebViewBuilder::new()
            .with_environment(self.env.clone())
            .with_theme(self.wry_theme())
            .with_default_context_menus(false)
            .with_browser_accelerator_keys(false)
            .with_new_window_req_handler(move |u, _| {
                // e.g. a popup's "settings" button calling chrome.runtime.openOptionsPage()
                let _ = proxy_nw.send_event(EngineEvent::OpenLinkInTab {
                    url: u,
                    space_id: sid.clone(),
                    background: false,
                });
                NewWindowResponse::Deny
            });
        match &popup {
            Some((item_id, url)) => {
                self.ext_flyout_size = (400.0, 580.0);
                self.ext_flyout_kind = Some(item_id.clone());
                builder = builder
                    .with_profile_name(self.ext_profile_name())
                    .with_url(url.as_str());
            }
            None => {
                let rows = self.ext_ui.len() as f64;
                self.ext_flyout_size = (320.0, (96.0 + 46.0 * rows).clamp(150.0, 460.0));
                self.ext_flyout_kind = Some("menu".into());
                let proxy_ipc = self.proxy.clone();
                builder = builder.with_html(self.ext_menu_html()).with_ipc_handler(move |req| {
                    let _ = proxy_ipc.send_event(EngineEvent::ExtFlyoutIpc {
                        raw: req.body().clone(),
                    });
                });
            }
        }
        match builder
            .with_bounds(self.ext_flyout_rect())
            .build_as_child(&self.main_window)
        {
            Ok(wv) => {
                attach_accelerator_hook(&wv, self.proxy.clone());
                let _ = wv.focus();
                self.ext_flyout_wv = Some(wv);
            }
            Err(e) => {
                self.ext_flyout_kind = None;
                self.show_toast(&format!("Could not open the extension panel: {e}"));
            }
        }
        self.layout_webviews();
        self.push_chrome_state();
    }

    fn close_ext_flyout(&mut self) {
        let had_wv = self.ext_flyout_wv.take().is_some();
        let had_kind = self.ext_flyout_kind.take().is_some();
        if had_wv || had_kind {
            self.push_chrome_state();
            if let Some(aid) = self.active_tab_id() {
                if let Some(wv) = self.tab_wvs.get(&aid) {
                    let _ = wv.focus();
                }
            }
        }
    }

    /// Native ID and manifest pages of an enabled extension that WebView2 has loaded.
    fn ext_targets(&self, item_id: &str) -> Option<(String, crate::crx::ExtActionInfo)> {
        let e = self.extensions.iter().find(|e| e.id == item_id)?;
        if !e.enabled || e.native_id.is_empty() {
            return None;
        }
        Some((
            e.native_id.clone(),
            crate::crx::read_action_info(Path::new(&e.dir_path)),
        ))
    }

    fn open_ext_popup(&mut self, item_id: &str) {
        let Some((native_id, info)) = self.ext_targets(item_id) else {
            self.show_toast("That extension isn't active yet - open a web page first");
            return;
        };
        match info.popup {
            Some(page) => {
                let url = crate::crx::extension_page_url(&native_id, &page);
                self.open_ext_flyout(self.ext_flyout_anchor, Some((item_id.to_string(), url)));
            }
            None => self.open_ext_page_in_tab(item_id, false),
        }
    }

    /// Opens an extension's options page (`options == true`) or popup page in a normal tab.
    fn open_ext_page_in_tab(&mut self, item_id: &str, options: bool) {
        let Some((native_id, info)) = self.ext_targets(item_id) else {
            self.show_toast("That extension isn't active yet - open a web page first");
            return;
        };
        let page = if options { info.options } else { info.popup };
        match page {
            Some(page) => {
                let url = crate::crx::extension_page_url(&native_id, &page);
                self.open_new_tab(&url, None, false, true);
            }
            None => self.show_toast(if options {
                "This extension has no options page"
            } else {
                "This extension has no popup"
            }),
        }
    }

    fn handle_ext_flyout_ipc(&mut self, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        let id = msg
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        match msg.get("action").and_then(|v| v.as_str()).unwrap_or("") {
            "popup" => self.open_ext_popup(&id),
            "options" => self.open_ext_page_in_tab(&id, true),
            "manage" => {
                self.close_ext_flyout();
                self.open_extensions_page(None);
            }
            "close" => self.close_ext_flyout(),
            _ => {}
        }
    }

    /// After adding extensions: sync live profiles, or say when they will activate.
    fn activate_new_extensions(&mut self, name_for_toast: &str) {
        self.rebuild_ext_ui();
        if self.has_live_extension_profile() {
            self.resync_all_extensions();
        } else {
            self.ext_synced_profiles.clear();
            self.show_toast(&format!(
                "Added {name_for_toast} - it activates when you open a web page"
            ));
        }
        self.push_overlay_state();
        self.push_chrome_state();
        self.save_all();
    }

    fn sleep_tab(&mut self, tab_id: &str) {
        if self.tab_wvs.remove(tab_id).is_some() {
            if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                t.is_live = false;
                t.sleeping = true;
                t.loading = false;
                t.playing_audio = false;
            }
            self.push_chrome_state();
        }
    }

    fn reveal_window_once(&mut self) {
        if !self.window_revealed {
            self.window_revealed = true;
            self.main_window.set_visible(true);
            let _ = self.main_window.set_focus();
        }
    }

    fn trim_ram_if_idle(&mut self, force: bool) {
        if self.fullscreen || !self.prefs.low_memory_mode {
            return;
        }
        let now = Utc::now().timestamp();
        if !force && now - self.last_ram_trim_ts < 20 {
            return;
        }
        self.last_ram_trim_ts = now;
        let _ = trim_process_tree_working_set(&self.chrome_wv);
    }

    fn enforce_live_tab_cap(&mut self) {
        const MAX_LIVE_TABS: usize = 3;
        if !self.prefs.low_memory_mode || self.tab_wvs.len() < MAX_LIVE_TABS {
            return;
        }
        let active_id = self.active_tab_id();
        let space_id = self.active_space_id();
        let split_partner = active_id.as_ref().and_then(|aid| {
            self.session.splits.iter().find_map(|s| {
                if &s.left_id == aid {
                    Some(s.right_id.clone())
                } else if &s.right_id == aid {
                    Some(s.left_id.clone())
                } else {
                    None
                }
            })
        });
        let candidate = self
            .session
            .tabs
            .iter()
            .filter(|t| {
                self.tab_wvs.contains_key(&t.id)
                    && active_id.as_deref() != Some(t.id.as_str())
                    && split_partner.as_deref() != Some(t.id.as_str())
                    && !t.playing_audio
                    && !t.has_dirty_input
                    && !t.awake_pinned
                    && !(t.pinned && t.space_id == space_id)
                    && !t
                        .host()
                        .map(|h| self.prefs.awake_sites.contains(&h))
                        .unwrap_or(false)
            })
            .min_by_key(|t| t.last_touched)
            .map(|t| t.id.clone());
        if let Some(victim) = candidate {
            self.sleep_tab(&victim);
        }
    }

    fn internal_tab_title(url: &str) -> &'static str {
        if url.starts_with("sift://welcome") {
            "Welcome to Sift"
        } else if url.starts_with("sift://settings") {
            "Settings"
        } else if url.starts_with("sift://bookmarks") {
            "Bookmarks"
        } else if url.starts_with("sift://history") {
            "History"
        } else if url.starts_with("sift://downloads") {
            "Downloads"
        } else if url.starts_with("sift://archive") {
            "Archive"
        } else {
            "New Tab"
        }
    }

    fn open_internal_tab(&mut self, url: &str) {
        self.close_overlay();
        let base = url.split('?').next().unwrap_or(url);
        let sid = self.active_space_id();
        if let Some(existing_id) = self
            .session
            .tabs
            .iter()
            .find(|t| t.space_id == sid && t.url.split('?').next().unwrap_or(&t.url) == base)
            .map(|t| t.id.clone())
        {
            self.select_tab(&existing_id);
            self.push_chrome_state();
            return;
        }
        if let Some(active) = self.active_tab().cloned() {
            if active.is_blank() && !active.pinned {
                self.navigate_tab(&active.id, base);
                return;
            }
        }
        self.open_new_tab(base, Some(&sid), false, true);
    }

    fn navigate_tab(&mut self, tab_id: &str, raw_url: &str) {
        let routed: String;
        let raw_url = match self.route_special_url(raw_url) {
            UrlRoute::Handled => return,
            UrlRoute::Rewrite(u) => {
                routed = u;
                routed.as_str()
            }
            UrlRoute::Pass => raw_url,
        };
        self.close_ext_flyout();
        let cleaned = if raw_url.starts_with("sift://") {
            raw_url.to_string()
        } else if self.prefs.removes_click_ids {
            strip_click_ids(raw_url)
        } else {
            raw_url.to_string()
        };
        let is_internal = cleaned.starts_with("sift://");
        let is_non_web = cleaned.is_empty() || is_internal;
        let was_non_web = self
            .session
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.is_blank() || t.is_internal())
            .unwrap_or(true);
        if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tab_id) {
            t.url = cleaned.clone();
            t.loading = !is_non_web;
            t.progress = if is_non_web { 1.0 } else { 0.25 };
            t.sleeping = false;
            t.reader_mode = false;
            if cleaned.is_empty() {
                t.title = "New Tab".into();
            } else if is_internal {
                t.title = Self::internal_tab_title(&cleaned).to_string();
            } else if t.title.is_empty() || t.title == "New Tab" {
                t.title = display_host_or_url(&cleaned);
            }
        }
        if is_non_web {
            self.tab_wvs.remove(tab_id);
        } else if was_non_web {
            self.ensure_tab_webview(tab_id);
        } else if let Some(wv) = self.tab_wvs.get(tab_id) {
            let _ = wv.load_url(&cleaned);
        } else {
            self.ensure_tab_webview(tab_id);
        }
        self.layout_webviews();
        self.push_chrome_state();
        self.save_all();
    }

    fn open_new_tab(
        &mut self,
        url: &str,
        space_id: Option<&str>,
        private: bool,
        select: bool,
    ) -> String {
        let routed: String;
        let url = match self.route_special_url(url) {
            UrlRoute::Handled => return self.active_tab_id().unwrap_or_default(),
            UrlRoute::Rewrite(u) => {
                routed = u;
                routed.as_str()
            }
            UrlRoute::Pass => url,
        };
        self.close_ext_flyout();
        let sid = space_id
            .map(ToString::to_string)
            .unwrap_or_else(|| self.active_space_id());

        if url.is_empty() && !private && !self.prefs.new_tab_every_time {
            let active_id = self.active_tab_id();
            if let Some(existing) = self
                .session
                .tabs
                .iter()
                .find(|t| {
                    t.space_id == sid
                        && t.is_blank()
                        && !t.pinned
                        && active_id.as_deref() != Some(t.id.as_str())
                })
                .map(|t| t.id.clone())
            {
                if select {
                    self.select_tab(&existing);
                }
                return existing;
            }
        }

        let mut tab = Tab::new(&sid, url, private || self.prefs.new_tabs_are_private);
        if tab.is_internal() {
            tab.title = Self::internal_tab_title(url).to_string();
        }
        tab.zoom = self.prefs.page_zoom;
        let tid = tab.id.clone();

        let insert_idx = match self.prefs.new_tab_place {
            NewTabPlace::Next => self
                .active_tab_id()
                .and_then(|aid| self.session.tabs.iter().position(|t| t.id == aid))
                .map(|p| p + 1)
                .unwrap_or(self.session.tabs.len()),
            NewTabPlace::End => self.session.tabs.len(),
        };
        self.session.tabs.insert(insert_idx, tab);

        if select {
            self.select_tab(&tid);
        } else if !self.prefs.lazy_tabs && !url.is_empty() && !url.starts_with("sift://") {
            self.ensure_tab_webview(&tid);
        }
        self.push_chrome_state();
        self.save_all();
        tid
    }

    fn select_tab(&mut self, tab_id: &str) {
        self.close_ext_flyout();
        self.end_shortcut_capture();
        if let Some(prev_aid) = self.active_tab_id() {
            if prev_aid != tab_id {
                let prev_playing = self
                    .session
                    .tabs
                    .iter()
                    .find(|t| t.id == prev_aid)
                    .map(|t| t.playing_audio)
                    .unwrap_or(false);
                if let Some(prev_wv) = self.tab_wvs.get(&prev_aid) {
                    if self.prefs.floating_video_on_leave && prev_playing {
                        let _ = prev_wv.evaluate_script(
                            "window.__siftEnterPiPIfPlaying && window.__siftEnterPiPIfPlaying();",
                        );
                    }
                    capture_preview_async(
                        prev_wv,
                        self.proxy.clone(),
                        PreviewPurpose::TabThumbnail(prev_aid),
                    );
                }
            }
        }
        if let Some(tab) = self.session.tabs.iter().find(|t| t.id == tab_id).cloned() {
            self.session.active_space_id = tab.space_id.clone();
            self.session
                .active_tab_by_space
                .insert(tab.space_id, tab.id.clone());
            self.touch_tab_mru(tab_id);
            if self.prefs.floating_video_on_leave {
                if let Some(wv) = self.tab_wvs.get(tab_id) {
                    let _ = wv.evaluate_script(
                        "window.__siftExitPiPIfActive && window.__siftExitPiPIfActive();",
                    );
                }
            }
            self.site_strip_open = false;
            self.close_peek();
            self.layout_webviews();
            self.push_chrome_state();
        }
    }

    fn close_tab(&mut self, tab_id: &str) {
        let Some(pos) = self.session.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let tab = self.session.tabs[pos].clone();
        if !tab.private && !tab.is_blank() {
            self.closed_tabs.push(ClosedTab {
                url: tab.url.clone(),
                title: tab.display_title(),
                space_id: tab.space_id.clone(),
                pinned: tab.pinned,
                pin_listed: tab.pin_listed,
                home_url: tab.home_url.clone(),
            });
            if self.closed_tabs.len() > 30 {
                self.closed_tabs.remove(0);
            }
        }
        self.tab_wvs.remove(tab_id);
        self.session
            .splits
            .retain(|s| s.left_id != tab_id && s.right_id != tab_id);
        self.session.tabs.remove(pos);
        self.recent_tab_ids.retain(|id| id != tab_id);

        let sid = tab.space_id;
        let remaining: Vec<String> = self
            .session
            .tabs
            .iter()
            .filter(|t| t.space_id == sid)
            .map(|t| t.id.clone())
            .collect();

        if remaining.is_empty() {
            if self.prefs.keep_window_after_last {
                let fresh = Tab::new(&sid, "", false);
                let fid = fresh.id.clone();
                self.session.tabs.push(fresh);
                self.session.active_tab_by_space.insert(sid, fid);
            }
        } else if self.active_tab_id().as_deref() == Some(tab_id) {
            let next_id = if self.prefs.close_goes_back {
                self.recent_tab_ids
                    .iter()
                    .find(|id| remaining.contains(id))
                    .cloned()
            } else {
                None
            }
            .unwrap_or_else(|| remaining[pos.min(remaining.len() - 1)].clone());
            self.session.active_tab_by_space.insert(sid, next_id);
        }

        self.layout_webviews();
        self.push_chrome_state();
        self.save_all();
    }

    fn reopen_closed_tab(&mut self) {
        let Some(closed) = self.closed_tabs.pop() else {
            return;
        };
        let tid = self.open_new_tab(&closed.url, Some(&closed.space_id), false, true);
        if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tid) {
            t.pinned = closed.pinned;
            t.pin_listed = closed.pin_listed;
            t.home_url = closed.home_url;
        }
        self.push_chrome_state();
    }

    fn toggle_split_with(&mut self, target_id: &str) {
        let Some(aid) = self.active_tab_id() else { return };
        if aid == target_id {
            return;
        }
        let sid = self.active_space_id();
        if let Some(idx) = self
            .session
            .splits
            .iter()
            .position(|s| s.space_id == sid && (s.left_id == aid || s.right_id == aid))
        {
            self.session.splits.remove(idx);
        } else {
            self.session.splits.push(SplitPair {
                id: Uuid::new_v4().to_string(),
                space_id: sid,
                left_id: aid,
                right_id: target_id.to_string(),
                ratio: 0.5,
            });
        }
        self.layout_webviews();
        self.push_chrome_state();
        self.save_all();
    }

    fn split_current_with_url(&mut self, url: &str) {
        let right_id = self.open_new_tab(url, None, false, false);
        self.toggle_split_with(&right_id);
    }

    fn open_peek(&mut self, url: &str) {
        self.close_peek();
        if !self.prefs.peeks_links {
            self.open_new_tab(url, None, false, true);
            return;
        }
        self.peek_url = Some(url.to_string());
        if let Some(aid) = self.active_tab_id() {
            self.peek_backdrop_snap = self
                .session
                .tabs
                .iter()
                .find(|t| t.id == aid)
                .and_then(|t| t.preview_data.clone());
            if self.tab_wvs.contains_key(&aid) {
                let seq = self.next_preview_seq(PendingPreview::PeekBackdrop);
                if let Some(wv) = self.tab_wvs.get(&aid) {
                    capture_preview_async(
                        wv,
                        self.proxy.clone(),
                        PreviewPurpose::OverlayBackdrop(seq),
                    );
                }
            }
        }
        if let Some(snap) = &self.peek_backdrop_snap {
            let lit = serde_json::to_string(snap).unwrap_or_else(|_| "\"\"".into());
            let _ = self
                .chrome_wv
                .evaluate_script(&format!("window.__setPeekBackdrop && window.__setPeekBackdrop({lit});"));
        }

        let (cx, cy, cw, ch) = self.card_logical_rect();
        let pw = (cw * 0.82).max(240.0);
        let px = cx + (cw - pw) * 0.5;
        let py = cy + 14.0 + 36.0;
        let ph = (ch - 72.0).max(180.0);
        let proxy_nw = self.proxy.clone();
        let sid = self.active_space_id();
        if let Ok(pwv) = WebViewBuilder::new()
            .with_environment(self.env.clone())
            .with_bounds(Self::make_rect(px, py, pw, ph))
            .with_theme(self.wry_theme())
            .with_default_context_menus(false)
            .with_browser_accelerator_keys(false)
            .with_url(url)
            .with_new_window_req_handler(move |u, _| {
                let _ = proxy_nw.send_event(EngineEvent::OpenLinkInTab {
                    url: u,
                    space_id: sid.clone(),
                    background: false,
                });
                NewWindowResponse::Deny
            })
            .build_as_child(&self.main_window)
        {
            attach_accelerator_hook(&pwv, self.proxy.clone());
            self.peek_wv = Some(pwv);
        }
        self.layout_webviews();
        self.push_chrome_state();
    }

    fn close_peek(&mut self) {
        if self.peek_wv.is_some() || self.peek_url.is_some() {
            self.peek_wv = None;
            self.peek_url = None;
            self.peek_backdrop_snap = None;
            let _ = self
                .chrome_wv
                .evaluate_script("window.__setPeekBackdrop && window.__setPeekBackdrop(null);");
            self.layout_webviews();
            self.push_chrome_state();
        }
    }

    fn open_overlay(&mut self, mode: &str, initial_text: &str, force_new_tab: bool) {
        self.open_overlay_with_target(mode, initial_text, force_new_tab, None);
    }

    fn open_overlay_with_target(
        &mut self,
        mode: &str,
        initial_text: &str,
        force_new_tab: bool,
        target_tab_id: Option<String>,
    ) {
        self.close_ext_flyout();
        if self.overlay_mode.is_none() && !self.page_ctx_open {
            self.snap_painted = false;
        }
        self.page_ctx_open = false;
        self.overlay_mode = Some(mode.to_string());
        self.overlay_initial_text = initial_text.to_string();
        self.overlay_force_new_tab = force_new_tab;
        self.overlay_target_tab_id = target_tab_id;
        self.overlay_backdrop_snap = self.active_tab().and_then(|t| t.preview_data.clone());

        let seq = self.next_preview_seq(PendingPreview::OverlayBackdrop);
        self.overlay_seq = seq;
        if let Some(aid) = self.active_tab_id() {
            if let Some(wv) = self.tab_wvs.get(&aid) {
                capture_preview_async(wv, self.proxy.clone(), PreviewPurpose::OverlayBackdrop(seq));
            }
        }

        self.layout_webviews();
        self.push_overlay_state();
        let _ = self.chrome_wv.focus();
    }

    fn close_overlay(&mut self) {
        if self.overlay_mode.is_none() {
            return;
        }
        self.overlay_mode = None;
        self.overlay_target_tab_id = None;
        self.overlay_backdrop_snap = None;
        // Show the page again first; chrome keeps the snapshot up briefly so there is no gap.
        self.layout_webviews();
        self.push_overlay_state();
        if let Some(pwv) = &self.peek_wv {
            let _ = pwv.focus();
            return;
        }
        if let Some(aid) = self.active_tab_id() {
            if let Some(wv) = self.tab_wvs.get(&aid) {
                let _ = wv.focus();
                return;
            }
        }
        let _ = self.chrome_wv.focus();
    }

    fn build_workspace_extras(&self) -> Value {
        let total_mem: f64 = self.session.tabs.iter().filter_map(|t| t.memory_mb).sum();
        let safe_creds: Vec<Value> = self
            .credentials
            .iter()
            .map(|c| json!({ "id": c.id, "host": c.host, "username": c.username }))
            .collect();
        let safe_cards: Vec<Value> = self
            .cards
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "label": c.label,
                    "holder": c.holder,
                    "last4": c.last4,
                    "exp_month": c.exp_month,
                    "exp_year": c.exp_year,
                    "network": c.network,
                })
            })
            .collect();
        json!({
            "history": self.history,
            "archivedTabs": self.session.archived_tabs,
            "credentials": safe_creds,
            "contact": self.contact,
            "cards": safe_cards,
            "extensions": self.extensions,
            "profiles": self.session.profiles,
            "activeProfileId": self.active_profile_id(),
            "browserSources": self.browser_sources,
            "isDefaultBrowser": store::is_default_browser(),
            "gpuRestartNeeded": self.gpu_restart_needed,
            "totalMemoryMb": total_mem,
            "dataDir": store::data_dir().to_string_lossy(),
        })
    }

    fn push_chrome_state(&self) {
        let internal = if self.active_tab().is_some_and(|t| t.is_internal()) {
            Some(self.build_workspace_extras())
        } else {
            None
        };
        let payload = json!({
            "effectiveDark": self.effective_dark(),
            "fullscreen": self.fullscreen,
            "prefs": self.prefs,
            "spaces": self.session.spaces,
            "activeSpaceId": self.active_space_id(),
            "tabs": self.session.tabs,
            "activeTabId": self.active_tab_id(),
            "pinFolders": self.session.pin_folders,
            "tabGroups": self.session.tab_groups,
            "splits": self.session.splits,
            "bookmarks": self.bookmarks,
            "downloads": self.downloads,
            "homeTiles": self.session.home_tiles,
            "findOpen": self.find_open,
            "findCount": self.find_count,
            "peekUrl": self.peek_url,
            "siteStripOpen": self.site_strip_open,
            "morphOmniOpen": self.morph_omni_open,
            "morphOmniForceNewTab": self.overlay_force_new_tab,
            "morphOmniInitialText": self.overlay_initial_text,
            "internal": internal,
            "extUi": self.ext_ui,
            "shortcuts": crate::shortcuts::describe(&self.prefs.shortcuts),
            "shortcutCapture": self.shortcut_capture,
            "portable": store::is_portable(),
            "extMenuOpen": self.ext_flyout_kind.as_deref() == Some("menu"),
        });
        let _ = self
            .chrome_wv
            .evaluate_script(&format!("window.__setState && window.__setState({payload});"));
        if self.overlay_mode.is_some() {
            self.push_overlay_state();
        }
    }

    fn push_overlay_state(&self) {
        let active = self.active_tab();
        let host = active.and_then(|t| t.host());
        let hidden_rules = host
            .as_deref()
            .and_then(|h| self.hidden.get(h))
            .cloned()
            .unwrap_or_default();
        let site_css = host
            .as_deref()
            .and_then(|h| self.site_styles.get(h))
            .cloned()
            .unwrap_or_default();

        let space_id = self.active_space_id();
        let mut switcher_tabs: Vec<Value> = self
            .recent_tab_ids
            .iter()
            .filter_map(|id| self.session.tabs.iter().find(|t| &t.id == id && t.space_id == space_id))
            .map(|t| {
                json!({
                    "id": t.id,
                    "title": t.display_title(),
                    "url": t.url,
                    "pinned": t.pinned,
                    "preview": t.preview_data,
                })
            })
            .collect();
        for t in &self.session.tabs {
            if t.space_id == space_id
                && !switcher_tabs
                    .iter()
                    .any(|x| x.get("id").and_then(|v| v.as_str()) == Some(&t.id))
            {
                switcher_tabs.push(json!({
                    "id": t.id,
                    "title": t.display_title(),
                    "url": t.url,
                    "pinned": t.pinned,
                    "preview": t.preview_data,
                }));
            }
        }
        if self.prefs.switcher_leaves_out_pins {
            switcher_tabs.retain(|t| t.get("pinned").and_then(|v| v.as_bool()) != Some(true));
        }

        let total_mem: f64 = self.session.tabs.iter().filter_map(|t| t.memory_mb).sum();
        let safe_creds: Vec<Value> = self
            .credentials
            .iter()
            .map(|c| json!({ "id": c.id, "host": c.host, "username": c.username }))
            .collect();
        let safe_cards: Vec<Value> = self
            .cards
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "label": c.label,
                    "holder": c.holder,
                    "last4": c.last4,
                    "exp_month": c.exp_month,
                    "exp_year": c.exp_year,
                    "network": c.network,
                })
            })
            .collect();

        let payload = json!({
            "mode": self.overlay_mode,
            "initialText": self.overlay_initial_text,
            "forceNewTab": self.overlay_force_new_tab,
            "targetTabId": self.overlay_target_tab_id,
            "backdropSnap": self.overlay_backdrop_snap,
            "effectiveDark": self.effective_dark(),
            "prefs": self.prefs,
            "profiles": self.session.profiles,
            "activeProfileId": self.active_profile_id(),
            "spaces": self.session.spaces,
            "activeSpaceId": space_id,
            "activeTab": active,
            "currentHost": host,
            "hiddenRules": hidden_rules,
            "currentSiteCss": site_css,
            "bookmarks": self.bookmarks,
            "history": self.history,
            "downloads": self.downloads,
            "archivedTabs": self.session.archived_tabs,
            "switcherTabs": switcher_tabs,
            "credentials": safe_creds,
            "contact": self.contact,
            "cards": safe_cards,
            "extensions": self.extensions,
            "browserSources": self.browser_sources,
            "lastImportSummary": self.last_import_summary,
            "arcReport": self.arc_report,
            "isDefaultBrowser": store::is_default_browser(),
            "gpuRestartNeeded": self.gpu_restart_needed,
            "totalMemoryMb": total_mem,
            "dataDir": store::data_dir().to_string_lossy(),
        });
        let _ = self
            .chrome_wv
            .evaluate_script(&format!("window.__setOverlay && window.__setOverlay({payload});"));
    }

    fn show_toast(&self, msg: &str) {
        let lit = serde_json::to_string(msg).unwrap_or_else(|_| "\"\"".into());
        let _ = self
            .chrome_wv
            .evaluate_script(&format!("window.__showToast && window.__showToast({lit});"));
    }

    fn capture_active_png(&mut self) {
        if let Some(tab) = self.active_tab().cloned() {
            if let Some(wv) = self.tab_wvs.get(&tab.id) {
                capture_preview_async(
                    wv,
                    self.proxy.clone(),
                    PreviewPurpose::SaveCapture {
                        title: tab.display_title(),
                    },
                );
                return;
            }
        }
        self.show_toast("Open a page first to capture PNG");
    }

    fn translate_active_page(&mut self) {
        if let Some(tab) = self.active_tab().cloned() {
            if !tab.is_blank() && tab.url.starts_with("http") {
                let tl = if self.prefs.translate_lang.is_empty() {
                    "en"
                } else {
                    self.prefs.translate_lang.as_str()
                };
                let encoded: String =
                    url::form_urlencoded::byte_serialize(tab.url.as_bytes()).collect();
                let tl_enc: String = url::form_urlencoded::byte_serialize(tl.as_bytes()).collect();
                let tr = format!(
                    "https://translate.google.com/translate?sl=auto&tl={tl_enc}&u={encoded}"
                );
                self.navigate_tab(&tab.id, &tr);
            }
        }
    }

    fn handle_vk_accelerator(&mut self, vk: u16, ctrl: bool, shift: bool, alt: bool) {
        if vk == 0x1B && !ctrl && !shift && !alt {
            self.handle_escape();
            return;
        }
        if self.shortcut_capture.is_some() {
            self.handle_shortcut_capture(vk, ctrl, shift, alt);
            return;
        }
        match crate::shortcuts::lookup(vk, ctrl, shift, alt) {
            crate::shortcuts::Lookup::Command { key, shift: s, alt: a } => {
                self.handle_shortcut(key, s, a);
                return;
            }
            crate::shortcuts::Lookup::Released => return,
            crate::shortcuts::Lookup::None => {}
        }
        if vk == 0x7A && !ctrl && !shift && !alt {
            self.handle_shortcut("fullscreen", false, false);
            return;
        }
        if vk == 0x74 && !alt {
            self.handle_shortcut("r", false, false);
            return;
        }
        if alt && !ctrl && !shift {
            if vk == 0x25 {
                self.handle_shortcut("[", false, false);
            } else if vk == 0x27 {
                self.handle_shortcut("]", false, false);
            }
            return;
        }
        if ctrl && !alt {
            match vk {
                0x09 => self.handle_shortcut("ctrl_tab", shift, false),
                0x31..=0x39 if !shift => {
                    let s = char::from(vk as u8).to_string();
                    self.handle_shortcut(&s, false, false);
                }
                0x30 | 0x60 => self.handle_shortcut("0", false, false),
                0xBB | 0x6B => self.handle_shortcut("=", false, false),
                0xBD | 0x6D => self.handle_shortcut("-", false, false),
                0xBC => self.handle_shortcut(",", false, false),
                0xDB => self.handle_shortcut("[", false, false),
                0xDD => self.handle_shortcut("]", false, false),
                0xBF => {
                    self.open_internal_tab("sift://settings");
                }
                0x41..=0x5A => {
                    let k = char::from((vk as u8) + 32).to_string();
                    self.handle_shortcut(&k, shift, false);
                }
                _ => {}
            }
        }
    }

    /// Gives keyboard focus back to whatever should have it after the window is re-activated.
    fn refocus_page(&mut self) {
        if self.ext_flyout_kind.is_some() {
            return;
        }
        let chrome_owns = self.overlay_mode.is_some()
            || self.page_ctx_open
            || self.morph_omni_open
            || self.find_open;
        if chrome_owns {
            let _ = self.chrome_wv.focus();
            return;
        }
        if let Some(pwv) = &self.peek_wv {
            let _ = pwv.focus();
            return;
        }
        if let Some(aid) = self.active_tab_id() {
            if let Some(wv) = self.tab_wvs.get(&aid) {
                // MoveFocus(PROGRAMMATIC) restores the element that had focus in the page.
                let _ = wv.focus();
                return;
            }
        }
        let _ = self.chrome_wv.focus();
    }

    fn handle_shortcut_capture(&mut self, vk: u16, ctrl: bool, shift: bool, alt: bool) {
        let Some(id) = self.shortcut_capture.clone() else { return };
        if vk == 0x1B && !ctrl && !shift && !alt {
            self.end_shortcut_capture();
            return;
        }
        if (vk == 0x08 || vk == 0x2E) && !ctrl && !shift && !alt {
            self.prefs.shortcuts.insert(id, String::new());
            self.finish_shortcut_change();
            return;
        }
        if crate::shortcuts::is_modifier_vk(vk) {
            return;
        }
        let combo = crate::shortcuts::Combo { vk, ctrl, shift, alt };
        if let Err(why) = crate::shortcuts::check_binding(combo) {
            self.show_toast(why);
            return;
        }
        if let Some(other) = crate::shortcuts::conflict(combo, &id, &self.prefs.shortcuts) {
            let msg = format!(
                "{} is already used by \"{}\"",
                crate::shortcuts::format_combo(combo),
                other
            );
            self.show_toast(&msg);
            return;
        }
        let text = crate::shortcuts::format_combo(combo);
        let is_default = crate::shortcuts::command(&id)
            .map(|c| c.defaults.len() == 1 && c.defaults[0] == text)
            .unwrap_or(false);
        if is_default {
            self.prefs.shortcuts.remove(&id);
        } else {
            self.prefs.shortcuts.insert(id, text);
        }
        self.finish_shortcut_change();
    }

    fn end_shortcut_capture(&mut self) {
        if self.shortcut_capture.take().is_some() {
            crate::shortcuts::set_capturing(false);
            self.push_chrome_state();
        }
    }

    fn finish_shortcut_change(&mut self) {
        self.shortcut_capture = None;
        crate::shortcuts::set_capturing(false);
        crate::shortcuts::rebuild(&self.prefs.shortcuts);
        self.save_all();
        self.push_chrome_state();
    }

    fn handle_escape(&mut self) {
        // The element picker lives in the page; stop it even when the page lacks keyboard focus.
        if let Some(aid) = self.active_tab_id() {
            if let Some(wv) = self.tab_wvs.get(&aid) {
                let _ = wv.evaluate_script(
                    "if (window.__officeVeil && window.__officeVeil.isLive()) window.__officeVeil.off();",
                );
            }
        }
        if self.ext_flyout_wv.is_some() {
            self.close_ext_flyout();
            return;
        }
        if self.page_ctx_open {
            self.page_ctx_open = false;
            let _ = self.chrome_wv.evaluate_script("window.hideCtx && window.hideCtx();");
            self.layout_webviews();
            return;
        }
        if self.morph_omni_open {
            self.close_morph_omni();
            return;
        }
        if self.site_strip_open {
            self.site_strip_open = false;
            self.layout_webviews();
            self.push_chrome_state();
            return;
        }
        if self.overlay_mode.is_some() {
            self.close_overlay();
            return;
        }
        if self.peek_wv.is_some() {
            self.close_peek();
            return;
        }
        if self.find_open {
            self.close_find();
            return;
        }
        if self.prefs.escape_stops {
            if let Some(t) = self.active_tab() {
                if t.loading {
                    if let Some(wv) = self.tab_wvs.get(&t.id) {
                        stop_loading(wv);
                    }
                }
            }
        }
    }

    fn close_find(&mut self) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        self.find_count = 0;
        if let Some(aid) = self.active_tab_id() {
            if let Some(wv) = self.tab_wvs.get(&aid) {
                let _ = wv.evaluate_script("window.__siftFind && window.__siftFind('', false);");
                let _ = wv.focus();
            }
        }
        self.layout_webviews();
        self.push_chrome_state();
    }

    fn open_morph_omni(&mut self, initial_text: &str, force_new_tab: bool) {
        if self.active_tab().is_some_and(|t| t.is_blank()) {
            self.morph_omni_open = false;
            self.morph_snap_ready = false;
            self.push_chrome_state();
            let _ = self
                .chrome_wv
                .evaluate_script("const hi=document.getElementById('home-input');if(hi){hi.focus();}");
            let _ = self.chrome_wv.focus();
            return;
        }
        self.morph_omni_open = true;
        self.morph_snap_ready = false;
        self.overlay_force_new_tab = force_new_tab;
        self.overlay_initial_text = initial_text.to_string();
        if let Some(aid) = self.active_tab_id() {
            let is_web = self
                .session
                .tabs
                .iter()
                .find(|t| t.id == aid)
                .is_some_and(|t| !t.is_blank() && !t.is_internal());
            if is_web {
                if let Some(snap) = self
                    .session
                    .tabs
                    .iter()
                    .find(|t| t.id == aid)
                    .and_then(|t| t.preview_data.clone())
                {
                    let lit = serde_json::to_string(&snap).unwrap_or_else(|_| "\"\"".into());
                    let _ = self
                        .chrome_wv
                        .evaluate_script(&format!("window.__setPeekBackdrop && window.__setPeekBackdrop({lit});"));
                    self.morph_snap_ready = true;
                }
                if self.tab_wvs.contains_key(&aid) {
                    let seq = self.next_preview_seq(PendingPreview::MorphBackdrop);
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        capture_preview_async(
                            wv,
                            self.proxy.clone(),
                            PreviewPurpose::OverlayBackdrop(seq),
                        );
                    }
                }
            }
        }
        self.layout_webviews();
        self.push_chrome_state();
        let _ = self.chrome_wv.focus();
    }

    fn close_morph_omni(&mut self) {
        if self.morph_omni_open {
            self.morph_omni_open = false;
            self.morph_snap_ready = false;
            if self.peek_wv.is_none() && !self.page_ctx_open {
                let _ = self
                    .chrome_wv
                    .evaluate_script("window.__setPeekBackdrop && window.__setPeekBackdrop(null);");
            }
            self.layout_webviews();
            self.push_chrome_state();
        }
    }

    fn handle_shortcut(&mut self, key: &str, shift: bool, alt: bool) {
        match (key, shift, alt) {
            ("fullscreen", _, _) => {
                self.fullscreen = !self.fullscreen;
                self.main_window.set_fullscreen(if self.fullscreen {
                    Some(tao::window::Fullscreen::Borderless(None))
                } else {
                    None
                });
                self.layout_webviews();
                self.push_chrome_state();
            }
            ("l", false, false) => {
                let url = self.active_tab().map(|t| t.url.clone()).unwrap_or_default();
                self.open_morph_omni(&url, false);
            }
            ("k", false, false) => self.open_morph_omni("", false),
            ("t", false, false) => {
                if self.prefs.floating_new_tab
                    && !self.active_tab().map(|t| t.is_blank()).unwrap_or(false)
                {
                    self.open_morph_omni("", true);
                } else {
                    self.open_new_tab("", None, false, true);
                }
            }
            ("t", true, false) => self.reopen_closed_tab(),
            ("n", true, false) => {
                self.open_new_tab("", None, true, true);
            }
            ("w", false, false) => {
                if self.overlay_mode.is_some() {
                    self.close_overlay();
                } else if self.peek_wv.is_some() {
                    self.close_peek();
                } else if let Some(aid) = self.active_tab_id() {
                    self.close_tab(&aid);
                }
            }
            ("s", false, false) => self.toggle_sidebar_animated(),
            ("s", true, false) => self.capture_active_png(),
            (",", false, false) => self.open_internal_tab("sift://settings"),
            ("y", false, false) => self.open_internal_tab("sift://history"),
            ("j", true, false) | ("j", false, false) => self.open_internal_tab("sift://downloads"),
            ("o", true, false) => self.open_internal_tab("sift://bookmarks"),
            ("o", false, false) => {
                if let Some(u) = self.peek_url.clone() {
                    self.close_peek();
                    self.open_new_tab(&u, None, false, true);
                }
            }
            ("f", false, false) => {
                self.find_open = !self.find_open;
                if self.find_open {
                    self.layout_webviews();
                    self.push_chrome_state();
                    let _ = self.chrome_wv.focus();
                } else {
                    self.close_find();
                }
            }
            ("b", true, false) | ("d", false, false) => self.bookmark_active_tab(),
            ("b", false, false) => {
                self.prefs.bookmarks_bar = !self.prefs.bookmarks_bar;
                self.layout_webviews();
                self.push_chrome_state();
                self.save_all();
            }
            ("c", true, false) => {
                if let Some(t) = self.active_tab() {
                    let clean = strip_click_ids(&t.url);
                    copy_to_clipboard(&clean);
                    self.show_toast("Copied clean address");
                }
            }
            ("p", true, false) => {
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        let _ = wv.evaluate_script("window.__siftPiPToggle && window.__siftPiPToggle();");
                    }
                }
            }
            ("r", false, false) => {
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        reload(wv);
                    }
                }
            }
            ("r", true, false) => {
                let dark = match self.prefs.reader_look {
                    Look::Light => false,
                    Look::Dark => true,
                    Look::System => self.effective_dark(),
                };
                if let Some(t) = self.active_tab_mut() {
                    t.reader_mode = !t.reader_mode;
                }
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        let _ = wv.evaluate_script(&format!(
                            "window.__siftReaderToggle && window.__siftReaderToggle({dark});"
                        ));
                    }
                }
                self.push_chrome_state();
            }
            ("h", true, false) => {
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        let _ = wv.evaluate_script("window.__officeVeil && window.__officeVeil.on();");
                        // Focus the page so Esc reaches it right away, not only after a first click.
                        let _ = wv.focus();
                        self.show_toast("Click an element to select it, then press Hide element (Esc to stop)");
                    }
                }
            }
            ("u", true, false) => self.open_overlay("hiddenList", "", false),
            ("d", true, false) => {
                if let Some(host) = self.active_tab().and_then(|t| t.host()) {
                    let cur = self.is_dusk_active(Some(&host));
                    self.prefs.dusk_sites.insert(host, !cur);
                    self.save_all();
                    if let Some(aid) = self.active_tab_id() {
                        if let Some(wv) = self.tab_wvs.get(&aid) {
                            reload(wv);
                        }
                    }
                }
            }
            ("d", true, true) => {
                self.prefs.dusk_paused_everywhere = !self.prefs.dusk_paused_everywhere;
                self.show_toast(if self.prefs.dusk_paused_everywhere {
                    "Dusk paused everywhere"
                } else {
                    "Dusk resumed"
                });
                self.save_all();
            }
            ("n", false, true) => self.split_current_with_url(""),
            ("[", false, false) => {
                if let Some(tab) = self.active_tab().cloned() {
                    if !tab.can_go_back && self.prefs.swipe_back_closes_tab {
                        if let Some(opener) = tab.opener_id.clone() {
                            if self.session.tabs.iter().any(|t| t.id == opener) {
                                self.close_tab(&tab.id);
                                self.select_tab(&opener);
                                return;
                            }
                        }
                    }
                    if let Some(wv) = self.tab_wvs.get(&tab.id) {
                        go_back(wv);
                    }
                }
            }
            ("]", false, false) => {
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        go_forward(wv);
                    }
                }
            }
            ("=", false, false) => self.step_zoom(0.1),
            ("-", false, false) => self.step_zoom(-0.1),
            ("0", false, false) => self.set_active_zoom(1.0),
            ("i", true, true) => {}
            ("ctrl_tab", _, _) => {
                // Already open: the page script moves the highlight; re-opening would
                // recapture the backdrop and re-send the whole card on every press.
                if self.overlay_mode.as_deref() != Some("switcher") {
                    self.open_overlay("switcher", "", false);
                } else {
                    // Ctrl+Tab is consumed by the accelerator hook, so chrome never sees it:
                    // pass the step (Shift = backwards) to the switcher UI.
                    let _ = self.chrome_wv.evaluate_script(&format!(
                        "window.__switcherStep && window.__switcherStep({});",
                        shift
                    ));
                }
            }
            (d, false, false)
                if d.len() == 1 && ('1'..='9').contains(&d.chars().next().unwrap()) =>
            {
                let idx = (d.chars().next().unwrap() as usize) - ('1' as usize);
                if self.prefs.uses_spaces && self.prefs.spaces_on_command {
                    if let Some(sp) = self.session.spaces.get(idx).cloned() {
                        self.switch_space(&sp.id);
                    }
                } else {
                    let sid = self.active_space_id();
                    let space_tabs: Vec<String> = self
                        .session
                        .tabs
                        .iter()
                        .filter(|t| t.space_id == sid)
                        .map(|t| t.id.clone())
                        .collect();
                    let target = if idx == 8 {
                        space_tabs.last().cloned()
                    } else {
                        space_tabs.get(idx).cloned()
                    };
                    if let Some(tid) = target {
                        self.select_tab(&tid);
                    }
                }
            }
            _ => {}
        }
    }

    fn step_zoom(&mut self, delta: f64) {
        let cur = self.active_tab().map(|t| t.zoom).unwrap_or(1.0);
        self.set_active_zoom((cur + delta).clamp(0.5, 3.0));
    }

    fn set_active_zoom(&mut self, z: f64) {
        let host = self.active_tab().and_then(|t| t.host());
        if let Some(t) = self.active_tab_mut() {
            t.zoom = z;
            let tid = t.id.clone();
            if let Some(wv) = self.tab_wvs.get(&tid) {
                set_zoom(wv, z);
            }
        }
        if let Some(h) = host {
            if (z - 1.0).abs() < 0.01 {
                self.prefs.site_zooms.remove(&h);
            } else {
                self.prefs.site_zooms.insert(h, z);
            }
        }
        self.push_chrome_state();
        self.save_all();
    }

    fn bookmark_active_tab(&mut self) {
        let Some(tab) = self.active_tab().cloned() else { return };
        if tab.is_blank() || tab.is_internal() {
            return;
        }
        if let Some(pos) = self.bookmarks.iter().position(|b| b.url == tab.url) {
            self.bookmarks.remove(pos);
            self.show_toast("Removed bookmark");
        } else {
            self.bookmarks.insert(
                0,
                Bookmark {
                    id: Uuid::new_v4().to_string(),
                    title: tab.display_title(),
                    url: tab.url,
                    folder: "Bookmarks".into(),
                    created_at: Utc::now(),
                },
            );
            self.show_toast("Bookmarked");
        }
        self.push_chrome_state();
        self.save_all();
    }

    fn switch_space(&mut self, space_id: &str) {
        if !self.session.spaces.iter().any(|s| s.id == space_id) {
            return;
        }
        self.session.active_space_id = space_id.to_string();
        if !self.session.tabs.iter().any(|t| t.space_id == space_id) {
            let fresh = Tab::new(space_id, "", false);
            let fid = fresh.id.clone();
            self.session.tabs.push(fresh);
            self.session
                .active_tab_by_space
                .insert(space_id.to_string(), fid);
        }
        self.close_peek();
        self.layout_webviews();
        self.push_chrome_state();
        self.save_all();
    }

    fn push_suggestions(&self, target: &str, sugs: &[Suggestion]) {
        let json_sugs = serde_json::to_string(sugs).unwrap_or_else(|_| "[]".into());
        let fn_name = if target == "overlay" {
            "__setOverlaySuggestions"
        } else {
            "__setHomeSuggestions"
        };
        let _ = self
            .chrome_wv
            .evaluate_script(&format!("window.{fn_name} && window.{fn_name}({json_sugs});"));
    }

    fn handle_ui_action(&mut self, msg: Value) {
        let action = msg.get("action").and_then(|v| v.as_str()).unwrap_or("");
        match action {
            "chromeReady" => {
                if !self.prefs.welcomed {
                    self.open_internal_tab("sift://welcome");
                }
                self.push_chrome_state();
                self.layout_webviews();
                let proxy_trim = self.proxy.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(1200));
                    let _ = proxy_trim.send_event(EngineEvent::WakeTick);
                });
                for f in &self.session.pin_folders {
                    if let Some(feed) = &f.feed_url {
                        fetch_rss_feed_async(f.id.clone(), feed.clone(), self.proxy.clone());
                    }
                }
                if self.verify_dir.is_some() {
                    let is_shot = std::env::args().nth(1).is_some_and(|a| a.starts_with("--shot="));
                    self.schedule_verify(if is_shot { 90 } else { 1 }, 600);
                } else if self.record_dir.is_some() {
                    self.schedule_verify(100, 400);
                }
            }
            "firstPaintReady" => {
                self.reveal_window_once();
            }
            "verifyReport" => {
                self.verify_log.push(msg.clone());
            }
            "finishWelcome" => {
                self.prefs.welcomed = true;
                self.prefs.onboard_rev = crate::prefs::CURRENT_ONBOARD_REV;
                self.close_overlay();
                let welcome_ids: Vec<String> = self
                    .session
                    .tabs
                    .iter()
                    .filter(|t| t.url.starts_with("sift://welcome"))
                    .map(|t| t.id.clone())
                    .collect();
                for wid in welcome_ids {
                    self.navigate_tab(&wid, "");
                }
                self.push_chrome_state();
                self.save_all();
            }
            "setupLikeArc" => {
                self.arc_undo_snapshot = Some(self.prefs.clone());
                self.prefs.set_up_like_arc();
                self.arc_report = Some(
                    "Sidebar · Spaces · Address bar · Floating Command Bar · Link Peek".into(),
                );
                self.layout_webviews();
                self.push_chrome_state();
                self.save_all();
                self.show_toast("Applied Arc-style layout");
            }
            "undoArcSetup" => {
                if let Some(prev) = self.arc_undo_snapshot.take() {
                    self.prefs = prev;
                    self.arc_report = None;
                    self.layout_webviews();
                    self.push_chrome_state();
                    self.save_all();
                    self.show_toast("Undid Arc preset");
                }
            }
            "setupMinimal" => {
                self.prefs.set_up_minimal();
                self.prefs.welcomed = true;
                self.prefs.onboard_rev = crate::prefs::CURRENT_ONBOARD_REV;
                let welcome_ids: Vec<String> = self
                    .session
                    .tabs
                    .iter()
                    .filter(|t| t.url.starts_with("sift://welcome"))
                    .map(|t| t.id.clone())
                    .collect();
                for wid in welcome_ids {
                    self.navigate_tab(&wid, "");
                }
                self.layout_webviews();
                self.push_chrome_state();
                self.save_all();
                self.show_toast("Applied minimal layout");
            }
            "closeOverlay" => self.close_overlay(),
            "openInternalTab" => {
                let url = msg.get("url").and_then(|v| v.as_str()).unwrap_or("sift://settings");
                if let Some(sec) = msg.get("section").and_then(|v| v.as_str()) {
                    let lit = serde_json::to_string(sec).unwrap_or_else(|_| "\"general\"".into());
                    let _ = self.chrome_wv.evaluate_script(&format!(
                        "window.__openSettingsPage && window.__openSettingsPage({lit});"
                    ));
                }
                self.open_internal_tab(url);
            }
            "captureShortcut" => {
                let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if crate::shortcuts::command(id).is_some() {
                    self.shortcut_capture = Some(id.to_string());
                    crate::shortcuts::set_capturing(true);
                    let _ = self.chrome_wv.focus();
                    self.push_chrome_state();
                }
            }
            "cancelShortcutCapture" => self.end_shortcut_capture(),
            "resetShortcut" => {
                let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                self.prefs.shortcuts.remove(id);
                self.finish_shortcut_change();
            }
            "resetAllShortcuts" => {
                self.prefs.shortcuts.clear();
                self.finish_shortcut_change();
            }
            "toggleSiteStrip" => {
                self.site_strip_open = !self.site_strip_open;
                self.layout_webviews();
                self.push_chrome_state();
            }
            "openMorphOmni" => {
                let text = msg.get("initialText").and_then(|v| v.as_str()).unwrap_or("");
                let fnt = msg.get("forceNewTab").and_then(|v| v.as_bool()).unwrap_or(false);
                self.open_morph_omni(text, fnt);
            }
            "closeMorphOmni" => self.close_morph_omni(),
            "toggleAlwaysTranslate" => {
                if let Some(host) = msg.get("host").and_then(|v| v.as_str()).map(normalize_host) {
                    if !host.is_empty() {
                        if let Some(p) = self.prefs.always_translate_hosts.iter().position(|h| h == &host) {
                            self.prefs.always_translate_hosts.remove(p);
                            self.show_toast("Stopped auto-translating site");
                        } else {
                            self.prefs.always_translate_hosts.push(host);
                            self.translate_active_page();
                            self.show_toast("Will translate this site automatically");
                        }
                        self.push_chrome_state();
                        self.save_all();
                    }
                }
            }
            "openOverlay" => {
                let mode = msg.get("mode").and_then(|v| v.as_str()).unwrap_or("omnibox");
                if matches!(mode, "welcome" | "settings" | "bookmarks" | "history" | "downloads" | "archive") {
                    self.open_internal_tab(&format!("sift://{mode}"));
                    return;
                }
                if mode == "siteCard" {
                    self.site_strip_open = !self.site_strip_open;
                    self.layout_webviews();
                    self.push_chrome_state();
                    return;
                }
                if mode == "omnibox" {
                    let initial = self.active_tab().map(|t| t.url.clone()).unwrap_or_default();
                    self.open_morph_omni(&initial, false);
                    return;
                }
                let initial = String::new();
                self.open_overlay(mode, &initial, false);
            }
            "closePageCtx" => {
                self.page_ctx_open = false;
                self.layout_webviews();
            }
            "snapPainted" => {
                if !self.snap_painted {
                    self.snap_painted = true;
                    self.layout_webviews();
                }
            }
            "pageContextAction" => {
                self.page_ctx_open = false;
                let act = msg.get("act").and_then(|v| v.as_str()).unwrap_or("");
                let info = msg.get("info").cloned().unwrap_or(Value::Null);
                let href = info.get("href").and_then(|v| v.as_str()).unwrap_or("");
                let media_src = info.get("mediaSrc").and_then(|v| v.as_str()).unwrap_or("");
                let selection = info.get("selection").and_then(|v| v.as_str()).unwrap_or("");
                match act {
                    "back" => self.handle_shortcut("[", false, false),
                    "forward" => self.handle_shortcut("]", false, false),
                    "reload" => self.handle_shortcut("r", false, false),
                    "openNewTab" if !href.is_empty() => {
                        self.open_new_tab(href, None, false, true);
                    }
                    "openSplit" if !href.is_empty() => self.split_current_with_url(href),
                    "peekLink" if !href.is_empty() => {
                        self.open_peek(href);
                        return;
                    }
                    "copyHref" if !href.is_empty() => {
                        copy_to_clipboard(&strip_click_ids(href));
                        self.show_toast("Copied link address");
                    }
                    "openMedia" if !media_src.is_empty() => {
                        self.open_new_tab(media_src, None, false, true);
                    }
                    "copyMedia" if !media_src.is_empty() => {
                        copy_to_clipboard(media_src);
                        self.show_toast("Copied media address");
                    }
                    "copySel" if !selection.is_empty() => {
                        copy_to_clipboard(selection);
                        self.show_toast("Copied text");
                    }
                    "searchSel" if !selection.is_empty() => {
                        if let Some(dest) = resolve_input(selection, &self.prefs, false) {
                            self.open_new_tab(&dest, None, false, true);
                        }
                    }
                    "pasteEditable" => {
                        if let Some(aid) = self.active_tab_id() {
                            if let Some(wv) = self.tab_wvs.get(&aid) {
                                let _ = wv.evaluate_script(
                                    "window.__siftPasteAtContext && window.__siftPasteAtContext();",
                                );
                            }
                        }
                    }
                    "bookmark" => self.bookmark_active_tab(),
                    "capturePage" => self.capture_active_png(),
                    "translatePage" => self.translate_active_page(),
                    "toggleReader" => self.handle_shortcut("r", true, false),
                    "hidePicker" => self.handle_shortcut("h", true, false),
                    "siteStyle" => {
                        self.layout_webviews();
                        self.open_overlay("siteStyle", "", false);
                        return;
                    }
                    _ => {}
                }
                self.layout_webviews();
            }
            "winMinimize" => {
                self.main_window.set_minimized(true);
                if self.prefs.low_memory_mode {
                    set_low_memory(&self.chrome_wv, true);
                    for wv in self.tab_wvs.values() {
                        set_low_memory(wv, true);
                    }
                    self.trim_ram_if_idle(true);
                }
            }
            "winMaximize" => {
                let cur = self.main_window.is_maximized();
                self.main_window.set_maximized(!cur);
            }
            "winClose" => {
                self.save_all();
                std::process::exit(0);
            }
            "dragWindow" => {
                let _ = self.main_window.drag_window();
            }
            "newTab" => {
                self.open_new_tab("", None, false, true);
            }
            "newTabUrl" => {
                if let Some(u) = msg.get("url").and_then(|v| v.as_str()) {
                    self.open_new_tab(u, None, false, true);
                }
            }
            "selectTab" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    self.select_tab(id);
                }
            }
            "closeTab" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    self.close_tab(id);
                }
            }
            "reopenClosedTab" => self.reopen_closed_tab(),
            "togglePin" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == id) {
                        t.pinned = !t.pinned;
                        if t.pinned && t.home_url.is_none() && !t.is_blank() {
                            t.home_url = Some(t.url.clone());
                        }
                        if !t.pinned {
                            t.folder_id = None;
                        }
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "duplicateTab" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    if let Some(t) = self.session.tabs.iter().find(|t| t.id == id).cloned() {
                        self.open_new_tab(&t.url, Some(&t.space_id), t.private, true);
                    }
                }
            }
            "splitWithTab" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    self.toggle_split_with(id);
                }
            }
            "swapSplit" => {
                let sid = self.active_space_id();
                if let Some(aid) = self.active_tab_id() {
                    if let Some(sp) = self
                        .session
                        .splits
                        .iter_mut()
                        .find(|s| s.space_id == sid && (s.left_id == aid || s.right_id == aid))
                    {
                        std::mem::swap(&mut sp.left_id, &mut sp.right_id);
                    }
                    self.layout_webviews();
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "equalizeSplit" => {
                let sid = self.active_space_id();
                if let Some(aid) = self.active_tab_id() {
                    if let Some(sp) = self
                        .session
                        .splits
                        .iter_mut()
                        .find(|s| s.space_id == sid && (s.left_id == aid || s.right_id == aid))
                    {
                        sp.ratio = 0.5;
                    }
                    self.layout_webviews();
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "separateSplit" => {
                let sid = self.active_space_id();
                if let Some(aid) = self.active_tab_id() {
                    self.session
                        .splits
                        .retain(|s| !(s.space_id == sid && (s.left_id == aid || s.right_id == aid)));
                    self.layout_webviews();
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "renameTabModal" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    let cur = self
                        .session
                        .tabs
                        .iter()
                        .find(|t| t.id == id)
                        .and_then(|t| t.custom_name.clone())
                        .unwrap_or_default();
                    self.open_overlay_with_target("renameTab", &cur, false, Some(id.to_string()));
                }
            }
            "setTabName" => {
                let name = msg.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == id) {
                        t.custom_name = if name.is_empty() {
                            None
                        } else {
                            Some(name.to_string())
                        };
                    }
                    self.close_overlay();
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "reorderTab" => {
                if let (Some(from_id), Some(to_id)) = (
                    msg.get("fromId").and_then(|v| v.as_str()),
                    msg.get("toId").and_then(|v| v.as_str()),
                ) {
                    if let (Some(fi), Some(ti)) = (
                        self.session.tabs.iter().position(|t| t.id == from_id),
                        self.session.tabs.iter().position(|t| t.id == to_id),
                    ) {
                        let tab = self.session.tabs.remove(fi);
                        self.session.tabs.insert(ti, tab);
                        self.push_chrome_state();
                        self.save_all();
                    }
                }
            }
            "newFolderForTab" => {
                let tid = msg.get("tabId").and_then(|v| v.as_str()).map(ToString::to_string);
                self.open_overlay_with_target("addFolder", "", false, tid);
            }
            "createPinFolder" => {
                let name = msg.get("name").and_then(|v| v.as_str()).unwrap_or("Folder").trim();
                let feed = msg.get("feedUrl").and_then(|v| v.as_str()).unwrap_or("").trim();
                let fid = Uuid::new_v4().to_string();
                let feed_opt = if feed.starts_with("http") {
                    Some(feed.to_string())
                } else {
                    None
                };
                self.session.pin_folders.push(PinFolder {
                    id: fid.clone(),
                    space_id: self.active_space_id(),
                    name: if name.is_empty() { "Folder".into() } else { name.into() },
                    collapsed: false,
                    feed_url: feed_opt.clone(),
                    last_checked: 0,
                    feed_items: Vec::new(),
                });
                if let Some(tid) = msg.get("tabId").and_then(|v| v.as_str()) {
                    if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tid) {
                        t.pinned = true;
                        t.pin_listed = true;
                        t.folder_id = Some(fid.clone());
                    }
                }
                if let Some(furl) = feed_opt {
                    fetch_rss_feed_async(fid, furl, self.proxy.clone());
                }
                self.close_overlay();
                self.push_chrome_state();
                self.save_all();
            }
            "togglePinFolder" => {
                if let Some(fid) = msg.get("folderId").and_then(|v| v.as_str()) {
                    if let Some(f) = self.session.pin_folders.iter_mut().find(|f| f.id == fid) {
                        f.collapsed = !f.collapsed;
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "refreshRss" => {
                if let Some(fid) = msg.get("folderId").and_then(|v| v.as_str()) {
                    if let Some(f) = self.session.pin_folders.iter().find(|f| f.id == fid) {
                        if let Some(u) = &f.feed_url {
                            fetch_rss_feed_async(fid.into(), u.clone(), self.proxy.clone());
                            self.show_toast("Refreshing RSS feed…");
                        }
                    }
                }
            }
            "deleteFolder" => {
                if let Some(fid) = msg.get("folderId").and_then(|v| v.as_str()) {
                    self.session.pin_folders.retain(|f| f.id != fid);
                    for t in &mut self.session.tabs {
                        if t.folder_id.as_deref() == Some(fid) {
                            t.folder_id = None;
                        }
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "moveTabToFolder" => {
                if let (Some(tid), Some(fid)) = (
                    msg.get("tabId").and_then(|v| v.as_str()),
                    msg.get("folderId").and_then(|v| v.as_str()),
                ) {
                    if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tid) {
                        t.pinned = true;
                        t.pin_listed = true;
                        t.folder_id = Some(fid.to_string());
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "groupTab" => {
                if let Some(tid) = msg.get("tabId").and_then(|v| v.as_str()) {
                    let already = self
                        .session
                        .tabs
                        .iter()
                        .find(|t| t.id == tid)
                        .and_then(|t| t.group_id.clone());
                    if already.is_some() {
                        if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tid) {
                            t.group_id = None;
                        }
                    } else {
                        let gid = Uuid::new_v4().to_string();
                        let col = (self.session.tab_groups.len() % 5) + 1;
                        let count = self.session.tab_groups.len() + 1;
                        self.session.tab_groups.push(TabGroup {
                            id: gid.clone(),
                            space_id: self.active_space_id(),
                            name: format!("Group {count}"),
                            colour: col,
                            collapsed: false,
                        });
                        if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tid) {
                            t.group_id = Some(gid);
                        }
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "moveTabToGroup" => {
                if let (Some(tid), Some(gid)) = (
                    msg.get("tabId").and_then(|v| v.as_str()),
                    msg.get("groupId").and_then(|v| v.as_str()),
                ) {
                    if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tid) {
                        t.group_id = Some(gid.to_string());
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "toggleTabGroup" => {
                if let Some(gid) = msg.get("groupId").and_then(|v| v.as_str()) {
                    if let Some(g) = self.session.tab_groups.iter_mut().find(|g| g.id == gid) {
                        g.collapsed = !g.collapsed;
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "toggleMute" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == id) {
                        t.muted = !t.muted;
                        let muted = t.muted;
                        if let Some(wv) = self.tab_wvs.get(id) {
                            set_muted(wv, muted);
                        }
                    }
                    self.push_chrome_state();
                }
            }
            "togglePlayingPlayback" => {
                if let Some(pt) = self.session.tabs.iter().find(|t| t.playing_audio).cloned() {
                    if let Some(wv) = self.tab_wvs.get(&pt.id) {
                        let _ = wv.evaluate_script(
                            "window.__siftTogglePlayback && window.__siftTogglePlayback();",
                        );
                    }
                }
            }
            "sleepTab" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    if self.active_tab_id().as_deref() != Some(id) {
                        self.sleep_tab(id);
                    }
                }
            }
            "bookmarkTab" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    if let Some(t) = self.session.tabs.iter().find(|t| t.id == id).cloned() {
                        if !t.is_blank() {
                            self.bookmarks.insert(
                                0,
                                Bookmark {
                                    id: Uuid::new_v4().to_string(),
                                    title: t.display_title(),
                                    url: t.url,
                                    folder: "Bookmarks".into(),
                                    created_at: Utc::now(),
                                },
                            );
                            self.show_toast("Bookmarked");
                            self.save_all();
                        }
                    }
                }
            }
            "copyTabUrl" => {
                if let Some(id) = msg.get("tabId").and_then(|v| v.as_str()) {
                    if let Some(t) = self.session.tabs.iter().find(|t| t.id == id) {
                        copy_to_clipboard(&strip_click_ids(&t.url));
                        self.show_toast("Copied clean address");
                    }
                }
            }
            "copyActiveUrl" => {
                if let Some(t) = self.active_tab() {
                    copy_to_clipboard(&strip_click_ids(&t.url));
                    self.show_toast("Copied clean address");
                    self.close_overlay();
                }
            }
            "capturePage" => {
                self.close_overlay();
                self.capture_active_png();
            }
            "translatePage" => {
                self.close_overlay();
                self.translate_active_page();
            }
            "toggleReader" => {
                self.close_overlay();
                self.handle_shortcut("r", true, false);
            }
            "togglePiP" => {
                self.close_overlay();
                self.handle_shortcut("p", true, false);
            }
            "promotePeek" => self.handle_shortcut("o", false, false),
            "splitPeek" => {
                if let Some(u) = self.peek_url.clone() {
                    self.close_peek();
                    self.split_current_with_url(&u);
                }
            }
            "closePeek" => self.close_peek(),
            "clearLooseTabs" => {
                let sid = self.active_space_id();
                let aid = self.active_tab_id();
                let loose_count = self
                    .session
                    .tabs
                    .iter()
                    .filter(|t| t.space_id == sid && !t.pinned)
                    .count();
                let keep_active = self.prefs.clear_keeps_front && loose_count > 1;
                let to_close: Vec<String> = self
                    .session
                    .tabs
                    .iter()
                    .filter(|t| {
                        t.space_id == sid
                            && !t.pinned
                            && (!keep_active || aid.as_deref() != Some(t.id.as_str()))
                    })
                    .map(|t| t.id.clone())
                    .collect();
                for id in to_close {
                    self.close_tab(&id);
                }
            }
            "back" => self.handle_shortcut("[", false, false),
            "forward" => self.handle_shortcut("]", false, false),
            "reload" | "reloadActive" => self.handle_shortcut("r", false, false),
            "stop" => {
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        stop_loading(wv);
                    }
                }
            }
            "toggleSidebar" => self.handle_shortcut("s", false, false),
            "resizeSidebar" => {
                if let Some(raw_w) = msg.get("width").and_then(|v| v.as_f64()) {
                    if self.prefs.narrows_to_icons && raw_w < 140.0 {
                        self.prefs.narrowed = true;
                    } else {
                        self.prefs.narrowed = false;
                        self.prefs.side_width = raw_w.clamp(176.0, 440.0);
                    }
                    self.layout_webviews();
                    if msg.get("commit").and_then(|v| v.as_bool()) == Some(true) {
                        self.push_chrome_state();
                        self.save_all();
                    }
                }
            }
            "resizeSplit" => {
                if let Some(ratio) = msg.get("ratio").and_then(|v| v.as_f64()) {
                    let r = ratio.clamp(0.2, 0.8);
                    self.pending_split_ratio = Some(r);
                    self.layout_webviews();
                    if msg.get("commit").and_then(|v| v.as_bool()) == Some(true) {
                        self.pending_split_ratio = None;
                        let sid = self.active_space_id();
                        if let Some(aid) = self.active_tab_id() {
                            if let Some(sp) = self
                                .session
                                .splits
                                .iter_mut()
                                .find(|s| s.space_id == sid && (s.left_id == aid || s.right_id == aid))
                            {
                                sp.ratio = r;
                            }
                        }
                        self.save_all();
                    }
                }
            }
            "navigate" => {
                if let Some(u) = msg.get("url").and_then(|v| v.as_str()) {
                    if let Some(aid) = self.active_tab_id() {
                        self.navigate_tab(&aid, u);
                    }
                }
            }
            "querySuggestions" => {
                let target = msg.get("target").and_then(|v| v.as_str()).unwrap_or("home");
                let query = msg.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let sugs = build_suggestions(
                    query,
                    &self.session.tabs,
                    &self.bookmarks,
                    &self.history,
                    &self.prefs,
                );
                self.push_suggestions(target, &sugs);

                let is_private = self.active_tab().map(|t| t.private).unwrap_or(false);
                let q_trim = query.trim();
                if self.prefs.engine_suggests
                    && !is_private
                    && q_trim.len() >= 2
                    && !q_trim.contains("://")
                {
                    if let Some(tpl) = self
                        .prefs
                        .search_engine
                        .suggest_template(&self.prefs.custom_suggest)
                    {
                        self.suggest_seq += 1;
                        let seq = self.suggest_seq;
                        self.pending_suggest_target.insert(seq, target.to_string());
                        self.last_local_suggestions.insert(seq, sugs);
                        fetch_suggestions_async(seq, q_trim.to_string(), tpl, self.proxy.clone());
                    }
                }
            }
            "submitAddress" => {
                let text = msg.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let shift = msg.get("shift").and_then(|v| v.as_bool()).unwrap_or(false);
                let in_current = msg.get("inCurrentTab").and_then(|v| v.as_bool()).unwrap_or(true);
                if let Some(dest) = resolve_input(text, &self.prefs, shift) {
                    self.close_morph_omni();
                    if self.overlay_mode.is_some() {
                        self.close_overlay();
                    }
                    if in_current {
                        if let Some(aid) = self.active_tab_id() {
                            self.navigate_tab(&aid, &dest);
                        }
                    } else {
                        self.open_new_tab(&dest, None, false, true);
                    }
                }
            }
            "takeSuggestion" => {
                if let Some(sug) = msg.get("suggestion") {
                    let kind = sug.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    let was_force_new = self.overlay_force_new_tab;
                    self.close_morph_omni();
                    if self.overlay_mode.is_some() {
                        self.close_overlay();
                    }
                    if kind == "command" {
                        if let Some(cmd) = sug.get("command_id").and_then(|v| v.as_str()) {
                            self.run_command_id(cmd);
                        }
                    } else if let Some(tid) = sug.get("tab_id").and_then(|v| v.as_str()) {
                        self.select_tab(tid);
                    } else if let Some(u) = sug.get("url").and_then(|v| v.as_str()) {
                        if was_force_new {
                            self.open_new_tab(u, None, false, true);
                        } else if let Some(aid) = self.active_tab_id() {
                            self.navigate_tab(&aid, u);
                        }
                    }
                    self.layout_webviews();
                    self.push_chrome_state();
                }
            }
            "shortcut" => {
                let k = msg.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let sh = msg.get("shift").and_then(|v| v.as_bool()).unwrap_or(false);
                let al = msg.get("alt").and_then(|v| v.as_bool()).unwrap_or(false);
                self.handle_shortcut(k, sh, al);
            }
            "escapePressed" => self.handle_escape(),
            "setPref" => {
                let key = msg.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let val = msg.get("value").cloned().unwrap_or(Value::Null);
                self.apply_pref_change(key, val);
            }
            "setHomeTune" => {
                let field = msg.get("field").and_then(|v| v.as_str()).unwrap_or("");
                match field {
                    "solid" => {
                        if let Some(v) = msg.get("value").and_then(|v| v.as_str()) {
                            self.prefs.home_tuning.solid = v.into();
                        }
                    }
                    "gradient_a" => {
                        if let Some(v) = msg.get("value").and_then(|v| v.as_str()) {
                            self.prefs.home_tuning.gradient_a = v.into();
                        }
                    }
                    "gradient_b" => {
                        if let Some(v) = msg.get("value").and_then(|v| v.as_str()) {
                            self.prefs.home_tuning.gradient_b = v.into();
                        }
                    }
                    "intensity" => {
                        if let Some(v) = msg.get("value").and_then(|v| v.as_f64()) {
                            self.prefs.home_tuning.intensity = v.clamp(0.2, 1.0);
                        }
                    }
                    "painting_preset" => {
                        if let Some(v) = msg.get("value").and_then(|v| v.as_str()) {
                            self.prefs.home_tuning.painting_preset = v.to_string();
                        }
                    }
                    _ => {}
                }
                self.push_chrome_state();
                self.save_all();
            }
            "setGradientPreset" => {
                if let (Some(a), Some(b), Some(ang)) = (
                    msg.get("a").and_then(|v| v.as_str()),
                    msg.get("b").and_then(|v| v.as_str()),
                    msg.get("angle").and_then(|v| v.as_f64()),
                ) {
                    self.prefs.home_tuning.gradient_a = a.into();
                    self.prefs.home_tuning.gradient_b = b.into();
                    self.prefs.home_tuning.angle = ang;
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "pickThemeImage" => {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"])
                    .pick_file()
                {
                    let theme_dir = store::data_dir().join("Theme");
                    let _ = std::fs::create_dir_all(&theme_dir);
                    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("png");
                    let dest = theme_dir.join(format!("home.{ext}"));
                    if std::fs::copy(&p, &dest).is_ok() {
                        self.prefs.home_tuning.image_path = Some(dest.to_string_lossy().to_string());
                        self.prefs.home_theme = crate::prefs::HomeThemeKind::Image;
                        self.sync_filter_context();
                        self.push_chrome_state();
                        self.save_all();
                    }
                }
            }
            "pickDownloadsDir" => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.prefs.downloads_dir = dir.to_string_lossy().to_string();
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "relaunchApp" => {
                self.save_all();
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).spawn();
                }
                std::process::exit(0);
            }
            "switchSpace" => {
                if let Some(id) = msg.get("spaceId").and_then(|v| v.as_str()) {
                    self.switch_space(id);
                }
            }
            "createSpace" => {
                let name = msg.get("name").and_then(|v| v.as_str()).unwrap_or("Space");
                let colour = msg.get("colour").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                let id = Uuid::new_v4().to_string();
                let pid = self.active_profile_id();
                self.session.spaces.push(Space {
                    id: id.clone(),
                    name: name.to_string(),
                    colour,
                    icon: "briefcase".into(),
                    profile_name: format!("Space-{}", &id[..8]),
                    profile_id: pid,
                    shares_sign_ins: true,
                });
                self.push_chrome_state();
                self.save_all();
            }
            "renameSpace" => {
                if let (Some(id), Some(name)) = (
                    msg.get("id").and_then(|v| v.as_str()),
                    msg.get("name").and_then(|v| v.as_str()),
                ) {
                    if let Some(sp) = self.session.spaces.iter_mut().find(|s| s.id == id) {
                        sp.name = name.to_string();
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "colourSpace" => {
                if let (Some(id), Some(col)) = (
                    msg.get("id").and_then(|v| v.as_str()),
                    msg.get("colour").and_then(|v| v.as_u64()),
                ) {
                    if let Some(sp) = self.session.spaces.iter_mut().find(|s| s.id == id) {
                        sp.colour = col as usize;
                    }
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "deleteSpace" => {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    if id != "00000000-0000-0000-0000-000000000001" {
                        self.session.spaces.retain(|s| s.id != id);
                        self.session.tabs.retain(|t| t.space_id != id);
                        if self.session.active_space_id == id {
                            self.session.active_space_id =
                                "00000000-0000-0000-0000-000000000001".into();
                        }
                        self.layout_webviews();
                        self.push_chrome_state();
                        self.save_all();
                    }
                }
            }
            "zoomStep" => {
                if let Some(d) = msg.get("delta").and_then(|v| v.as_f64()) {
                    self.step_zoom(d);
                }
            }
            "zoomReset" => self.set_active_zoom(1.0),
            "toggleShieldHost" => {
                if let Some(h) = msg.get("host").and_then(|v| v.as_str()) {
                    let norm = normalize_host(h);
                    if let Some(pos) = self.prefs.paused_shield_hosts.iter().position(|x| x == &norm)
                    {
                        self.prefs.paused_shield_hosts.remove(pos);
                    } else {
                        self.prefs.paused_shield_hosts.push(norm);
                    }
                    self.sync_filter_context();
                    self.push_overlay_state();
                    self.save_all();
                    if let Some(aid) = self.active_tab_id() {
                        if let Some(wv) = self.tab_wvs.get(&aid) {
                            reload(wv);
                        }
                    }
                }
            }
            "toggleDuskSite" => {
                if let Some(h) = msg.get("host").and_then(|v| v.as_str()) {
                    let norm = normalize_host(h);
                    let cur = self.is_dusk_active(Some(&norm));
                    self.prefs.dusk_sites.insert(norm, !cur);
                    self.push_overlay_state();
                    self.save_all();
                    if let Some(aid) = self.active_tab_id() {
                        if let Some(wv) = self.tab_wvs.get(&aid) {
                            reload(wv);
                        }
                    }
                }
            }
            "toggleAwakeSite" => {
                if let Some(h) = msg.get("host").and_then(|v| v.as_str()) {
                    let norm = normalize_host(h);
                    if let Some(pos) = self.prefs.awake_sites.iter().position(|x| x == &norm) {
                        self.prefs.awake_sites.remove(pos);
                    } else {
                        self.prefs.awake_sites.push(norm);
                    }
                    self.push_overlay_state();
                    self.save_all();
                }
            }
            "startHidePicker" => {
                self.close_overlay();
                self.handle_shortcut("h", true, false);
            }
            "filterListToggle" | "filterListAddUrl" | "filterListAddFile" | "filterListRemove"
            | "filterListUpdate" => self.handle_filter_list_action(action, &msg),
            "copyText" => {
                if let Some(t) = msg.get("text").and_then(|v| v.as_str()) {
                    copy_to_clipboard(t);
                    self.show_toast("Copied");
                }
            }
            "restoreHidden" => {
                if let (Some(host), Some(sel)) = (
                    self.active_tab().and_then(|t| t.host()),
                    msg.get("selector").and_then(|v| v.as_str()),
                ) {
                    if let Some(list) = self.hidden.get_mut(&host) {
                        list.retain(|v| v.selector != sel);
                    }
                    self.reapply_curtain_on_active(&host);
                    self.push_overlay_state();
                    self.save_all();
                }
            }
            "restoreAllHidden" => {
                if let Some(host) = self.active_tab().and_then(|t| t.host()) {
                    self.hidden.remove(&host);
                    self.reapply_curtain_on_active(&host);
                    self.push_overlay_state();
                    self.save_all();
                }
            }
            "saveSiteStyle" => {
                if let (Some(host), Some(css)) = (
                    msg.get("host").and_then(|v| v.as_str()),
                    msg.get("css").and_then(|v| v.as_str()),
                ) {
                    if !host.is_empty() {
                        if css.trim().is_empty() {
                            self.site_styles.remove(host);
                        } else {
                            self.site_styles.insert(host.to_string(), css.to_string());
                        }
                        if let Some(aid) = self.active_tab_id() {
                            if let Some(wv) = self.tab_wvs.get(&aid) {
                                let lit =
                                    serde_json::to_string(css).unwrap_or_else(|_| "\"\"".into());
                                let _ = wv.evaluate_script(&format!(
                                    "window.__officeSheet && window.__officeSheet('office-site-style', {lit});"
                                ));
                            }
                        }
                        self.save_all();
                        self.close_overlay();
                    }
                }
            }
            "findInPage" => {
                let text = msg.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let back = msg.get("backwards").and_then(|v| v.as_bool()).unwrap_or(false);
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        let lit = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
                        let _ = wv.evaluate_script(&format!(
                            "window.__siftFind && window.__siftFind({lit}, {back});"
                        ));
                    }
                }
            }
            "closeFind" => self.close_find(),
            "confirmSavePassword" => {
                if let Some((host, user, pass)) = self.pending_credential.take() {
                    self.credentials.retain(|c| !(c.host == host && c.username == user));
                    self.credentials.push(Credential {
                        id: Uuid::new_v4().to_string(),
                        host,
                        username: user,
                        password: pass,
                        updated_at: Utc::now(),
                    });
                    self.save_all();
                    self.show_toast("Saved to Windows Password Vault");
                }
                let _ = self
                    .chrome_wv
                    .evaluate_script("window.__showPasswordOffer && window.__showPasswordOffer(null);");
            }
            "dismissSavePassword" => {
                self.pending_credential = None;
                let _ = self
                    .chrome_wv
                    .evaluate_script("window.__showPasswordOffer && window.__showPasswordOffer(null);");
            }
            "bookmarkCurrent" => {
                self.bookmark_active_tab();
                self.push_overlay_state();
            }
            "removeBookmark" => {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    self.bookmarks.retain(|b| b.id != id);
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "importBookmarks" => {
                let mut added = 0usize;
                for (title, url, folder) in store::discover_chromium_bookmarks() {
                    if !self.bookmarks.iter().any(|b| b.url == url) {
                        self.bookmarks.push(Bookmark {
                            id: Uuid::new_v4().to_string(),
                            title,
                            url,
                            folder,
                            created_at: Utc::now(),
                        });
                        added += 1;
                    }
                }
                if added == 0 {
                    if let Some(file) = rfd::FileDialog::new()
                        .add_filter("Bookmarks HTML", &["html", "htm"])
                        .pick_file()
                    {
                        if let Ok(html) = std::fs::read_to_string(file) {
                            for (title, url) in store::parse_bookmarks_html(&html) {
                                if !self.bookmarks.iter().any(|b| b.url == url) {
                                    self.bookmarks.push(Bookmark {
                                        id: Uuid::new_v4().to_string(),
                                        title,
                                        url,
                                        folder: "Imported".into(),
                                        created_at: Utc::now(),
                                    });
                                    added += 1;
                                }
                            }
                        }
                    }
                }
                self.show_toast(&format!("Imported {added} bookmarks"));
                self.push_chrome_state();
                self.save_all();
            }
            "exportBookmarks" => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("sift-bookmarks.html")
                    .save_file()
                {
                    let pairs: Vec<(String, String)> = self
                        .bookmarks
                        .iter()
                        .map(|b| (b.title.clone(), b.url.clone()))
                        .collect();
                    if store::export_bookmarks_html(&path, &pairs).is_ok() {
                        self.show_toast("Exported bookmarks");
                    }
                }
            }
            "clearHistory" => {
                self.history.clear();
                self.push_chrome_state();
                self.save_all();
                self.show_toast("History cleared");
            }
            "deleteHistoryUrl" => {
                if let Some(u) = msg.get("url").and_then(|v| v.as_str()) {
                    self.history.retain(|h| h.url != u);
                    self.save_all();
                    self.push_chrome_state();
                    if let Some(target) = msg.get("target").and_then(|v| v.as_str()) {
                        let query = msg.get("query").and_then(|v| v.as_str()).unwrap_or("");
                        let sugs = build_suggestions(
                            query,
                            &self.session.tabs,
                            &self.bookmarks,
                            &self.history,
                            &self.prefs,
                        );
                        self.push_suggestions(target, &sugs);
                    }
                }
            }
            "addHomeTile" => {
                let title = msg.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
                let raw_url = msg.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
                if !raw_url.is_empty() {
                    let url = if raw_url.contains("://") {
                        raw_url.to_string()
                    } else {
                        format!("https://{raw_url}")
                    };
                    self.session.home_tiles.push(HomeTile {
                        id: Uuid::new_v4().to_string(),
                        title: if title.is_empty() {
                            display_host_or_url(&url)
                        } else {
                            title.to_string()
                        },
                        url,
                    });
                    self.close_overlay();
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "removeHomeTile" => {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    self.session.home_tiles.retain(|t| t.id != id);
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "addCredential" => {
                let host = msg.get("host").and_then(|v| v.as_str()).unwrap_or("");
                let user = msg.get("username").and_then(|v| v.as_str()).unwrap_or("");
                let pass = msg.get("password").and_then(|v| v.as_str()).unwrap_or("");
                if !host.is_empty() && !user.is_empty() {
                    self.credentials.push(Credential {
                        id: Uuid::new_v4().to_string(),
                        host: normalize_host(host),
                        username: user.to_string(),
                        password: pass.to_string(),
                        updated_at: Utc::now(),
                    });
                    self.push_overlay_state();
                    self.save_all();
                }
            }
            "copyCredential" => {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    if let Some(c) = self.credentials.iter().find(|c| c.id == id) {
                        copy_to_clipboard(&c.password);
                        self.show_toast("Copied password");
                    }
                }
            }
            "deleteCredential" => {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    self.credentials.retain(|c| c.id != id);
                    self.push_overlay_state();
                    self.save_all();
                }
            }
            "openDefaultApps" => {
                store::open_default_apps_settings();
            }
            "pickSyncDir" => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.prefs.sync_dir = Some(dir.to_string_lossy().into_owned());
                    let _ = store::sync_with_folder(
                        &dir,
                        &mut self.prefs,
                        &mut self.session,
                        &mut self.bookmarks,
                    );
                    self.layout_webviews();
                    self.push_chrome_state();
                    self.save_all();
                    self.show_toast("Folder Sync enabled");
                }
            }
            "syncNow" => {
                if let Some(dir) = self.prefs.sync_dir.clone() {
                    match store::sync_with_folder(
                        Path::new(&dir),
                        &mut self.prefs,
                        &mut self.session,
                        &mut self.bookmarks,
                    ) {
                        Ok(_) => {
                            self.push_chrome_state();
                            self.save_all();
                            self.show_toast("Synced folder");
                        }
                        Err(e) => self.show_toast(&e),
                    }
                }
            }
            "importFromBrowser" => {
                let src = msg.get("sourceId").and_then(|v| v.as_str()).unwrap_or("");
                let want_bm = msg.get("bookmarks").and_then(|v| v.as_bool()).unwrap_or(true);
                let want_ext = msg.get("extensions").and_then(|v| v.as_bool()).unwrap_or(true);
                let ext_root = store::data_dir().join("extensions");
                let (bms, ext_dirs) = store::import_browser_source(src, want_bm, want_ext, &ext_root);
                let mut bm_added = 0usize;
                for (title, url, folder) in bms {
                    if !self.bookmarks.iter().any(|b| b.url == url) {
                        self.bookmarks.push(Bookmark {
                            id: Uuid::new_v4().to_string(),
                            title,
                            url,
                            folder,
                            created_at: Utc::now(),
                        });
                        bm_added += 1;
                    }
                }
                let mut ext_added = 0usize;
                for dir in ext_dirs {
                    if let Ok(info) = inspect_unpacked_extension(&dir) {
                        let id = dir
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("")
                            .to_string();
                        if !id.is_empty() {
                            self.upsert_extension(id, info, &dir, None);
                            ext_added += 1;
                        }
                    }
                }
                self.last_import_summary = Some(format!(
                    "Imported {bm_added} bookmarks & {ext_added} extensions"
                ));
                self.show_toast(&format!("Imported {bm_added} bookmarks & {ext_added} extensions"));
                if ext_added > 0 {
                    self.activate_new_extensions(&format!("{ext_added} extensions"));
                } else {
                    self.push_chrome_state();
                    self.save_all();
                }
            }
            "installExtensionFromStore" => {
                let input = msg.get("input").and_then(|v| v.as_str()).unwrap_or("").to_string();
                self.start_store_install(&input);
            }
            "openChromeWebStore" => {
                self.open_new_tab(
                    "https://chromewebstore.google.com/category/extensions",
                    None,
                    false,
                    true,
                );
            }
            "loadUnpackedExtension" => {
                if let Some(picked) = rfd::FileDialog::new().pick_folder() {
                    let prepared = inspect_unpacked_extension(&picked)
                        .and_then(|info| Self::loadable_unpacked_dir(&picked).map(|dir| (info, dir)));
                    match prepared {
                        Ok((info, dir)) => {
                            let name = info.name.clone();
                            let dir_s = dir.to_string_lossy().into_owned();
                            let id = self
                                .extensions
                                .iter()
                                .find(|e| e.dir_path == dir_s)
                                .map(|e| e.id.clone())
                                .unwrap_or_else(|| Uuid::new_v4().to_string());
                            self.upsert_extension(id, info, &dir, None);
                            self.activate_new_extensions(&name);
                        }
                        Err(e) => self.show_toast(&e),
                    }
                }
            }
            "toggleExtMenu" => {
                let f = |k: &str| msg.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                let anchor = (f("x"), f("y"), f("w"), f("h"));
                if self.ext_flyout_kind.is_some() {
                    self.close_ext_flyout();
                } else {
                    self.open_ext_flyout(anchor, None);
                }
            }
            "openExtPage" => {
                let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let options = msg.get("kind").and_then(|v| v.as_str()) == Some("options");
                self.open_ext_page_in_tab(&id, options);
            }
            "toggleExtension" => {
                let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let en = msg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                if let Some(e) = self.extensions.iter_mut().find(|e| e.id == id) {
                    e.enabled = en;
                    if en {
                        e.last_error = None;
                    }
                }
                self.resync_all_extensions();
                self.push_overlay_state();
                self.save_all();
            }
            "toggleExtensionPrivate" => {
                let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let allow = msg.get("allow").and_then(|v| v.as_bool()).unwrap_or(false);
                if let Some(e) = self.extensions.iter_mut().find(|e| e.id == id) {
                    e.allow_private = allow;
                }
                self.save_all();
            }
            "retryExtension" => {
                let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(e) = self.extensions.iter_mut().find(|e| e.id == id) {
                    e.last_error = None;
                    e.loaded_profiles.clear();
                    let name = e.name.clone();
                    self.ext_announce.insert(id.to_string());
                    self.activate_new_extensions(&name);
                }
            }
            "removeExtension" => {
                let id = msg.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(pos) = self.extensions.iter().position(|e| e.id == id) {
                    let ext = self.extensions.remove(pos);
                    self.ext_announce.remove(&ext.id);
                    if !ext.native_id.is_empty() && !self.ext_tombstones.contains(&ext.native_id) {
                        self.ext_tombstones.push(ext.native_id.clone());
                    }
                    // Folder is deleted at next startup (WebView2 may still hold files open now).
                    self.resync_all_extensions();
                    self.push_overlay_state();
                    self.save_all();
                    self.show_toast("Removed extension");
                }
            }
            "createProfile" => {
                let name = msg.get("name").and_then(|v| v.as_str()).unwrap_or("Work").trim();
                let clean_name = if name.is_empty() { "Work" } else { name };
                let slug = format!(
                    "p_{}",
                    clean_name
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric())
                        .collect::<String>()
                        .to_lowercase()
                );
                let pid = if slug.len() > 2 && !self.session.profiles.iter().any(|p| p.id == slug) {
                    slug
                } else {
                    Uuid::new_v4().simple().to_string()[..10].to_string()
                };
                self.session.profiles.push(Profile {
                    id: pid.clone(),
                    name: clean_name.to_string(),
                    icon: "person".into(),
                    colour: (self.session.profiles.len() % 5) + 1,
                });
                self.push_overlay_state();
                self.save_all();
                self.show_toast(&format!("Created profile {clean_name}"));
            }
            "switchProfile" => {
                if let Some(pid) = msg.get("profileId").and_then(|v| v.as_str()) {
                    self.switch_profile(pid);
                }
            }
            "deleteProfile" => {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    if id != "personal" {
                        self.session.profiles.retain(|p| p.id != id);
                        for sp in &mut self.session.spaces {
                            if sp.profile_id == id {
                                sp.profile_id = "personal".into();
                            }
                        }
                        if self.session.active_profile_id == id {
                            self.switch_profile("personal");
                        } else {
                            self.push_overlay_state();
                            self.save_all();
                        }
                    }
                }
            }
            "setSpaceProfile" => {
                if let (Some(id), Some(pid)) = (
                    msg.get("id").and_then(|v| v.as_str()),
                    msg.get("profileId").and_then(|v| v.as_str()),
                ) {
                    if let Some(sp) = self.session.spaces.iter_mut().find(|s| s.id == id) {
                        sp.profile_id = pid.to_string();
                    }
                    self.push_overlay_state();
                    self.save_all();
                }
            }
            "saveContactCard" => {
                if let Some(cval) = msg.get("contact") {
                    if let Ok(card) = serde_json::from_value::<ContactCard>(cval.clone()) {
                        self.contact = card;
                        self.push_overlay_state();
                        self.save_all();
                        self.show_toast("Saved contact Me card");
                    }
                }
            }
            "addPaymentCard" => {
                let holder = msg.get("holder").and_then(|v| v.as_str()).unwrap_or("").trim();
                let num = msg.get("number").and_then(|v| v.as_str()).unwrap_or("").trim();
                let exp_m = msg.get("expMonth").and_then(|v| v.as_str()).unwrap_or("").trim();
                let exp_y = msg.get("expYear").and_then(|v| v.as_str()).unwrap_or("").trim();
                let digits: String = num.chars().filter(|c| c.is_ascii_digit()).collect();
                if digits.len() >= 4 {
                    let last4 = digits[digits.len().saturating_sub(4)..].to_string();
                    let net = PaymentCard::detect_network(&digits).to_string();
                    self.cards.push(PaymentCard {
                        id: Uuid::new_v4().to_string(),
                        label: net.clone(),
                        holder: holder.to_string(),
                        number: digits,
                        last4,
                        exp_month: exp_m.to_string(),
                        exp_year: exp_y.to_string(),
                        network: net,
                    });
                    self.push_overlay_state();
                    self.save_all();
                    self.show_toast("Saved card in DPAPI vault");
                }
            }
            "deletePaymentCard" => {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    self.cards.retain(|c| c.id != id);
                    self.push_overlay_state();
                    self.save_all();
                }
            }
            "fillAccountItem" => {
                let idx = msg.get("idx").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                if let Some(item) = self.active_autofill_items.get(idx).cloned() {
                    let _ = self.chrome_wv.evaluate_script(
                        "window.__showAccountCard && window.__showAccountCard(null);",
                    );
                    if let Some(aid) = self.active_tab_id() {
                        if let Some(wv) = self.tab_wvs.get(&aid) {
                            let kind = item.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                            let ref_id = item.get("refId").and_then(|v| v.as_str()).unwrap_or("");
                            match kind {
                                "password" => {
                                    if let Some(cred) = self.credentials.iter().find(|c| c.id == ref_id) {
                                        let u = serde_json::to_string(&cred.username).unwrap_or_else(|_| "\"\"".into());
                                        let p = serde_json::to_string(&cred.password).unwrap_or_else(|_| "\"\"".into());
                                        let _ = wv.evaluate_script(&format!(
                                            "window.__siftFillCredential && window.__siftFillCredential({u}, {p});"
                                        ));
                                    }
                                }
                                "contact" => {
                                    let cjson = serde_json::to_string(&self.contact).unwrap_or_else(|_| "{}".into());
                                    let _ = wv.evaluate_script(&format!(
                                        "window.__siftFillContact && window.__siftFillContact({cjson});"
                                    ));
                                }
                                "card" => {
                                    if let Some(card) = self.cards.iter().find(|c| c.id == ref_id) {
                                        let cjson = serde_json::to_string(card).unwrap_or_else(|_| "{}".into());
                                        let _ = wv.evaluate_script(&format!(
                                            "window.__siftFillCard && window.__siftFillCard({cjson});"
                                        ));
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            "restoreArchivedTab" => {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    if let Some(pos) = self.session.archived_tabs.iter().position(|t| t.id == id) {
                        let arch = self.session.archived_tabs.remove(pos);
                        self.open_new_tab(&arch.url, Some(&arch.space_id), false, true);
                        self.push_overlay_state();
                        self.save_all();
                    }
                }
            }
            "clearArchive" => {
                self.session.archived_tabs.clear();
                self.push_overlay_state();
                self.save_all();
            }
            "openDownloadsFolder" => {
                let _ = std::process::Command::new("explorer")
                    .arg(&self.prefs.downloads_dir)
                    .spawn();
            }
            "openDataDir" => {
                let _ = std::process::Command::new("explorer")
                    .arg(store::data_dir())
                    .spawn();
            }
            "openPath" | "openFile" => {
                // Only paths that belong to a recorded download may be opened from the UI.
                let p = msg.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if !p.is_empty() && self.downloads.iter().any(|d| d.save_path == p) {
                    let open_it = action == "openFile";
                    if !open_download_path(p, open_it) {
                        self.show_toast("That file is gone - opening the downloads folder");
                        let _ = std::process::Command::new("explorer")
                            .arg(&self.prefs.downloads_dir)
                            .spawn();
                    }
                }
            }
            _ => {}
        }
    }

    fn run_command_id(&mut self, cmd: &str) {
        match cmd {
            "open_settings" | "settings_general" => self.open_settings_section("general"),
            "settings_appearance" => self.open_settings_section("appearance"),
            "settings_themes" => self.open_settings_section("themes"),
            "settings_tabs" => self.open_settings_section("tabs"),
            "settings_browsing" => self.open_settings_section("browsing"),
            "settings_spaces" => self.open_settings_section("spaces"),
            "settings_passwords" => self.open_settings_section("passwords"),
            "settings_privacy" => self.open_settings_section("privacy"),
            "settings_extensions" => self.open_settings_section("extensions"),
            "settings_shortcuts" => self.open_settings_section("keyboard"),
            "sign_in_gmail" => {
                self.open_new_tab("https://accounts.google.com/signin", None, false, true);
            }
            "create_google_account" => {
                self.open_new_tab("https://accounts.google.com/SignUp", None, false, true);
            }
            "toggle_reader" => self.handle_shortcut("r", true, false),
            "toggle_hide" => self.handle_shortcut("h", true, false),
            "toggle_dusk" => self.handle_shortcut("d", true, false),
            "toggle_sidebar" => self.handle_shortcut("s", false, false),
            "open_bookmarks" => self.open_internal_tab("sift://bookmarks"),
            "open_history" => self.open_internal_tab("sift://history"),
            "open_downloads" => self.open_internal_tab("sift://downloads"),
            "open_archive" => self.open_internal_tab("sift://archive"),
            "split_current" => self.split_current_with_url(""),
            "new_private" => {
                self.open_new_tab("", None, true, true);
            }
            "capture_page" => self.capture_active_png(),
            "toggle_pip" => self.handle_shortcut("p", true, false),
            "site_style" => self.open_overlay("siteStyle", "", false),
            "open_hidden_list" => self.open_overlay("hiddenList", "", false),
            "translate_page" => self.translate_active_page(),
            "arc_setup" => {
                self.prefs.set_up_like_arc();
                self.layout_webviews();
                self.push_chrome_state();
                self.save_all();
                self.show_toast("Applied Arc-style layout");
            }
            "shortcuts_sheet" => self.open_settings_section("keyboard"),
            _ => {}
        }
    }

    fn open_settings_section(&mut self, section: &str) {
        let lit = serde_json::to_string(section).unwrap_or_else(|_| "\"general\"".into());
        let _ = self.chrome_wv.evaluate_script(&format!(
            "window.__openSettingsPage && window.__openSettingsPage({lit});"
        ));
        self.open_internal_tab("sift://settings");
    }

    fn switch_profile(&mut self, profile_id: &str) {
        let old_pid = self.active_profile_id();
        store::save_json(&store::scoped_store_name("bookmarks", &old_pid), &self.bookmarks);
        store::save_json(&store::scoped_store_name("history", &old_pid), &self.history);

        self.session.active_profile_id = profile_id.to_string();
        if let Some(sp_id) = self
            .session
            .spaces
            .iter()
            .find(|s| s.profile_id == profile_id)
            .map(|s| s.id.clone())
        {
            self.session.active_space_id = sp_id;
        } else {
            let prof = self.profile_by_id(profile_id);
            let mut sp = Space::personal();
            sp.id = Uuid::new_v4().to_string();
            sp.name = prof.name.clone();
            sp.profile_name = prof.name;
            sp.profile_id = profile_id.to_string();
            sp.colour = prof.colour;
            let sp_id = sp.id.clone();
            self.session.spaces.push(sp);
            let blank = Tab::new(&sp_id, "", false);
            let bid = blank.id.clone();
            self.session.tabs.push(blank);
            self.session.active_tab_by_space.insert(sp_id.clone(), bid);
            self.session.active_space_id = sp_id;
        }

        self.bookmarks = store::load_json(&store::scoped_store_name("bookmarks", profile_id));
        self.history = store::load_json(&store::scoped_store_name("history", profile_id));
        self.layout_webviews();
        self.push_chrome_state();
        self.save_all();
        self.show_toast("Switched profile");
    }

    fn reapply_curtain_on_active(&self, host: &str) {
        let css = self.curtain_css_for(Some(host));
        let lit = serde_json::to_string(&css).unwrap_or_else(|_| "\"\"".into());
        if let Some(aid) = self.active_tab_id() {
            if let Some(wv) = self.tab_wvs.get(&aid) {
                let _ = wv.evaluate_script(&format!(
                    "window.__officeVeil && window.__officeVeil.apply({lit});"
                ));
            }
        }
    }

    fn apply_pref_change(&mut self, key: &str, val: Value) {
        let b = val.as_bool();
        let s = val.as_str();
        match key {
            "gpu_mode" => {
                if let Some(m) = s.and_then(|x| serde_json::from_value::<GpuMode>(json!(x)).ok()) {
                    self.prefs.gpu_mode = m;
                    self.gpu_restart_needed = true;
                }
            }
            "low_memory_mode" => {
                if let Some(v) = b {
                    self.prefs.low_memory_mode = v;
                }
            }
            "starts_fresh" => {
                if let Some(v) = b {
                    self.prefs.starts_fresh = v;
                }
            }
            "confirm_quit" => {
                if let Some(v) = b {
                    self.prefs.confirm_quit = v;
                }
            }
            "asks_where_to_save" => {
                if let Some(v) = b {
                    self.prefs.asks_where_to_save = v;
                }
            }
            "downloads_button_always" => {
                if let Some(v) = b {
                    self.prefs.downloads_button_always = v;
                }
            }
            "look" => {
                if let Some(l) = s.and_then(|x| serde_json::from_value::<Look>(json!(x)).ok()) {
                    self.prefs.look = l;
                    let dark = self.effective_dark();
                    set_window_class_bg(&self.main_window, dark);
                    apply_dwm_window_style(&self.main_window, dark, self.prefs.glass);
                    set_chrome_transparent(&self.chrome_wv, self.prefs.glass, dark);
                    let wt = self.wry_theme();
                    let scheme_look = if dark { Look::Dark } else { Look::Light };
                    let tab_bg = if dark { (15, 15, 18, 255) } else { (255, 255, 255, 255) };
                    let _ = self.chrome_wv.set_theme(wt);
                    set_preferred_color_scheme(&self.chrome_wv, scheme_look);
                    for wv in self.tab_wvs.values() {
                        let _ = wv.set_theme(wt);
                        let _ = wv.set_background_color(tab_bg);
                        set_preferred_color_scheme(wv, scheme_look);
                    }
                    if let Some(pwv) = &self.peek_wv {
                        let _ = pwv.set_theme(wt);
                        set_preferred_color_scheme(pwv, scheme_look);
                    }
                }
            }
            "glass" => {
                if let Some(v) = b {
                    self.prefs.glass = v;
                    let dark = self.effective_dark();
                    apply_dwm_window_style(&self.main_window, dark, self.prefs.glass);
                    set_chrome_transparent(&self.chrome_wv, self.prefs.glass, dark);
                }
            }
            "glass_clear" => {
                if let Some(v) = val.as_f64() {
                    self.prefs.glass_clear = v.clamp(0.0, 1.0);
                }
            }
            "glass_grain" => {
                if let Some(v) = val.as_f64() {
                    self.prefs.glass_grain = v.clamp(0.0, 1.0);
                }
            }
            "liquid_tabs" => {
                if let Some(v) = b {
                    self.prefs.liquid_tabs = v;
                }
            }
            "handoff" => {
                if let Some(v) = b {
                    self.prefs.handoff = v;
                }
            }
            "sync_dir" => {
                if val.is_null() {
                    self.prefs.sync_dir = None;
                } else if let Some(v) = s {
                    self.prefs.sync_dir = Some(v.to_string());
                }
            }
            "profiles_in_one_window" => {
                if let Some(v) = b {
                    self.prefs.profiles_in_one_window = v;
                }
            }
            "passkeys_enabled" => {
                if let Some(v) = b {
                    self.prefs.passkeys_enabled = v;
                }
            }
            "fills_contacts" => {
                if let Some(v) = b {
                    self.prefs.fills_contacts = v;
                }
            }
            "fills_cards" => {
                if let Some(v) = b {
                    self.prefs.fills_cards = v;
                }
            }
            "accent_color" => {
                if let Some(v) = s {
                    self.prefs.accent_color = v.to_string();
                }
            }
            "card_radius" => {
                if let Some(v) = val.as_f64() {
                    self.prefs.card_radius = v.clamp(0.0, 20.0);
                }
            }
            "darkens_pages" => {
                if let Some(v) = b {
                    self.prefs.darkens_pages = v;
                }
            }
            "tabs_layout" => {
                if let Some(l) = s.and_then(|x| serde_json::from_value::<TabsLayout>(json!(x)).ok())
                {
                    self.prefs.tabs_layout = l;
                }
            }
            "window_controls" => {
                if let Some(wc) =
                    s.and_then(|x| serde_json::from_value::<WindowControlsStyle>(json!(x)).ok())
                {
                    self.prefs.window_controls = wc;
                }
            }
            "side_hides" => {
                if let Some(v) = b {
                    self.prefs.side_hides = v;
                }
            }
            "cards" => {
                if let Some(v) = b {
                    self.prefs.cards = v;
                }
            }
            "address_shown" => {
                if let Some(v) = b {
                    self.prefs.address_shown = v;
                }
            }
            "address_place" => {
                if let Some(p) =
                    s.and_then(|x| serde_json::from_value::<AddressPlace>(json!(x)).ok())
                {
                    self.prefs.address_place = p;
                }
            }
            "loading_line" => {
                if let Some(v) = b {
                    self.prefs.loading_line = v;
                }
            }
            "roomy_tabs" => {
                if let Some(v) = b {
                    self.prefs.roomy_tabs = v;
                }
            }
            "glyph" => {
                if let Some(g) =
                    s.and_then(|x| serde_json::from_value::<crate::prefs::GlyphMode>(json!(x)).ok())
                {
                    self.prefs.glyph = g;
                }
            }
            "high_contrast_text" => {
                if let Some(v) = b {
                    self.prefs.high_contrast_text = v;
                }
            }
            "bookmarks_bar" => {
                if let Some(v) = b {
                    self.prefs.bookmarks_bar = v;
                }
            }
            "bookmarks_side" => {
                if let Some(v) = b {
                    self.prefs.bookmarks_side = v;
                }
            }
            "reduce_animations" => {
                if let Some(v) = b {
                    self.prefs.reduce_animations = v;
                }
            }
            "fold_to_icons" => {
                if let Some(v) = b {
                    self.prefs.fold_to_icons = v;
                }
            }
            "narrows_to_icons" => {
                if let Some(v) = b {
                    self.prefs.narrows_to_icons = v;
                }
            }
            "compact_strip" => {
                if let Some(v) = b {
                    self.prefs.compact_strip = v;
                }
            }
            "scrollbars_fade" => {
                if let Some(v) = b {
                    self.prefs.scrollbars_fade = v;
                    self.gpu_restart_needed = true;
                }
            }
            "hides_back" => {
                if let Some(v) = b {
                    self.prefs.hides_back = v;
                }
            }
            "hides_forward" => {
                if let Some(v) = b {
                    self.prefs.hides_forward = v;
                }
            }
            "hides_reload" => {
                if let Some(v) = b {
                    self.prefs.hides_reload = v;
                }
            }
            "home_theme" => {
                if let Some(ht) = s.and_then(|x| {
                    serde_json::from_value::<crate::prefs::HomeThemeKind>(json!(x)).ok()
                }) {
                    self.prefs.home_theme = ht;
                }
            }
            "new_tab_place" => {
                if let Some(np) =
                    s.and_then(|x| serde_json::from_value::<NewTabPlace>(json!(x)).ok())
                {
                    self.prefs.new_tab_place = np;
                }
            }
            "lazy_tabs" => {
                if let Some(v) = b {
                    self.prefs.lazy_tabs = v;
                }
            }
            "sleep_choice" => {
                if let Some(sc) = s.and_then(|x| {
                    serde_json::from_value::<crate::prefs::SleepChoice>(json!(x)).ok()
                }) {
                    self.prefs.sleep_choice = sc;
                }
            }
            "dims_sleeping_tabs" => {
                if let Some(v) = b {
                    self.prefs.dims_sleeping_tabs = v;
                }
            }
            "shows_tab_memory" => {
                if let Some(v) = b {
                    self.prefs.shows_tab_memory = v;
                }
            }
            "tab_life" => {
                if let Some(tl) =
                    s.and_then(|x| serde_json::from_value::<crate::prefs::TabLife>(json!(x)).ok())
                {
                    self.prefs.tab_life = tl;
                }
            }
            "close_goes_back" => {
                if let Some(v) = b {
                    self.prefs.close_goes_back = v;
                }
            }
            "keep_window_after_last" => {
                if let Some(v) = b {
                    self.prefs.keep_window_after_last = v;
                }
            }
            "floating_new_tab" => {
                if let Some(v) = b {
                    self.prefs.floating_new_tab = v;
                }
            }
            "home_tiles" => {
                if let Some(v) = b {
                    self.prefs.home_tiles = v;
                }
            }
            "shows_tab_shortcuts" => {
                if let Some(v) = b {
                    self.prefs.shows_tab_shortcuts = v;
                }
            }
            "shows_address_on_tab" => {
                if let Some(v) = b {
                    self.prefs.shows_address_on_tab = v;
                }
            }
            "tab_click_renames" => {
                if let Some(v) = b {
                    self.prefs.tab_click_renames = v;
                }
            }
            "search_engine" => {
                if let Some(se) = s.and_then(|x| {
                    serde_json::from_value::<crate::prefs::SearchEngine>(json!(x)).ok()
                }) {
                    self.prefs.search_engine = se;
                }
            }
            "custom_engine" => {
                if let Some(v) = s {
                    self.prefs.custom_engine = v.into();
                }
            }
            "engine_suggests" => {
                if let Some(v) = b {
                    self.prefs.engine_suggests = v;
                }
            }
            "return_takes_top" => {
                if let Some(v) = b {
                    self.prefs.return_takes_top = v;
                }
            }
            "page_zoom" => {
                if let Some(z) = val.as_f64() {
                    self.prefs.page_zoom = z;
                }
            }
            "waits_for_play" => {
                if let Some(v) = b {
                    self.prefs.waits_for_play = v;
                    self.gpu_restart_needed = true;
                }
            }
            "sites_styles" => {
                if let Some(v) = b {
                    self.prefs.sites_styles = v;
                }
            }
            "uses_spaces" => {
                if let Some(v) = b {
                    self.prefs.uses_spaces = v;
                }
            }
            "space_buttons" => {
                if let Some(v) = b {
                    self.prefs.space_buttons = v;
                }
            }
            "lists_pins" => {
                if let Some(v) = b {
                    self.prefs.lists_pins = v;
                }
            }
            "pin_colours" => {
                if let Some(v) = b {
                    self.prefs.pin_colours = v;
                }
            }
            "pin_links_new_tab" => {
                if let Some(v) = b {
                    self.prefs.pin_links_new_tab = v;
                }
            }
            "saves_passwords" => {
                if let Some(v) = b {
                    self.prefs.saves_passwords = v;
                }
            }
            "fills_passwords" => {
                if let Some(v) = b {
                    self.prefs.fills_passwords = v;
                }
            }
            "unlock_before_fill" => {
                if let Some(v) = b {
                    self.prefs.unlock_before_fill = v;
                }
            }
            "swipe_back_closes_tab" => {
                if let Some(v) = b {
                    self.prefs.swipe_back_closes_tab = v;
                }
            }
            "floating_video_on_leave" => {
                if let Some(v) = b {
                    self.prefs.floating_video_on_leave = v;
                }
            }
            "links_small_window" => {
                if let Some(v) = b {
                    self.prefs.links_small_window = v;
                }
            }
            "translate_lang" => {
                if let Some(v) = s {
                    self.prefs.translate_lang = v.to_string();
                }
            }
            "shielded" => {
                if let Some(v) = b {
                    self.prefs.shielded = v;
                    self.sync_filter_context();
                }
            }
            "removes_click_ids" => {
                if let Some(v) = b {
                    self.prefs.removes_click_ids = v;
                }
            }
            "sends_privacy_signal" => {
                if let Some(v) = b {
                    self.prefs.sends_privacy_signal = v;
                    self.sync_filter_context();
                }
            }
            "tries_https_first" => {
                if let Some(v) = b {
                    self.prefs.tries_https_first = v;
                }
            }
            "custom_filters" => {
                if let Some(v) = s {
                    self.prefs.custom_filters = v.into();
                    self.sync_filter_context();
                }
            }
            "peeks_links" => {
                if let Some(v) = b {
                    self.prefs.peeks_links = v;
                }
            }
            "option_split" => {
                if let Some(v) = b {
                    self.prefs.option_split = v;
                }
            }
            "split_controls" => {
                if let Some(v) = b {
                    self.prefs.split_controls = v;
                }
            }
            "backspace_back" => {
                if let Some(v) = b {
                    self.prefs.backspace_back = v;
                }
            }
            "escape_stops" => {
                if let Some(v) = b {
                    self.prefs.escape_stops = v;
                }
            }
            _ => {}
        }
        self.layout_webviews();
        self.push_chrome_state();
        self.save_all();
    }

    fn handle_page_message(&mut self, raw: &str) {
        let Ok(mut msg) = serde_json::from_str::<Value>(raw) else { return };
        let kind = msg.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let tab_id = msg.get("tabId").and_then(|v| v.as_str()).unwrap_or("").to_string();
        match kind.as_str() {
            "shortcut" => {
                let k = msg.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let sh = msg.get("shift").and_then(|v| v.as_bool()).unwrap_or(false);
                let al = msg.get("alt").and_then(|v| v.as_bool()).unwrap_or(false);
                self.handle_shortcut(k, sh, al);
            }
            "escapePressed" => self.handle_escape(),
            "storeInstall" => {
                // Only honour this from a tab that is actually on the Chrome Web Store, so
                // arbitrary sites can't trigger installs through the page IPC bridge.
                let on_store = self
                    .session
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .and_then(|t| url::Url::parse(&t.url).ok())
                    .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
                    .is_some_and(|h| h == "chromewebstore.google.com");
                if on_store {
                    if let Some(u) = msg.get("url").and_then(|v| v.as_str()) {
                        let u = u.to_string();
                        self.start_store_install(&u);
                    }
                }
            }
            "hoverLink" => {
                let url = msg.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let lit = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into());
                let _ = self.chrome_wv.evaluate_script(&format!(
                    "window.__setHoverLink && window.__setHoverLink({lit});"
                ));
            }
            "openSplitLink" => {
                if self.prefs.option_split {
                    if let Some(u) = msg.get("url").and_then(|v| v.as_str()) {
                        self.split_current_with_url(u);
                    }
                }
            }
            "peekLink" => {
                if let Some(u) = msg.get("url").and_then(|v| v.as_str()) {
                    self.open_peek(u);
                }
            }
            "pageContextMenu" => {
                let (cx, cy, cw, _) = self.card_logical_rect();
                let mut offset_x = cx;
                let sid = self.active_space_id();
                if let Some(sp) = self
                    .session
                    .splits
                    .iter()
                    .find(|s| s.space_id == sid && s.right_id == tab_id)
                {
                    let ratio = self.pending_split_ratio.unwrap_or(sp.ratio).clamp(0.2, 0.8);
                    let left_w = (cw * ratio - 5.0).max(20.0);
                    offset_x = cx + left_w + 10.0;
                }
                let local_x = msg.get("x").and_then(|v| v.as_f64()).unwrap_or(100.0);
                let local_y = msg.get("y").and_then(|v| v.as_f64()).unwrap_or(100.0);
                let tab = self.session.tabs.iter().find(|t| t.id == tab_id);
                let can_back = tab.map(|t| t.can_go_back).unwrap_or(false);
                let can_fwd = tab.map(|t| t.can_go_forward).unwrap_or(false);
                let reader = tab.map(|t| t.reader_mode).unwrap_or(false);

                if let Some(obj) = msg.as_object_mut() {
                    obj.insert("x".into(), json!((offset_x + local_x).round()));
                    obj.insert("y".into(), json!((cy + local_y).round()));
                    obj.insert("canBack".into(), json!(can_back));
                    obj.insert("canForward".into(), json!(can_fwd));
                    obj.insert("readerMode".into(), json!(reader));
                }
                self.pending_page_ctx = Some(msg);

                if self.tab_wvs.contains_key(&tab_id) {
                    let seq = self.next_preview_seq(PendingPreview::PageContextMenu);
                    if let Some(wv) = self.tab_wvs.get(&tab_id) {
                        capture_preview_async(
                            wv,
                            self.proxy.clone(),
                            PreviewPurpose::OverlayBackdrop(seq),
                        );
                    }
                }
            }
            "credentialCapture" => {
                if !self.prefs.saves_passwords {
                    return;
                }
                let host = msg
                    .get("host")
                    .and_then(|v| v.as_str())
                    .map(normalize_host)
                    .unwrap_or_default();
                let user = msg.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let pass = msg.get("password").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if !host.is_empty() && !pass.is_empty() {
                    let exists = self
                        .credentials
                        .iter()
                        .any(|c| c.host == host && c.username == user && c.password == pass);
                    if !exists {
                        self.pending_credential = Some((host.clone(), user, pass));
                        let lit = serde_json::to_string(&host).unwrap_or_else(|_| "\"\"".into());
                        let _ = self.chrome_wv.evaluate_script(&format!(
                            "window.__showPasswordOffer && window.__showPasswordOffer({lit});"
                        ));
                    }
                }
            }
            "inputAnchor" => {
                let kind = msg.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let host = msg
                    .get("host")
                    .and_then(|v| v.as_str())
                    .map(normalize_host)
                    .unwrap_or_default();
                let mut items: Vec<Value> = Vec::new();
                if matches!(kind, "password" | "username" | "email") && self.prefs.fills_passwords {
                    for cred in self.credentials.iter().filter(|c| c.host == host || host.is_empty()) {
                        items.push(json!({
                            "kind": "password",
                            "refId": cred.id,
                            "title": cred.username,
                            "subtitle": format!("Saved password · {}", cred.host),
                        }));
                    }
                }
                if matches!(kind, "name" | "email" | "phone" | "street" | "city" | "zip" | "state" | "country")
                    && self.prefs.fills_contacts
                    && !self.contact.is_empty()
                {
                    let sub = if !self.contact.email.is_empty() {
                        self.contact.email.clone()
                    } else {
                        self.contact.phone.clone()
                    };
                    items.push(json!({
                        "kind": "contact",
                        "refId": "me",
                        "title": if self.contact.name.is_empty() { "Fill Contact Details".into() } else { self.contact.name.clone() },
                        "subtitle": sub,
                    }));
                }
                if kind.starts_with("card") && self.prefs.fills_cards {
                    for card in &self.cards {
                        items.push(json!({
                            "kind": "card",
                            "refId": card.id,
                            "title": format!("{} •••• {}", card.network, card.last4),
                            "subtitle": format!("{} · {}/{}", card.holder, card.exp_month, card.exp_year),
                        }));
                    }
                }
                self.active_autofill_items = items.clone();
                let items_json = serde_json::to_string(&items).unwrap_or_else(|_| "[]".into());
                if let Some(wv) = self.tab_wvs.get(&tab_id) {
                    let _ = wv.evaluate_script(&format!(
                        "window.__siftShowAccountCard && window.__siftShowAccountCard({items_json});"
                    ));
                }
            }
            "inputAnchorClear" => {
                self.active_autofill_items.clear();
                if let Some(wv) = self.tab_wvs.get(&tab_id) {
                    let _ = wv.evaluate_script(
                        "window.__siftShowAccountCard && window.__siftShowAccountCard(null);",
                    );
                }
            }
            "fillAccountItem" => {
                let kind = msg.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let ref_id = msg.get("refId").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(wv) = self.tab_wvs.get(&tab_id) {
                    match kind {
                        "password" => {
                            if let Some(cred) = self.credentials.iter().find(|c| c.id == ref_id) {
                                let u = serde_json::to_string(&cred.username).unwrap_or_else(|_| "\"\"".into());
                                let p = serde_json::to_string(&cred.password).unwrap_or_else(|_| "\"\"".into());
                                let _ = wv.evaluate_script(&format!(
                                    "window.__siftFillCredential && window.__siftFillCredential({u}, {p});"
                                ));
                            }
                        }
                        "contact" => {
                            let cjson = serde_json::to_string(&self.contact).unwrap_or_else(|_| "{}".into());
                            let _ = wv.evaluate_script(&format!(
                                "window.__siftFillContact && window.__siftFillContact({cjson});"
                            ));
                        }
                        "card" => {
                            if let Some(card) = self.cards.iter().find(|c| c.id == ref_id) {
                                let cjson = serde_json::to_string(card).unwrap_or_else(|_| "{}".into());
                                let _ = wv.evaluate_script(&format!(
                                    "window.__siftFillCard && window.__siftFillCard({cjson});"
                                ));
                            }
                        }
                        _ => {}
                    }
                }
            }
            "findResult" => {
                let count = msg.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                self.find_count = count;
                self.push_chrome_state();
            }
            "dirtyInput" => {
                if let Some(t) = self.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                    t.has_dirty_input = true;
                }
            }
            "veilCopy" => {
                if let Some(t) = msg.get("text").and_then(|v| v.as_str()) {
                    if t.len() <= 4000 {
                        copy_to_clipboard(t);
                    }
                }
            }
            "veilHide" => {
                if let (Some(sel), Some(label)) = (
                    msg.get("selector").and_then(|v| v.as_str()),
                    msg.get("label").and_then(|v| v.as_str()),
                ) {
                    let host = self
                        .session
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .and_then(|t| t.host());
                    if let Some(h) = host {
                        let print = msg
                            .get("print")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string);
                        let veil = Veil {
                            selector: sel.to_string(),
                            label: label.to_string(),
                            note: None,
                            print,
                            family: None,
                            shape: None,
                            date: Utc::now(),
                            xpath: msg
                                .get("xpath")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string),
                        };
                        let list = self.hidden.entry(h.clone()).or_default();
                        if !list.iter().any(|v| v.selector == veil.selector) {
                            list.push(veil);
                        }
                        self.reapply_curtain_on_active(&h);
                        self.save_all();
                        let shown: String = sel.chars().take(90).collect();
                        self.show_toast(&format!("Hid {label} - {shown}"));
                    }
                }
            }
            _ => {}
        }
    }

    fn on_wake_tick(&mut self) {
        let now = Utc::now().timestamp();
        let active_id = self.active_tab_id();
        let space_id = self.active_space_id();

        let mut changed_mem = false;
        if !self.fullscreen && self.prefs.shows_tab_memory {
            for tab in &mut self.session.tabs {
                if let Some(wv) = self.tab_wvs.get(&tab.id) {
                    if let Some(mb) = query_renderer_memory_mb(wv) {
                        let prev = tab.memory_mb.unwrap_or(-99.0);
                        if (mb - prev).abs() >= 4.0 {
                            tab.memory_mb = Some(mb);
                            changed_mem = true;
                        }
                    }
                } else if tab.memory_mb.is_some() {
                    tab.memory_mb = None;
                    changed_mem = true;
                }
            }
        }

        if let Some(wait) = self.prefs.sleep_choice.wait_secs() {
            let split_partner = active_id.as_ref().and_then(|aid| {
                self.session.splits.iter().find_map(|s| {
                    if &s.left_id == aid {
                        Some(s.right_id.clone())
                    } else if &s.right_id == aid {
                        Some(s.left_id.clone())
                    } else {
                        None
                    }
                })
            });

            let to_sleep: Vec<String> = self
                .session
                .tabs
                .iter()
                .filter(|t| {
                    t.is_live
                        && active_id.as_deref() != Some(t.id.as_str())
                        && split_partner.as_deref() != Some(t.id.as_str())
                        && !(t.pinned && t.space_id == space_id)
                        && !t.playing_audio
                        && !t.has_dirty_input
                        && !t.awake_pinned
                        && !t
                            .host()
                            .map(|h| self.prefs.awake_sites.contains(&h))
                            .unwrap_or(false)
                        && (now - t.last_touched) >= wait as i64
                })
                .map(|t| t.id.clone())
                .collect();
            for tid in to_sleep {
                self.sleep_tab(&tid);
            }
        }

        if let Some(life) = self.prefs.tab_life.secs() {
            let pid = self.active_profile_id();
            let to_close: Vec<String> = self
                .session
                .tabs
                .iter()
                .filter(|t| {
                    !t.pinned
                        && !t.private
                        && !t.playing_audio
                        && active_id.as_deref() != Some(t.id.as_str())
                        && (now - t.last_touched) >= life as i64
                })
                .map(|t| t.id.clone())
                .collect();
            for tid in to_close {
                if let Some(tab) = self.session.tabs.iter().find(|t| t.id == tid).cloned() {
                    if !tab.is_blank() {
                        self.session.archived_tabs.insert(
                            0,
                            ArchivedTab {
                                id: Uuid::new_v4().to_string(),
                                title: tab.display_title(),
                                url: tab.url.clone(),
                                space_id: tab.space_id.clone(),
                                profile_id: pid.clone(),
                                archived_at: now,
                            },
                        );
                    }
                }
                self.close_tab(&tid);
            }
            prune_archived_tabs(&mut self.session.archived_tabs, now);
        }

        // Refresh Live RSS folders every 15 minutes
        for f in &mut self.session.pin_folders {
            if let Some(feed_url) = &f.feed_url {
                if now - f.last_checked >= 900 {
                    f.last_checked = now;
                    fetch_rss_feed_async(f.id.clone(), feed_url.clone(), self.proxy.clone());
                }
            }
        }

        if changed_mem && self.prefs.shows_tab_memory {
            self.push_chrome_state();
        }
        self.trim_ram_if_idle(false);
    }
    fn schedule_verify(&self, stage: u8, delay_ms: u64) {
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(delay_ms));
            let _ = proxy.send_event(EngineEvent::VerifyStep(stage));
        });
    }

    fn run_verify_step(&mut self, stage: u8) {
        if stage >= 100 {
            self.run_record_step(stage);
            return;
        }
        let Some(dir) = self.verify_dir.clone() else { return };
        let cap = |wv: &WebView, name: &str| {
            let p = dir.join(name).to_string_lossy().to_string();
            capture_preview_async(wv, self.proxy.clone(), PreviewPurpose::VerifyFile(p));
        };
        match stage {
            1 => {
                // Page 1 of 4-page Welcome rendered INSIDE browser workspace (NO popup modal!) + Traffic Lights + Zero Emojis
                let _ = self.chrome_wv.evaluate_script(r#"
                    (function(){
                      const tl = document.querySelectorAll('#side-win-slot .tl');
                      const reds = getComputedStyle(tl[0] || document.body).backgroundColor;
                      const yellows = getComputedStyle(tl[1] || document.body).backgroundColor;
                      const greens = getComputedStyle(tl[2] || document.body).backgroundColor;
                      const wc = document.querySelector('#internal-page .welcome-card');
                      const r = wc ? wc.getBoundingClientRect() : {width:0,height:0};
                      const bd = document.getElementById('overlay-backdrop');
                      const hasMotion = typeof window.Motion === 'object' && typeof window.Motion.animate === 'function';
                      const txt = document.body.innerText || '';
                      let emojiCount = 0;
                      for (const ch of txt) {
                        const cp = ch.codePointAt(0);
                        if (cp >= 0x2600) emojiCount++;
                      }
                      const rectOf = (id) => { const e = document.getElementById(id); if (!e) return null; const q = e.getBoundingClientRect(); return {x:Math.round(q.x),y:Math.round(q.y),w:Math.round(q.width),h:Math.round(q.height)}; };
                      const elAt = (x,y) => { const e = document.elementFromPoint(x,y); return e ? (e.tagName + '#' + e.id + '.' + e.className) : 'null'; };
                      window.chrome.webview.postMessage(JSON.stringify({
                        action:'verifyReport', stage:'welcome_p1',
                        tlCount: tl.length, tlColors:[reds, yellows, greens],
                        welcomeInTab: !!wc,
                        popupModalShown: !!(bd && bd.classList.contains('shown')),
                        hasMotionLib: hasMotion,
                        welcomeRect: {w: Math.round(r.width), h: Math.round(r.height)},
                        domEmojiCount: emojiCount,
                        appCls: document.getElementById('app').className,
                        rects: { ts: rectOf('top-strip'), sb: rectOf('sidebar'), sw: rectOf('stage-wrap'), cs: rectOf('card-shell') },
                        hitTop: elAt(200, 20), hitMid: elAt(400, 200)
                      }));
                    })();
                "#);
                cap(&self.chrome_wv, "01_welcome_p1.png");
                self.schedule_verify(2, 500);
            }
            2 => {
                // Advance to Welcome Page 3 ("Two ways to hold it" + Wireframe cards + Set Up Like Arc)
                let _ = self.chrome_wv.evaluate_script(r#"
                    welcomeStep = 2;
                    if (STATE) renderInternalWorkspace('welcome', STATE);
                "#);
                self.schedule_verify(3, 450);
            }
            3 => {
                let _ = self.chrome_wv.evaluate_script(r#"
                    (function(){
                      const cards = document.querySelectorAll('#internal-page .wire-card').length;
                      const wcSegs = Array.from(document.querySelectorAll('#internal-page .seg button')).filter(b => b.textContent === 'Mac' || b.textContent === 'Windows').length;
                      window.chrome.webview.postMessage(JSON.stringify({
                        action:'verifyReport', stage:'welcome_p3',
                        wireCards: cards,
                        windowControlChoices: wcSegs
                      }));
                    })();
                "#);
                cap(&self.chrome_wv, "02_welcome_p3.png");
                self.schedule_verify(4, 450);
            }
            4 => {
                // Finish Welcome -> Blank Home with Painting canvas + Glass + SmoothUI FaviconSearch + hover X
                self.prefs.welcomed = true;
                self.prefs.onboard_rev = crate::prefs::CURRENT_ONBOARD_REV;
                self.prefs.glass = true;
                self.prefs.home_theme = crate::prefs::HomeThemeKind::Painting;
                self.prefs.home_tuning.painting_preset = "lilies".into();
                let welcome_ids: Vec<String> = self
                    .session
                    .tabs
                    .iter()
                    .filter(|t| t.url.starts_with("sift://welcome"))
                    .map(|t| t.id.clone())
                    .collect();
                for wid in welcome_ids {
                    self.navigate_tab(&wid, "");
                }
                self.history.insert(
                    0,
                    HistoryEntry {
                        title: "Example Search Query".into(),
                        url: "https://www.google.com/search?q=sift+browser".into(),
                        visited_at: Utc::now(),
                        visits: 2,
                    },
                );
                self.history.insert(
                    1,
                    HistoryEntry {
                        title: "Gmail Sign In".into(),
                        url: "https://accounts.google.com/signin".into(),
                        visited_at: Utc::now(),
                        visits: 1,
                    },
                );
                apply_dwm_window_style(&self.main_window, self.effective_dark(), true);
                set_chrome_transparent(&self.chrome_wv, true, self.effective_dark());
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(5, 550);
            }
            5 => {
                let _ = self.chrome_wv.evaluate_script(r#"
                    (function(){
                      const hi = document.getElementById('home-input');
                      if (hi) { hi.focus(); hi.value = 'g'; }
                      post({action:'querySuggestions', target:'home', query:'g'});
                      setTimeout(function(){
                        const hc = document.getElementById('home-canvas');
                        const sugs = document.querySelectorAll('#home-suggestions .sug-del').length;
                        const marks = document.querySelectorAll('#home-suggestions mark').length;
                        window.chrome.webview.postMessage(JSON.stringify({
                          action:'verifyReport', stage:'glass_home_history',
                          homeShown: !!(hc && hc.classList.contains('shown')),
                          glassActive: document.getElementById('app').classList.contains('glass-mode'),
                          historyDeleteBtnCount: sugs,
                          highlightedMarkCount: marks
                        }));
                      }, 180);
                    })();
                "#);
                cap(&self.chrome_wv, "03_glass_home_history.png");
                self.schedule_verify(6, 550);
            }
            6 => {
                // Open VS Code-style Settings workspace tab -> Appearance, then test Item-Level Search ("accent")
                self.open_settings_section("appearance");
                self.schedule_verify(7, 500);
            }
            7 => {
                let _ = self.chrome_wv.evaluate_script(r#"
                    (function(){
                      const ip = document.getElementById('internal-page');
                      const sc = ip ? ip.querySelector('.s-content') : null;
                      if (sc) sc.scrollTop = 240;
                      const beforeScroll = sc ? sc.scrollTop : 0;
                      togglePref('roomy_tabs', !STATE.prefs.roomy_tabs);
                      setTimeout(function(){
                        const scAfter = document.querySelector('#internal-page .s-content');
                        const afterScroll = scAfter ? scAfter.scrollTop : -1;
                        togglePref('roomy_tabs', false);
                        const rails = ip ? ip.querySelectorAll('.s-nav-row').length : 0;
                        const txt = ip ? (ip.innerText || '') : '';
                        let emojiCount = 0;
                        for (const ch of txt) { if (ch.codePointAt(0) >= 0x2600) emojiCount++; }
                        settingsQuery = 'accent';
                        refreshSettingsView();
                        const filteredRows = ip ? ip.querySelectorAll('.s-content .s-row').length : 0;
                        window.chrome.webview.postMessage(JSON.stringify({
                          action:'verifyReport', stage:'settings_workspace_search',
                          internalShown: !!(ip && ip.classList.contains('shown')),
                          sectionCount: rails,
                          settingsEmojiCount: emojiCount,
                          settingsScrollBefore: beforeScroll,
                          settingsScrollAfter: afterScroll,
                          filteredAccentRowCount: filteredRows,
                          hasAiOrDevText: /\b(DevTools|WebView2|DPAPI|CRX3|ChatGPT|OpenRouter)\b/i.test(txt)
                        }));
                      }, 220);
                    })();
                "#);
                cap(&self.chrome_wv, "04_settings_search.png");
                self.schedule_verify(8, 650);
            }
            8 => {
                // Clear Settings Search and inspect Spaces & Accounts (Gmail Sign-In + Create Account + Profiles)
                let _ = self.chrome_wv.evaluate_script(r#"
                    settingsQuery = '';
                    settingsPage = 'spaces';
                    refreshSettingsView();
                "#);
                self.schedule_verify(9, 450);
            }
            9 => {
                cap(&self.chrome_wv, "05_settings_spaces_accounts.png");
                self.schedule_verify(10, 450);
            }
            10 => {
                // Navigate to live login page + open inline Site Strip + test Floating Account Card + Clean Context Menu
                self.site_strip_open = true;
                self.credentials.push(Credential {
                    id: "verify-cred".into(),
                    host: "example.com".into(),
                    username: "demo@sift.app".into(),
                    password: "secret".into(),
                    updated_at: Utc::now(),
                });
                let html_page = "data:text/html;charset=utf-8,%3C!doctype%20html%3E%3Chtml%3E%3Cbody%20style='font-family:sans-serif;padding:48px;background:%23fafafa;color:%23222'%3E%3Ch1%3ESift%20Browser%20Verification%3C/h1%3E%3Cform%3E%3Cinput%20type='email'%20placeholder='Email'%20style='padding:8px;width:260px'%3E%3Cbr%3E%3Cbr%3E%3Cinput%20type='password'%20placeholder='Password'%20style='padding:8px;width:260px'%3E%3C/form%3E%3Carticle%3E%3Cp%3ESift%20runs%20quietly%20on%20Windows%20with%20minimal%20memory%20and%20Search%20calmness.%3C/p%3E%3C/article%3E%3C/body%3E%3C/html%3E";
                if let Some(aid) = self.active_tab_id() {
                    self.navigate_tab(&aid, html_page);
                }
                self.schedule_verify(11, 1000);
            }
            11 => {
                // Verify inline site strip visible + focus email input
                let _ = self.chrome_wv.evaluate_script(r#"
                    (function(){
                      const st = document.getElementById('site-strip');
                      window.chrome.webview.postMessage(JSON.stringify({
                        action:'verifyReport', stage:'inline_site_strip',
                        siteStripShown: !!(st && st.classList.contains('shown'))
                      }));
                    })();
                "#);
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        let _ = wv.evaluate_script(r#"
                            var inp = document.querySelector('input[type="email"]');
                            if (inp) { inp.focus(); }
                        "#);
                    }
                }
                self.schedule_verify(12, 450);
            }
            12 => {
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        cap(wv, "06_account_autofill.png");
                    }
                }
                self.schedule_verify(13, 350);
            }
            13 => {
                if let Some(aid) = self.active_tab_id() {
                    if let Some(wv) = self.tab_wvs.get(&aid) {
                        let _ = wv.evaluate_script(r#"
                            window.__siftShowAccountCard && window.__siftShowAccountCard(null);
                            document.body.dispatchEvent(new MouseEvent('contextmenu', {
                                bubbles: true, cancelable: true, clientX: 280, clientY: 180
                            }));
                        "#);
                    }
                }
                self.schedule_verify(14, 650);
            }
            14 => {
                let _ = self.chrome_wv.evaluate_script(r#"
                    (function(){
                      const m = document.getElementById('ctx-menu');
                      window.chrome.webview.postMessage(JSON.stringify({
                        action:'verifyReport', stage:'page_ctx',
                        ctxShown: m.classList.contains('shown'),
                        itemCount: m.querySelectorAll('.ctx-item').length,
                        hasInspect: (m.innerText || '').includes('Inspect Element'),
                        hasSnap: document.getElementById('card-snap').style.display === 'block'
                      }));
                    })();
                "#);
                cap(&self.chrome_wv, "07_page_ctx.png");
                self.schedule_verify(15, 500);
            }
            15 => {
                // Fold sidebar cleanly to icons rail (Search 1/6 screenshot: vertical stack of traffic lights + icons!)
                self.handle_escape();
                self.site_strip_open = false;
                self.prefs.fold_to_icons = true;
                if !self.prefs.sidebar_folded {
                    self.toggle_sidebar_animated();
                }
                self.schedule_verify(16, 450);
            }
            16 => {
                let _ = self.chrome_wv.evaluate_script(r#"
                    (function(){
                      const sb = document.getElementById('sidebar');
                      const sbRect = sb ? sb.getBoundingClientRect() : null;
                      const visibleSections = Array.from(document.querySelectorAll('#sidebar .section-bar')).filter(el => getComputedStyle(el).display !== 'none').length;
                      const tabRows = Array.from(document.querySelectorAll('#sidebar .tab-row'));
                      const clippedTabs = sbRect ? tabRows.filter(el => {
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && (r.left < sbRect.left - 1 || r.right > sbRect.right + 1);
                      }).length : -1;
                      window.chrome.webview.postMessage(JSON.stringify({
                        action:'verifyReport', stage:'folded_icons_rail',
                        iconsOnlyActive: !!(sb && sb.classList.contains('icons-only')),
                        visibleSectionBars: visibleSections,
                        clippedTabRows: clippedTabs
                      }));
                    })();
                "#);
                cap(&self.chrome_wv, "08_folded_sidebar.png");
                self.schedule_verify(17, 450);
            }
            17 => {
                // Verify duplicate blank New Tabs, Middle-click tab close, and Windows button mode
                let start_tabs = self.session.tabs.len();
                self.open_new_tab("", None, false, true);
                let after_first_blank = self.session.tabs.len();
                self.open_new_tab("", None, false, true);
                let after_dup_blank = self.session.tabs.len();
                self.prefs.tabs_layout = TabsLayout::Top;
                self.prefs.window_controls = WindowControlsStyle::Windows;
                self.prefs.sidebar_folded = false;
                self.layout_webviews();
                self.push_chrome_state();
                self.verify_log.push(json!({
                    "stage": "new_tab_duplication",
                    "startTabs": start_tabs,
                    "afterFirstBlank": after_first_blank,
                    "afterSecondBlank": after_dup_blank,
                }));
                self.schedule_verify(18, 450);
            }
            18 => {
                let _ = self.chrome_wv.evaluate_script(r#"
                    (function(){
                      const wcBtns = document.querySelectorAll('#top-win-right .wc-btn').length;
                      const beforeMid = STATE ? STATE.tabs.length : 0;
                      const tabs = document.querySelectorAll('#top-tabs-row .top-tab[data-tab-id]');
                      const target = tabs[tabs.length - 1];
                      if (target) {
                        target.dispatchEvent(new MouseEvent('auxclick', { button: 1, bubbles: true, cancelable: true }));
                      }
                      setTimeout(function(){
                        const afterMid = STATE ? STATE.tabs.length : 0;
                        window.chrome.webview.postMessage(JSON.stringify({
                          action:'verifyReport', stage:'win_controls_and_middle_close',
                          topWinBtnsRight: wcBtns,
                          tabsBeforeMiddleClick: beforeMid,
                          tabsAfterMiddleClick: afterMid
                        }));
                      }, 220);
                    })();
                "#);
                cap(&self.chrome_wv, "09_top_windows_buttons.png");
                self.schedule_verify(19, 600);
            }
            19 => {
                let (tree_mb, tree_procs) = query_total_tree_memory_mb(Some(&self.chrome_wv));
                let report = json!({
                    "tabsCount": self.session.tabs.len(),
                    "downloadsCount": self.downloads.len(),
                    "profilesCount": self.session.profiles.len(),
                    "treeMemoryMb": (tree_mb * 10.0).round() / 10.0,
                    "treeProcessCount": tree_procs,
                    "steps": self.verify_log,
                });
                let _ = std::fs::write(
                    dir.join("verify_report.json"),
                    serde_json::to_string_pretty(&report).unwrap_or_default(),
                );
                std::process::exit(0);
            }
            90 => {
                self.prefs.welcomed = true;
                self.prefs.onboard_rev = crate::prefs::CURRENT_ONBOARD_REV;
                self.prefs.glass = true;
                self.prefs.home_theme = crate::prefs::HomeThemeKind::Off;
                self.prefs.tabs_layout = TabsLayout::Left;
                self.prefs.window_controls = WindowControlsStyle::Mac;
                if let Some(aid) = self.active_tab_id() {
                    self.navigate_tab(&aid, "");
                }
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(91, 450);
            }
            91 => {
                let p = dir.join("screenshot.png").to_string_lossy().to_string();
                capture_preview_async(&self.chrome_wv, self.proxy.clone(), PreviewPurpose::VerifyFile(p));
                self.schedule_verify(92, 450);
            }
            92 => {
                std::process::exit(0);
            }
            _ => {}
        }
    }
}

impl App {
    fn stage_visible_overlays(&self) -> Vec<(&WebView, u8, i32, i32)> {
        let mut out = Vec::new();
        let sf = self.main_window.scale_factor();
        let (cx, cy, cw, _ch) = self.card_logical_rect();
        if let Some(pwv) = &self.peek_wv {
            if self.overlay_mode.is_none() && !self.page_ctx_open {
                let pw = (cw * 0.82).max(240.0);
                let px = ((cx + (cw - pw) * 0.5) * sf).round() as i32;
                let py = ((cy + 14.0 + 36.0) * sf).round() as i32;
                out.push((pwv, 2, px, py));
                return out;
            }
        }
        let chrome_covers = self.overlay_mode.is_some()
            || self.page_ctx_open
            || self.peek_wv.is_some()
            || (self.morph_omni_open && self.morph_snap_ready);
        if chrome_covers {
            return out;
        }
        let Some(aid) = self.active_tab_id() else { return out };
        let space_id = self.active_space_id();
        let split = self.session.splits.iter().find(|s| {
            s.space_id == space_id && (s.left_id == aid || s.right_id == aid)
        }).cloned();
        if let Some(sp) = split {
            let ratio = self.pending_split_ratio.unwrap_or(sp.ratio).clamp(0.2, 0.8);
            let left_w = (cw * ratio - 5.0).max(20.0);
            let right_x = cx + left_w + 10.0;
            if let Some(wv) = self.tab_wvs.get(&sp.left_id) {
                out.push((wv, 0, (cx * sf).round() as i32, (cy * sf).round() as i32));
            }
            if let Some(wv) = self.tab_wvs.get(&sp.right_id) {
                out.push((wv, 1, (right_x * sf).round() as i32, (cy * sf).round() as i32));
            }
        } else if let Some(wv) = self.tab_wvs.get(&aid) {
            out.push((wv, 0, (cx * sf).round() as i32, (cy * sf).round() as i32));
        }
        out
    }

    fn capture_record_pair(&self, clip: String, idx: u32, t_ms: u64) {
        capture_preview_async(
            &self.chrome_wv,
            self.proxy.clone(),
            PreviewPurpose::RecordFrame { clip: clip.clone(), idx, t_ms },
        );
        for (wv, slot, px, py) in self.stage_visible_overlays() {
            capture_preview_async(
                wv,
                self.proxy.clone(),
                PreviewPurpose::RecordOverlay { clip: clip.clone(), idx, slot, px, py },
            );
        }
    }

    fn start_record_clip(&mut self, clip: &str) {
        if let Some(dir) = &self.record_dir {
            let cdir = dir.join(clip);
            let _ = std::fs::create_dir_all(&cdir);
            self.record_clip = clip.to_string();
            self.record_active = true;
            self.record_start = std::time::Instant::now();
            self.record_timestamps.clear();
            self.capture_record_pair(self.record_clip.clone(), 1, 0);
        }
    }

    fn finish_record_clip(&mut self) {
        self.record_active = false;
        let Some(dir) = &self.record_dir else { return };
        if self.record_clip.is_empty() || self.record_timestamps.is_empty() {
            return;
        }
        let mut sorted = self.record_timestamps.clone();
        sorted.sort_by_key(|(idx, _)| *idx);
        let cdir = dir.join(&self.record_clip);
        let mut concat = String::new();
        for w in sorted.windows(2) {
            let (idx, t0) = w[0];
            let (_, t1) = w[1];
            let dur = ((t1.saturating_sub(t0)).max(16) as f64) / 1000.0;
            concat.push_str(&format!("file 'f_{idx:05}.png'\nduration {dur:.4}\n"));
        }
        if let Some(&(last_idx, _)) = sorted.last() {
            concat.push_str(&format!("file 'f_{last_idx:05}.png'\nduration 0.1500\n"));
            concat.push_str(&format!("file 'f_{last_idx:05}.png'\n"));
        }
        let _ = std::fs::write(cdir.join("frames.txt"), concat);
    }

    fn run_record_step(&mut self, stage: u8) {
        match stage {
            // Clip 2: Command Bar (Ctrl+K) + slow typing + real favicons + navigate to clean page (2.5s holds)
            100 => {
                self.prefs.welcomed = true;
                self.prefs.onboard_rev = crate::prefs::CURRENT_ONBOARD_REV;
                self.prefs.glass = true;
                self.prefs.tabs_layout = TabsLayout::Left;
                self.prefs.window_controls = WindowControlsStyle::Mac;
                self.prefs.home_theme = crate::prefs::HomeThemeKind::Painting;
                self.prefs.home_tuning.painting_preset = "lilies".into();
                self.history.insert(0, HistoryEntry { title: "GitHub — Build software better".into(), url: "https://github.com/explore".into(), visited_at: Utc::now(), visits: 5 });
                self.history.insert(1, HistoryEntry { title: "GitHub Docs — Getting started".into(), url: "https://docs.github.com/".into(), visited_at: Utc::now(), visits: 3 });
                self.history.insert(2, HistoryEntry { title: "Google Search".into(), url: "https://www.google.com/".into(), visited_at: Utc::now(), visits: 2 });
                if let Some(aid) = self.active_tab_id() {
                    self.navigate_tab(&aid, "");
                }
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(101, 400);
            }
            101 => {
                self.start_record_clip("02_command_bar");
                self.schedule_verify(102, 2500);
            }
            102 => {
                let _ = self.chrome_wv.evaluate_script("const hi=document.getElementById('home-input'); if(hi){hi.focus();hi.value='g';} post({action:'querySuggestions',target:'home',query:'g'});");
                self.schedule_verify(103, 500);
            }
            103 => {
                let _ = self.chrome_wv.evaluate_script("const hi=document.getElementById('home-input'); if(hi){hi.focus();hi.value='gi';} post({action:'querySuggestions',target:'home',query:'gi'});");
                self.schedule_verify(104, 500);
            }
            104 => {
                let _ = self.chrome_wv.evaluate_script("const hi=document.getElementById('home-input'); if(hi){hi.focus();hi.value='git';} post({action:'querySuggestions',target:'home',query:'git'});");
                self.schedule_verify(105, 500);
            }
            105 => {
                let _ = self.chrome_wv.evaluate_script("const hi=document.getElementById('home-input'); if(hi){hi.focus();hi.value='github';} post({action:'querySuggestions',target:'home',query:'github'});");
                self.schedule_verify(106, 2800);
            }
            106 => {
                if let Some(aid) = self.active_tab_id() {
                    self.navigate_tab(&aid, "data:text/html;charset=utf-8,%3C!doctype%20html%3E%3Chtml%3E%3Cbody%20style='margin:0;font-family:Segoe%20UI,sans-serif;background:%23121316;color:%23f4f4f6;padding:64px%2080px'%3E%3Cdiv%20style='max-width:760px;margin:0%20auto'%3E%3Cdiv%20style='font-size:13px;color:%2360a5fa;font-weight:600;letter-spacing:.06em;text-transform:uppercase'%3EExplore%20Repositories%3C/div%3E%3Ch1%20style='font-size:40px;margin:10px%200%2016px'%3ESift%20Browser%20Demo%20Page%3C/h1%3E%3Cp%20style='font-size:17px;line-height:1.65;color:%23a1a1aa'%3EClean,%20fast%20navigation%20with%20zero%20clutter%20and%20native%20Windows%2011%20Mica%20chrome.%3C/p%3E%3C/div%3E%3C/body%3E%3C/html%3E");
                }
                self.schedule_verify(107, 2700);
            }
            107 => {
                self.finish_record_clip();
                // Clip 3: Morphing Layouts (Left -> Right -> Top -> Icons -> Windows buttons -> Mac buttons, 2.5s holds)
                self.prefs.home_theme = crate::prefs::HomeThemeKind::Gradient;
                self.prefs.home_tuning.gradient_a = "#E9B8A0".into();
                self.prefs.home_tuning.gradient_b = "#8E86B8".into();
                self.prefs.home_tuning.angle = 150.0;
                self.prefs.tabs_layout = TabsLayout::Left;
                self.prefs.window_controls = WindowControlsStyle::Mac;
                if let Some(aid) = self.active_tab_id() {
                    self.navigate_tab(&aid, "");
                }
                self.open_internal_tab("sift://bookmarks");
                self.open_new_tab("", None, false, true);
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(108, 500);
            }
            108 => {
                self.start_record_clip("03_morphing_layouts");
                self.schedule_verify(109, 2500);
            }
            109 => {
                self.prefs.tabs_layout = TabsLayout::Right;
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(110, 2600);
            }
            110 => {
                self.prefs.tabs_layout = TabsLayout::Top;
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(111, 2600);
            }
            111 => {
                self.prefs.tabs_layout = TabsLayout::Icons;
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(112, 2600);
            }
            112 => {
                self.prefs.tabs_layout = TabsLayout::Left;
                self.prefs.window_controls = WindowControlsStyle::Windows;
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(113, 2600);
            }
            113 => {
                self.prefs.window_controls = WindowControlsStyle::Mac;
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(114, 2600);
            }
            114 => {
                self.finish_record_clip();
                // Clip 5: Pre-network Shield Adblock OFF -> ON reload
                self.prefs.shielded = false;
                if let Ok(mut ctx) = self.filter_ctx.write() {
                    ctx.shield.enabled = false;
                }
                let ad_page = "data:text/html;charset=utf-8,%3C!doctype%20html%3E%3Chtml%3E%3Cbody%20style='margin:0;font-family:Segoe%20UI,sans-serif;background:%23fafafa;color:%2318181b;padding:42px%2064px'%3E%3Cdiv%20style='max-width:820px;margin:0%20auto'%3E%3Cdiv%20class='ad-banner'%20style='background:%23fee2e2;border:2px%20dashed%20%23ef4444;padding:18px;border-radius:10px;margin-bottom:22px;font-weight:700;color:%23b91c1c'%3ESPONSORED%20AD%20BANNER%20—%20CLICK%20HERE%20NOW%3C/div%3E%3Ch1%20style='font-size:34px;margin:0%200%2014px'%3EDaily%20Tech%20Chronicle%3C/h1%3E%3Cp%20style='font-size:16px;line-height:1.7;color:%233f3f46'%3EModern%20web%20apps%20should%20respect%20your%20attention%20and%20memory.%20Pre-network%20blocking%20stops%20trackers%20and%20ad%20slots%20before%20they%20ever%20render.%3C/p%3E%3Cdiv%20id='ad-sidebar'%20style='background:%23fef3c7;border:2px%20dashed%20%23d97706;padding:24px;border-radius:10px;margin-top:22px;font-weight:700;color:%2392400e'%3EPROMOTED%20TRACKING%20WIDGET%20(3rd-party%20ad%20slot)%3C/div%3E%3C/div%3E%3C/body%3E%3C/html%3E";
                if let Some(aid) = self.active_tab_id() {
                    self.navigate_tab(&aid, ad_page);
                }
                self.schedule_verify(115, 900);
            }
            115 => {
                self.start_record_clip("05_shield_adblock");
                self.schedule_verify(116, 3000);
            }
            116 => {
                self.prefs.shielded = true;
                if let Ok(mut ctx) = self.filter_ctx.write() {
                    ctx.shield.enabled = true;
                }
                self.push_chrome_state();
                let clean_page = "data:text/html;charset=utf-8,%3C!doctype%20html%3E%3Chtml%3E%3Cbody%20style='margin:0;font-family:Segoe%20UI,sans-serif;background:%23fafafa;color:%2318181b;padding:42px%2064px'%3E%3Cdiv%20style='max-width:820px;margin:0%20auto'%3E%3Cdiv%20style='display:inline-block;background:%23dcfce7;color:%23166534;padding:4px%2010px;border-radius:999px;font-size:12px;font-weight:600;margin-bottom:14px'%3EShield%20Active%20%E2%80%A2%20Ads%20Blocked%3C/div%3E%3Ch1%20style='font-size:34px;margin:0%200%2014px'%3EDaily%20Tech%20Chronicle%3C/h1%3E%3Cp%20style='font-size:16px;line-height:1.7;color:%233f3f46'%3EModern%20web%20apps%20should%20respect%20your%20attention%20and%20memory.%20Pre-network%20blocking%20stops%20trackers%20and%20ad%20slots%20before%20they%20ever%20render.%3C/p%3E%3C/div%3E%3C/body%3E%3C/html%3E";
                if let Some(aid) = self.active_tab_id() {
                    self.navigate_tab(&aid, clean_page);
                }
                self.schedule_verify(117, 3200);
            }
            117 => {
                self.finish_record_clip();
                // Clip 6: Focus Modes (Link Peek -> Split View + Divider -> Reader Mode -> Dusk)
                let article = "data:text/html;charset=utf-8,%3C!doctype%20html%3E%3Chtml%3E%3Cbody%20style='margin:0;font-family:Georgia,serif;background:%23ffffff;color:%2318181b;padding:48px%2072px'%3E%3Carticle%20style='max-width:680px;margin:0%20auto'%3E%3Ch1%20style='font-size:36px;margin-bottom:16px'%3EDesigning%20Calm%20Software%3C/h1%3E%3Cp%20style='font-size:18px;line-height:1.8;color:%233f3f46'%3ECalm%20software%20respects%20visual%20space%20and%20system%20memory.%20Link%20Peek,%20Split%20View,%20Reader%20Mode,%20and%20Dusk%20keep%20your%20reading%20flow%20unbroken.%3C/p%3E%3C/article%3E%3C/body%3E%3C/html%3E";
                if let Some(aid) = self.active_tab_id() {
                    self.navigate_tab(&aid, article);
                }
                self.schedule_verify(118, 800);
            }
            118 => {
                self.start_record_clip("06_focus_modes");
                self.schedule_verify(119, 2500);
            }
            119 => {
                // Link Peek
                self.open_peek("data:text/html;charset=utf-8,%3C!doctype%20html%3E%3Chtml%3E%3Cbody%20style='margin:0;font-family:Segoe%20UI,sans-serif;background:%23f4f4f8;color:%2318181b;padding:36px%2048px'%3E%3Ch2%3ELink%20Peek%20Preview%3C/h2%3E%3Cp%20style='font-size:15px;line-height:1.6'%3EQuickly%20inspect%20any%20link%20over%20your%20current%20tab%20without%20losing%20place.%3C/p%3E%3C/body%3E%3C/html%3E");
                self.schedule_verify(120, 2700);
            }
            120 => {
                self.close_peek();
                // Split View
                let notes_id = self.open_new_tab("data:text/html;charset=utf-8,%3C!doctype%20html%3E%3Chtml%3E%3Cbody%20style='margin:0;font-family:Segoe%20UI,sans-serif;background:%23f8fafc;color:%2318181b;padding:36px'%3E%3Ch2%3ESplit%20View%20Notes%3C/h2%3E%3Cp%20style='line-height:1.6'%3ERead%20source%20material%20and%20take%20notes%20side%20by%20side%20with%20a%20live%20divider.%3C/p%3E%3C/body%3E%3C/html%3E", None, false, false);
                self.toggle_split_with(&notes_id);
                self.schedule_verify(121, 2500);
            }
            121 => {
                // Drag Split Divider
                self.pending_split_ratio = Some(0.62);
                self.layout_webviews();
                self.push_chrome_state();
                self.schedule_verify(122, 2200);
            }
            122 => {
                self.pending_split_ratio = None;
                let aid = self.active_tab_id().unwrap_or_default();
                self.session.splits.retain(|s| s.left_id != aid && s.right_id != aid);
                self.layout_webviews();
                self.push_chrome_state();
                // Reader Mode (Ctrl+Shift+R)
                self.handle_shortcut("r", true, false);
                self.schedule_verify(123, 2700);
            }
            123 => {
                self.handle_shortcut("r", true, false);
                // Dusk Dark Mode (Ctrl+Shift+D)
                self.handle_shortcut("d", true, false);
                self.schedule_verify(124, 2800);
            }
            124 => {
                self.finish_record_clip();
                // Clip 7: 12-Section Inline Settings + Search
                self.open_settings_section("appearance");
                self.schedule_verify(125, 600);
            }
            125 => {
                self.start_record_clip("07_settings_inline");
                self.schedule_verify(126, 2600);
            }
            126 => {
                let _ = self.chrome_wv.evaluate_script("const sc=document.querySelector('#internal-page .s-content'); if(sc) sc.scrollTo({top:280,behavior:'smooth'});");
                self.schedule_verify(127, 2500);
            }
            127 => {
                let _ = self.chrome_wv.evaluate_script("settingsQuery='accent'; refreshSettingsView();");
                self.schedule_verify(128, 2500);
            }
            128 => {
                self.prefs.accent_color = "blue".into();
                self.push_chrome_state();
                self.schedule_verify(129, 2500);
            }
            129 => {
                self.finish_record_clip();
                std::process::exit(0);
            }
            _ => {}
        }
    }
}

/// Opens a downloaded file (`open == true`) or reveals it selected in its folder.
/// Returns false when the file no longer exists. Paths are passed pre-quoted as one raw
/// argument, which is the form Explorer needs for names with spaces or commas.
fn open_download_path(path: &str, open: bool) -> bool {
    use std::os::windows::process::CommandExt;
    let norm = path.replace('/', "\\");
    if !Path::new(&norm).exists() {
        return false;
    }
    let mut cmd = std::process::Command::new("explorer.exe");
    if open {
        cmd.raw_arg(format!("\"{norm}\""));
    } else {
        cmd.raw_arg(format!("/select,\"{norm}\""));
    }
    cmd.spawn().is_ok()
}

fn copy_to_clipboard(text: &str) {
    let encoded = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    let _ = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            &format!("Set-Clipboard -Value {encoded}"),
        ])
        .spawn();
}

pub fn run(initial_url: Option<String>) {
    let verify_dir = initial_url
        .as_deref()
        .and_then(|s| s.strip_prefix("--self-verify="))
        .map(PathBuf::from);
    let shot_dir = initial_url
        .as_deref()
        .and_then(|s| s.strip_prefix("--shot="))
        .map(PathBuf::from);
    let record_dir = initial_url
        .as_deref()
        .and_then(|s| s.strip_prefix("--record-demo="))
        .map(PathBuf::from);
    let initial_url = if verify_dir.is_some() || shot_dir.is_some() || record_dir.is_some() {
        None
    } else {
        initial_url
    };

    let event_loop = EventLoopBuilder::<EngineEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let mut prefs: Preferences = store::load_json("settings.json");
    if prefs.onboard_rev < crate::prefs::CURRENT_ONBOARD_REV {
        prefs.welcomed = false;
    }
    let mut session: SessionFile = store::load_json("session.json");
    if session.spaces.is_empty() {
        session = SessionFile::default();
    }
    if prefs.starts_fresh {
        session.tabs.retain(|t| t.pinned);
        let sid = session.active_space_id.clone();
        let blank = Tab::new(&sid, "", false);
        let bid = blank.id.clone();
        session.tabs.push(blank);
        session.active_tab_by_space.insert(sid, bid);
    }
    for t in &mut session.tabs {
        t.is_live = false;
        t.loading = false;
        t.sleeping = !t.is_blank();
        t.memory_mb = None;
    }

    if let Some(u) = initial_url {
        let sid = session.active_space_id.clone();
        let t = Tab::new(&sid, &u, false);
        let tid = t.id.clone();
        session.tabs.push(t);
        session.active_tab_by_space.insert(sid, tid);
    }

    if session.profiles.is_empty() {
        session.profiles.push(Profile::personal());
    }
    prune_archived_tabs(&mut session.archived_tabs, Utc::now().timestamp());

    let active_pid = session
        .spaces
        .iter()
        .find(|s| s.id == session.active_space_id)
        .map(|s| s.profile_id.clone())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| session.active_profile_id.clone());

    let bookmarks: Vec<Bookmark> = store::load_json(&store::scoped_store_name("bookmarks", &active_pid));
    let history: Vec<HistoryEntry> = store::load_json(&store::scoped_store_name("history", &active_pid));
    let downloads: Vec<crate::state::DownloadItem> = store::load_json("downloads.json");
    let hidden: HashMap<String, Vec<Veil>> = store::load_json("hidden.json");
    let site_styles: HashMap<String, String> = store::load_json("styles.json");
    let contact: ContactCard = store::load_json("me.json");
    let extensions: Vec<ExtensionItem> = store::load_json("extensions.json");
    let ext_tombstones: Vec<String> = store::load_json("extension_tombstones.json");
    {
        // Remove folders of removed / superseded extensions while nothing has them open.
        let in_use: Vec<PathBuf> = extensions
            .iter()
            .filter(|e| !e.dir_path.is_empty())
            .map(|e| PathBuf::from(&e.dir_path))
            .collect();
        let managed_root = store::data_dir().join("extensions");
        store::cleanup_orphan_extension_dirs(&managed_root, &in_use);
        // Migration: folders unpacked by older builds still contain the Web Store `_metadata`
        // folder, which made every AddBrowserExtension call fail. Strip it from Sift-managed copies
        // (never from a user's own in-place unpacked folder).
        for dir in in_use.iter().filter(|d| d.starts_with(&managed_root)) {
            let _ = crate::crx::sanitize_unpacked_dir(dir);
        }
    }
    let credentials: Vec<Credential> = store::load_vault("vault.bin");
    let cards: Vec<PaymentCard> = store::load_vault("cards.bin");
    let browser_sources = Vec::new();
    let proxy_sources = proxy.clone();
    std::thread::spawn(move || {
        let sources = store::discover_browser_sources();
        let _ = proxy_sources.send_event(EngineEvent::SourcesReady(sources));
    });

    let env = create_shared_environment(
        &store::webview_data_dir(),
        prefs.gpu_mode,
        prefs.scrollbars_fade,
        prefs.waits_for_play,
    )
    .expect("Microsoft Edge WebView2 Runtime is required");

    let effective_dark = match prefs.look {
        Look::Light => false,
        Look::Dark => true,
        Look::System => store::windows_prefers_dark(),
    };

    let mut wb = WindowBuilder::new()
        .with_title("Sift")
        .with_min_inner_size(LogicalSize::new(560.0, 420.0))
        .with_decorations(false)
        .with_undecorated_shadow(true)
        .with_resizable(true)
        .with_visible(false);
    wb = if record_dir.is_some() {
        wb.with_inner_size(tao::dpi::PhysicalSize::new(1920, 1080))
    } else {
        wb.with_inner_size(LogicalSize::new(1240.0, 820.0))
    };
    let main_window = wb.build(&event_loop).expect("Failed to create main window");
    set_window_class_bg(&main_window, effective_dark);
    apply_dwm_window_style(&main_window, effective_dark, prefs.glass);

    let proxy_reveal = proxy.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(550));
        let _ = proxy_reveal.send_event(EngineEvent::RevealStartup);
    });

    let theme_image_shared = Arc::new(RwLock::new(prefs.home_tuning.image_path.clone()));
    let img_p1 = theme_image_shared.clone();

    let proxy_chrome = proxy.clone();
    let chrome_wv = WebViewBuilder::new()
        .with_environment(env.clone())
        .with_transparent(prefs.glass)
        .with_default_context_menus(false)
        .with_browser_accelerator_keys(false)
        .with_custom_protocol("sift".into(), move |_, req| {
            let p = img_p1.read().ok().and_then(|g| g.clone());
            ui::handle_custom_protocol(req, p.as_deref())
        })
        .with_url("sift://localhost/chrome")
        .with_bounds(App::make_rect(0.0, 0.0, 1240.0, 820.0))
        .with_ipc_handler(move |req| {
            let _ = proxy_chrome.send_event(EngineEvent::ChromeIpc {
                raw: req.body().clone(),
            });
        })
        .build_as_child(&main_window)
        .expect("Failed to create chrome UI");
    set_chrome_transparent(&chrome_wv, prefs.glass, effective_dark);
    set_preferred_color_scheme(
        &chrome_wv,
        if effective_dark { Look::Dark } else { Look::Light },
    );
    attach_accelerator_hook(&chrome_wv, proxy.clone());

    let filter_ctx = Arc::new(RwLock::new(FilterContext {
        shield: Shield::new(
            prefs.shielded,
            prefs.paused_shield_hosts.clone(),
            &prefs.custom_filters,
        ),
        sends_gpc: prefs.sends_privacy_signal,
        tab_urls: HashMap::new(),
    }));

    let _hotkey_manager = if prefs.launcher_on {
        GlobalHotKeyManager::new().ok().and_then(|mgr| {
            let hk = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
            let hk_id = hk.id();
            if mgr.register(hk).is_ok() {
                let proxy_hk = proxy.clone();
                GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
                    if ev.id == hk_id && ev.state == HotKeyState::Pressed {
                        let _ = proxy_hk.send_event(EngineEvent::GlobalHotkeyPressed);
                    }
                }));
                Some(mgr)
            } else {
                None
            }
        })
    } else {
        None
    };

    crate::shortcuts::rebuild(&prefs.shortcuts);
    crate::engine::spawn_foreground_watch(main_window.hwnd() as isize, proxy.clone());

    let proxy_timer = proxy.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        if proxy_timer.send_event(EngineEvent::WakeTick).is_err() {
            break;
        }
    });

    let mut app = App {
        main_window,
        chrome_wv,
        env,
        proxy,
        filter_ctx,
        tab_wvs: HashMap::new(),
        peek_wv: None,
        peek_url: None,
        prefs,
        session,
        bookmarks,
        history,
        downloads,
        hidden,
        site_styles,
        credentials,
        contact,
        cards,
        extensions,
        ext_tombstones,
        ext_synced_profiles: HashSet::new(),
        ext_sync_inflight: HashSet::new(),
        ext_sync_dirty: HashSet::new(),
        ext_announce: HashSet::new(),
        ext_ui: Vec::new(),
        ext_flyout_wv: None,
        ext_flyout_kind: None,
        ext_flyout_anchor: (0.0, 0.0, 0.0, 0.0),
        ext_flyout_size: (0.0, 0.0),
        list_engine: Arc::new(crate::filterlist::ListEngine::new()),
        closed_tabs: Vec::new(),
        recent_tab_ids: Vec::new(),
        overlay_mode: None,
        overlay_initial_text: String::new(),
        overlay_force_new_tab: false,
        overlay_target_tab_id: None,
        overlay_backdrop_snap: None,
        peek_backdrop_snap: None,
        find_open: false,
        find_count: 0,
        page_ctx_open: false,
        snap_painted: true,
        pending_page_ctx: None,
        pending_credential: None,
        active_autofill_items: Vec::new(),
        browser_sources,
        last_import_summary: None,
        arc_undo_snapshot: None,
        arc_report: None,
        preview_seq: 0,
        overlay_seq: 0,
        pending_previews: HashMap::new(),
        shortcut_capture: None,
        suggest_seq: 0,
        pending_suggest_target: HashMap::new(),
        last_local_suggestions: HashMap::new(),
        fullscreen: false,
        gpu_restart_needed: false,
        site_strip_open: false,
        morph_omni_open: false,
        morph_snap_ready: false,
        pending_split_ratio: None,
        anim_side_w: None,
        anim_start_w: 0.0,
        anim_target_w: 0.0,
        anim_step: 0,
        anim_gen: 0,
        theme_image_shared,
        window_revealed: false,
        last_ram_trim_ts: 0,
        verify_dir: verify_dir.or(shot_dir),
        verify_log: Vec::new(),
        record_dir,
        record_clip: String::new(),
        record_active: false,
        record_start: std::time::Instant::now(),
        record_timestamps: Vec::new(),
    };

    app.rebuild_ext_ui();
    for l in &mut app.prefs.filter_lists {
        l.busy = false;
    }
    app.build_filter_lists();
    app.refresh_stale_filter_lists();
    app.layout_webviews();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { window_id, event, .. } => {
                if window_id == app.main_window.id() {
                    match event {
                        WindowEvent::CloseRequested => {
                            app.save_all();
                            *control_flow = ControlFlow::Exit;
                        }
                        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                            app.layout_webviews();
                        }
                        _ => {}
                    }
                }
            }
            Event::UserEvent(ev) => match ev {
                EngineEvent::ChromeIpc { raw } => {
                    if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                        app.handle_ui_action(val);
                    }
                }
                EngineEvent::ExtFlyoutIpc { raw } => app.handle_ext_flyout_ipc(&raw),
                EngineEvent::RefocusPage => app.refocus_page(),
                EngineEvent::FilterListsFetched { done } => app.on_filter_lists_fetched(done),
                EngineEvent::FilterListsBuilt { engine, counts } => app.on_filter_lists_built(engine, counts),
                EngineEvent::PageMessage { raw } => app.handle_page_message(&raw),
                EngineEvent::Accelerator { vk, ctrl, shift, alt } => {
                    app.handle_vk_accelerator(vk, ctrl, shift, alt);
                }
                EngineEvent::PreviewReady { purpose, png_bytes } => match purpose {
                    PreviewPurpose::OverlayBackdrop(seq) => {
                        let data_url = encode_png_data_url(&png_bytes);
                        match app.pending_previews.remove(&seq) {
                            Some(PendingPreview::OverlayBackdrop) => {
                                if app.overlay_mode.is_some() && app.overlay_seq == seq {
                                    app.overlay_backdrop_snap = Some(data_url.clone());
                                    if let Some(t) = app.active_tab_mut() {
                                        t.preview_data = Some(data_url.clone());
                                    }
                                    let lit = serde_json::to_string(&data_url)
                                        .unwrap_or_else(|_| "\"\"".into());
                                    let _ = app.chrome_wv.evaluate_script(&format!(
                                        "window.__setOverlayBackdrop && window.__setOverlayBackdrop({lit});"
                                    ));
                                }
                            }
                            Some(PendingPreview::PageContextMenu) => {
                                if let Some(info) = app.pending_page_ctx.take() {
                                    if !app.page_ctx_open && app.overlay_mode.is_none() {
                                        app.snap_painted = false;
                                    }
                                    app.page_ctx_open = true;
                                    let snap_lit = serde_json::to_string(&data_url)
                                        .unwrap_or_else(|_| "\"\"".into());
                                    let _ = app.chrome_wv.evaluate_script(&format!(
                                        "window.__showPageContextMenu && window.__showPageContextMenu({info}, {snap_lit});"
                                    ));
                                    app.layout_webviews();
                                    let _ = app.chrome_wv.focus();
                                }
                            }
                            Some(PendingPreview::PeekBackdrop) => {
                                if app.peek_wv.is_some() {
                                    app.peek_backdrop_snap = Some(data_url.clone());
                                    let lit = serde_json::to_string(&data_url)
                                        .unwrap_or_else(|_| "\"\"".into());
                                    let _ = app.chrome_wv.evaluate_script(&format!(
                                        "window.__setPeekBackdrop && window.__setPeekBackdrop({lit});"
                                    ));
                                }
                            }
                            Some(PendingPreview::MorphBackdrop) => {
                                if app.morph_omni_open {
                                    app.morph_snap_ready = true;
                                    if let Some(t) = app.active_tab_mut() {
                                        t.preview_data = Some(data_url.clone());
                                    }
                                    let lit = serde_json::to_string(&data_url)
                                        .unwrap_or_else(|_| "\"\"".into());
                                    let _ = app.chrome_wv.evaluate_script(&format!(
                                        "window.__setPeekBackdrop && window.__setPeekBackdrop({lit});"
                                    ));
                                    app.layout_webviews();
                                }
                            }
                            None => {}
                        }
                    }
                    PreviewPurpose::TabThumbnail(tid) => {
                        let data_url = encode_png_data_url(&png_bytes);
                        if let Some(t) = app.session.tabs.iter_mut().find(|t| t.id == tid) {
                            t.preview_data = Some(data_url);
                        }
                    }
                    PreviewPurpose::SaveCapture { title } => {
                        let clean: String = title
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                            .take(36)
                            .collect();
                        let fname = format!("Sift-{clean}-{}.png", Utc::now().format("%Y%m%d-%H%M%S"));
                        let dir = PathBuf::from(&app.prefs.downloads_dir);
                        let _ = std::fs::create_dir_all(&dir);
                        let dest = dir.join(&fname);
                        if std::fs::write(&dest, &png_bytes).is_ok() {
                            app.downloads.insert(
                                0,
                                crate::state::DownloadItem {
                                    id: Uuid::new_v4().to_string(),
                                    filename: fname,
                                    url: app.active_tab().map(|t| t.url.clone()).unwrap_or_default(),
                                    save_path: dest.to_string_lossy().to_string(),
                                    received_bytes: png_bytes.len() as u64,
                                    total_bytes: png_bytes.len() as u64,
                                    state: "completed".into(),
                                    started_at: Utc::now(),
                                },
                            );
                            app.show_toast("Captured PNG to Downloads");
                            app.push_chrome_state();
                            app.save_all();
                        }
                    }
                    PreviewPurpose::VerifyFile(path) => {
                        let _ = std::fs::write(path, &png_bytes);
                    }
                    PreviewPurpose::RecordFrame { clip, idx, t_ms } => {
                        if let Some(dir) = &app.record_dir {
                            let fpath = dir.join(&clip).join(format!("f_{idx:05}.png"));
                            let _ = std::fs::write(fpath, &png_bytes);
                            if app.record_active && app.record_clip == clip {
                                app.record_timestamps.push((idx, t_ms));
                                let next_ms = app.record_start.elapsed().as_millis() as u64;
                                app.capture_record_pair(clip, idx + 1, next_ms);
                            }
                        }
                    }
                    PreviewPurpose::RecordOverlay { clip, idx, slot, px, py } => {
                        if let Some(dir) = &app.record_dir {
                            let cdir = dir.join(&clip);
                            let ov_path = cdir.join(format!("ov_{idx:05}_{slot}.png"));
                            let _ = std::fs::write(&ov_path, &png_bytes);
                            if let Ok(mut f) = std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(cdir.join("overlays.txt"))
                            {
                                use std::io::Write;
                                let _ = writeln!(f, "{idx} {slot} {px} {py}");
                            }
                        }
                    }
                },
                EngineEvent::SuggestionsReady { seq, items } => {
                    if let Some(target) = app.pending_suggest_target.remove(&seq) {
                        let mut sugs = app.last_local_suggestions.remove(&seq).unwrap_or_default();
                        for phrase in items {
                            if !sugs.iter().any(|s| s.title.eq_ignore_ascii_case(&phrase)) {
                                if let Some(url) = resolve_input(&phrase, &app.prefs, false) {
                                    sugs.push(Suggestion {
                                        kind: "search".into(),
                                        title: phrase,
                                        subtitle: format!("Search with {}", app.prefs.search_engine.title()),
                                        url,
                                        tab_id: None,
                                        command_id: None,
                                        shortcut: None,
                                    });
                                }
                            }
                        }
                        sugs.truncate(9);
                        app.push_suggestions(&target, &sugs);
                    }
                }
                EngineEvent::RssFeedReady { folder_id, items } => {
                    if let Some(f) = app.session.pin_folders.iter_mut().find(|f| f.id == folder_id)
                    {
                        f.feed_items = items;
                    }
                    app.push_chrome_state();
                }
                EngineEvent::SourcesReady(sources) => {
                    app.browser_sources = sources;
                    app.push_chrome_state();
                }
                EngineEvent::TabTitle { tab_id, title } => {
                    if let Some(t) = app.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.unread_count = extract_unread_count(&title);
                        t.title = title;
                    }
                    app.push_chrome_state();
                }
                EngineEvent::TabLoad { tab_id, started, url } => {
                    let mut record_hist: Option<(String, String)> = None;
                    let mut apply_host_zoom: Option<f64> = None;
                    let mut auto_translate = false;
                    if let Some(t) = app.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                        if !url.is_empty() && url != "about:blank" {
                            t.url = url.clone();
                        }
                        t.loading = started;
                        t.progress = if started { 0.45 } else { 1.0 };
                        if !started
                            && !t.private
                            && !t.url.is_empty()
                            && t.url != "about:blank"
                            && !t.is_internal()
                        {
                            record_hist = Some((t.url.clone(), t.display_title()));
                            if t.nav_history.last().map(|s| s.as_str()) != Some(&t.url) {
                                t.nav_history.push(t.url.clone());
                                if t.nav_history.len() > 15 {
                                    t.nav_history.remove(0);
                                }
                            }
                            if let Some(h) = t.host() {
                                if let Some(&z) = app.prefs.site_zooms.get(&h) {
                                    t.zoom = z;
                                    apply_host_zoom = Some(z);
                                }
                                if app.prefs.always_translate_hosts.contains(&h)
                                    && !t.url.contains("translate.google.")
                                    && !t.url.contains("translate.goog")
                                    && app.active_tab_id().as_deref() == Some(&tab_id)
                                {
                                    auto_translate = true;
                                }
                            }
                        }
                    }
                    if let Some(z) = apply_host_zoom {
                        if let Some(wv) = app.tab_wvs.get(&tab_id) {
                            set_zoom(wv, z);
                        }
                    }
                    if auto_translate {
                        app.translate_active_page();
                    }
                    if !started {
                        app.refresh_shield_css(&tab_id);
                        if let Some(fav) = app.tab_wvs.get(&tab_id).and_then(query_webview_favicon) {
                            if let Some(t) = app.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                                t.favicon_data = Some(fav);
                            }
                        }
                    }
                    if let Some((u, title)) = record_hist {
                        if let Some(h) = app.history.iter_mut().find(|h| h.url == u) {
                            h.title = title;
                            h.visited_at = Utc::now();
                            h.visits += 1;
                        } else {
                            app.history.insert(
                                0,
                                HistoryEntry {
                                    url: u,
                                    title,
                                    visited_at: Utc::now(),
                                    visits: 1,
                                },
                            );
                            if app.history.len() > 2500 {
                                app.history.truncate(2500);
                            }
                        }
                        app.save_all();
                    }
                    app.push_chrome_state();
                }
                EngineEvent::TabHistory { tab_id, url, can_back, can_forward } => {
                    if let Some(t) = app.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                        if !url.is_empty() && url != "about:blank" {
                            t.url = url;
                        }
                        t.can_go_back = can_back;
                        t.can_go_forward = can_forward;
                    }
                    app.push_chrome_state();
                }
                EngineEvent::TabAudio { tab_id, playing } => {
                    if let Some(t) = app.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.playing_audio = playing;
                    }
                    app.push_chrome_state();
                }
                EngineEvent::TabFavicon { tab_id, favicon_url } => {
                    if let Some(t) = app.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.favicon_data = Some(favicon_url);
                    }
                    app.push_chrome_state();
                }
                EngineEvent::TabFullscreen { fullscreen } => {
                    app.fullscreen = fullscreen;
                    let dark = app.effective_dark();
                    apply_dwm_window_style(&app.main_window, dark, app.prefs.glass && !fullscreen);
                    set_chrome_transparent(&app.chrome_wv, app.prefs.glass && !fullscreen, dark);
                    app.main_window.set_fullscreen(if fullscreen {
                        Some(tao::window::Fullscreen::Borderless(None))
                    } else {
                        None
                    });
                    app.layout_webviews();
                    app.push_chrome_state();
                }
                EngineEvent::OpenLinkInTab { url, space_id, background } => {
                    let opener = app.active_tab_id();
                    let new_tid = app.open_new_tab(&url, Some(&space_id), false, !background);
                    if let Some(t) = app.session.tabs.iter_mut().find(|t| t.id == new_tid) {
                        t.opener_id = opener;
                    }
                }
                EngineEvent::DownloadStarted { id, url, filename, save_path } => {
                    app.downloads.insert(
                        0,
                        crate::state::DownloadItem {
                            id,
                            filename: filename.clone(),
                            url,
                            save_path,
                            received_bytes: 0,
                            total_bytes: 0,
                            state: "in_progress".into(),
                            started_at: Utc::now(),
                        },
                    );
                    app.show_toast(&format!("Downloading {filename}"));
                    app.push_chrome_state();
                    app.save_all();
                }
                EngineEvent::DownloadFinished { url, path, success } => {
                    if let Some(d) = app
                        .downloads
                        .iter_mut()
                        .find(|d| d.url == url && d.state == "in_progress")
                    {
                        d.state = if success {
                            "completed".into()
                        } else {
                            "interrupted".into()
                        };
                        if let Some(p) = path {
                            d.save_path = p;
                        }
                    }
                    if success {
                        app.show_toast("Download saved");
                    }
                    app.push_chrome_state();
                    app.save_all();
                }
                EngineEvent::GlobalHotkeyPressed => {
                    app.main_window.set_focus();
                    app.open_morph_omni("", true);
                }
                EngineEvent::ExtensionInstallDone {
                    ext_id,
                    name,
                    version,
                    description,
                    dir_path,
                    store_url,
                    error,
                } => {
                    if let Some(err) = error {
                        app.show_toast(&err);
                    } else if !dir_path.is_empty() {
                        let info = crate::engine::ExtensionManifestInfo {
                            name: name.clone(),
                            version,
                            description,
                        };
                        app.upsert_extension(ext_id, info, Path::new(&dir_path), store_url);
                        app.activate_new_extensions(&name);
                    }
                }
                EngineEvent::ExtensionRegistered {
                    item_id,
                    profile_key,
                    native_id,
                    error,
                } => {
                    if let Some(ext) = app.extensions.iter_mut().find(|e| e.id == item_id) {
                        match error {
                            Some(err) => {
                                ext.last_error = Some(err.clone());
                                ext.loaded_profiles.retain(|p| p != &profile_key);
                                let name = ext.name.clone();
                                app.ext_announce.remove(&item_id);
                                app.show_toast(&format!("Couldn't load {name}: {err}"));
                            }
                            None => {
                                if !native_id.is_empty() {
                                    ext.native_id = native_id.clone();
                                }
                                ext.last_error = None;
                                if !ext.loaded_profiles.contains(&profile_key) {
                                    ext.loaded_profiles.push(profile_key);
                                }
                                let name = ext.name.clone();
                                // Re-installing a removed extension: don't purge it again.
                                app.ext_tombstones.retain(|t| t != &native_id);
                                if app.ext_announce.remove(&item_id) {
                                    app.show_toast(&format!("Installed extension {name}"));
                                }
                            }
                        }
                        app.rebuild_ext_ui();
                        app.push_overlay_state();
                        app.push_chrome_state();
                        app.save_all();
                    }
                }
                EngineEvent::ExtensionSyncDone { profile_key, error } => {
                    app.ext_sync_inflight.remove(&profile_key);
                    if let Some(err) = error {
                        app.show_toast(&format!("Extension sync failed: {err}"));
                    }
                    if app.ext_sync_dirty.remove(&profile_key) {
                        app.sync_extensions_for_profile(&profile_key);
                    }
                }
                EngineEvent::RevealStartup => app.reveal_window_once(),
                EngineEvent::WakeTick => app.on_wake_tick(),
                EngineEvent::AnimTick(anim_id) => app.step_animation(anim_id),
                EngineEvent::VerifyStep(st) => app.run_verify_step(st),
            },
            _ => {}
        }
    });
}
