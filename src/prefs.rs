use serde::{Deserialize, Serialize};

/// Light, dark, or following Windows' own theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    Light,
    Dark,
    #[default]
    System,
}

/// How WebView2 handles the GPU on Windows.
/// Defaults to Low (hardware 2D/video compositing without 3D shaders or MPO flicker) for smooth 60fps video and low RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GpuMode {
    Off,
    #[default]
    Low,
    On,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TabsLayout {
    Top,
    #[default]
    Left,
    Right,
    Icons,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WindowControlsStyle {
    #[default]
    Mac,
    Windows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AddressPlace {
    #[default]
    Side,
    Page,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AddressWidth {
    #[default]
    Small,
    Medium,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SleepChoice {
    Never,
    Later,
    #[default]
    Normal,
    Sooner,
}

impl SleepChoice {
    pub fn wait_secs(self) -> Option<u64> {
        match self {
            Self::Never => None,
            Self::Later => Some(2 * 60 * 60),
            Self::Normal => Some(30 * 60),
            Self::Sooner => Some(10 * 60),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TabLife {
    #[default]
    Never,
    Hours12,
    Hours24,
    Days7,
    Days30,
}

impl TabLife {
    pub fn secs(self) -> Option<u64> {
        match self {
            Self::Never => None,
            Self::Hours12 => Some(12 * 3600),
            Self::Hours24 => Some(24 * 3600),
            Self::Days7 => Some(7 * 86400),
            Self::Days30 => Some(30 * 86400),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NewTabPlace {
    #[default]
    Next,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GlyphMode {
    #[default]
    Icons,
    Letters,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HomeThemeKind {
    #[default]
    Off,
    Solid,
    Gradient,
    Painting,
    Image,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HomeTuning {
    pub intensity: f64,
    pub solid: String,
    pub gradient_a: String,
    pub gradient_b: String,
    pub angle: f64,
    pub painting_preset: String,
    pub image_path: Option<String>,
    pub behind_sidebar: bool,
}

impl Default for HomeTuning {
    fn default() -> Self {
        Self {
            intensity: 1.0,
            solid: "#E8DFD0".into(),
            gradient_a: "#E9B8A0".into(),
            gradient_b: "#8E86B8".into(),
            angle: 150.0,
            painting_preset: "lilies".into(),
            image_path: None,
            behind_sidebar: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SearchEngine {
    #[default]
    Google,
    DuckDuckGo,
    Bing,
    Ecosia,
    Startpage,
    Kagi,
    Brave,
    Qwant,
    Custom,
}

impl SearchEngine {
    pub fn title(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Bing => "Bing",
            Self::Ecosia => "Ecosia",
            Self::Startpage => "Startpage",
            Self::Kagi => "Kagi",
            Self::Brave => "Brave Search",
            Self::Qwant => "Qwant",
            Self::Custom => "Custom",
        }
    }

    pub fn template(self, custom: &str) -> String {
        match self {
            Self::Google => "https://www.google.com/search?q=%s".into(),
            Self::DuckDuckGo => "https://duckduckgo.com/?q=%s".into(),
            Self::Bing => "https://www.bing.com/search?q=%s".into(),
            Self::Ecosia => "https://www.ecosia.org/search?q=%s".into(),
            Self::Startpage => "https://www.startpage.com/sp/search?query=%s".into(),
            Self::Kagi => "https://kagi.com/search?q=%s".into(),
            Self::Brave => "https://search.brave.com/search?q=%s".into(),
            Self::Qwant => "https://www.qwant.com/?q=%s".into(),
            Self::Custom => {
                let t = custom.trim().replace("{searchTerms}", "%s");
                if t.contains("%s") && (t.starts_with("http://") || t.starts_with("https://")) {
                    t
                } else {
                    "https://www.google.com/search?q=%s".into()
                }
            }
        }
    }

    pub fn suggest_template(self, custom_suggest: &str) -> Option<String> {
        match self {
            Self::Google => Some("https://suggestqueries.google.com/complete/search?client=firefox&q=%s".into()),
            Self::DuckDuckGo => Some("https://duckduckgo.com/ac/?q=%s&type=list".into()),
            Self::Bing => Some("https://api.bing.com/osjson.aspx?query=%s".into()),
            Self::Brave => Some("https://search.brave.com/api/suggest?q=%s".into()),
            Self::Custom if custom_suggest.contains("%s") => Some(custom_suggest.to_string()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteKeyword {
    pub word: String,
    pub name: String,
    pub template: String,
}

pub const CURRENT_ONBOARD_REV: u32 = 3;

/// One subscribed filter list: a downloaded URL or a local file.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FilterListSub {
    pub id: String,
    pub name: String,
    /// http(s) address; empty for local-file lists.
    pub url: String,
    /// Local file path; empty for downloaded lists.
    pub file: String,
    pub enabled: bool,
    /// Part of the built-in catalogue (can be switched off but not removed).
    pub builtin: bool,
    /// Unix seconds of the last successful download / load.
    pub updated: i64,
    pub rules: usize,
    pub error: String,
    pub busy: bool,
}

/// Well-known public lists offered in settings. All start disabled.
pub fn default_filter_lists() -> Vec<FilterListSub> {
    const CATALOG: &[(&str, &str, &str)] = &[
        ("easylist", "EasyList", "https://easylist.to/easylist/easylist.txt"),
        ("easyprivacy", "EasyPrivacy", "https://easylist.to/easylist/easyprivacy.txt"),
        ("ublock-filters", "uBlock filters", "https://ublockorigin.github.io/uAssets/filters/filters.txt"),
        ("ublock-privacy", "uBlock privacy", "https://ublockorigin.github.io/uAssets/filters/privacy.txt"),
        ("ublock-badware", "uBlock badware risks", "https://ublockorigin.github.io/uAssets/filters/badware.txt"),
        ("adguard-base", "AdGuard Base", "https://filters.adtidy.org/extension/ublock/filters/2.txt"),
        ("fanboy-annoyance", "Fanboy Annoyances", "https://secure.fanboy.co.za/fanboy-annoyance.txt"),
    ];
    CATALOG
        .iter()
        .map(|(id, name, url)| FilterListSub {
            id: (*id).into(),
            name: (*name).into(),
            url: (*url).into(),
            builtin: true,
            ..Default::default()
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    // General & Performance
    pub welcomed: bool,
    pub onboard_rev: u32,
    pub confirm_quit: bool,
    pub starts_fresh: bool,
    pub downloads_dir: String,
    pub asks_where_to_save: bool,
    pub downloads_button_always: bool,
    pub gpu_mode: GpuMode,
    pub low_memory_mode: bool,
    pub sync_dir: Option<String>,
    pub handoff: bool,

    // Appearance & Customization
    pub look: Look,
    pub glass: bool,
    pub glass_clear: f64,
    pub glass_grain: f64,
    pub liquid_tabs: bool,
    pub accent_color: String,
    pub card_radius: f64,
    pub darkens_pages: bool,
    pub reader_look: Look,
    pub tabs_layout: TabsLayout,
    pub window_controls: WindowControlsStyle,
    pub side_width: f64,
    pub side_hides: bool,
    pub slides_column: bool,
    pub fold_to_icons: bool,
    pub fold_stays_put: bool,
    pub says_opened_behind: bool,
    pub narrows_to_icons: bool,
    pub narrowed: bool,
    pub sidebar_folded: bool,
    pub cards: bool,
    pub floating_column: bool,
    pub compact_strip: bool,
    pub nav_left: bool,
    pub address_shown: bool,
    pub address_place: AddressPlace,
    pub address_width: AddressWidth,
    pub scrollbars_fade: bool,
    pub loading_line: bool,
    pub roomy_tabs: bool,
    pub roomy_squares: bool,
    pub hides_back: bool,
    pub hides_forward: bool,
    pub hides_reload: bool,
    pub hides_new_tab_row: bool,
    pub hides_bookmarks_door: bool,
    pub hides_extensions_door: bool,
    pub hides_profile_door: bool,
    pub glyph: GlyphMode,
    pub high_contrast_text: bool,
    pub bookmarks_bar: bool,
    pub bookmarks_side: bool,
    pub bookmarks_icons_only: bool,
    pub bookmarks_new_tab_only: bool,
    pub reduce_animations: bool,

    // Themes
    pub home_theme: HomeThemeKind,
    pub home_tuning: HomeTuning,

    // Tabs
    pub new_tab_place: NewTabPlace,
    pub new_tabs_are_private: bool,
    pub new_tab_every_time: bool,
    pub lazy_tabs: bool,
    pub sleep_choice: SleepChoice,
    pub sleeps_self_saving: bool,
    pub dims_sleeping_tabs: bool,
    pub shows_tab_memory: bool,
    pub tab_life: TabLife,
    pub close_goes_back: bool,
    pub keep_window_after_last: bool,
    pub shows_tab_shortcuts: bool,
    pub shows_address_on_tab: bool,
    pub tab_click_renames: bool,
    pub clear_keeps_front: bool,
    pub floating_new_tab: bool,
    pub field_on_window: bool,
    pub new_tab_field_high: bool,
    pub home_tiles: bool,
    pub arc_tab_popup: bool,
    pub switcher_behind_first: bool,
    pub switcher_leaves_out_pins: bool,

    // Browsing
    pub search_engine: SearchEngine,
    pub custom_engine: String,
    pub custom_suggest: String,
    pub shift_engine: Option<SearchEngine>,
    pub shift_custom: String,
    pub engine_suggests: bool,
    pub return_takes_top: bool,
    pub keywords: Vec<SiteKeyword>,
    pub page_zoom: f64,
    pub waits_for_play: bool,
    pub sites_styles: bool,

    // Spaces, Pins & Profiles
    pub uses_spaces: bool,
    pub spaces_on_command: bool,
    pub space_buttons: bool,
    pub profiles_in_one_window: bool,
    pub lists_pins: bool,
    pub pin_colours: bool,
    pub pin_slash: bool,
    pub pin_links_new_tab: bool,
    pub pin_cross_deletes: bool,

    // Passwords & Forms
    pub saves_passwords: bool,
    pub fills_passwords: bool,
    pub passkeys_enabled: bool,
    pub unlock_before_fill: bool,
    pub fills_contacts: bool,
    pub fills_cards: bool,

    // Privacy
    pub shielded: bool,
    pub custom_filters: String,
    /// Subscribed filter lists (EasyList-style). Presets are listed but start disabled.
    pub filter_lists: Vec<FilterListSub>,
    /// Shortcut overrides: command id -> combo such as "Ctrl+Alt+T" (empty string = unbound).
    pub shortcuts: std::collections::HashMap<String, String>,
    pub paused_shield_hosts: Vec<String>,
    pub dusk_paused_everywhere: bool,
    pub dusk_sites: std::collections::HashMap<String, bool>,
    pub awake_sites: Vec<String>,
    pub removes_click_ids: bool,
    pub sends_privacy_signal: bool,
    pub tries_https_first: bool,

    // Browsing & Media Habits (Search features)
    pub swipe_back_closes_tab: bool,
    pub floating_video_on_leave: bool,
    pub links_small_window: bool,
    pub translate_lang: String,
    pub always_translate_hosts: Vec<String>,
    pub site_zooms: std::collections::HashMap<String, f64>,

    // Keyboard & Mouse
    pub peeks_links: bool,
    pub option_split: bool,
    pub split_controls: bool,
    pub tabs_drop_onto: bool,
    pub backspace_back: bool,
    pub escape_stops: bool,
    pub launcher_on: bool,
    pub launcher_key: String,
    pub launcher_in_app: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        let downloads = std::env::var("USERPROFILE")
            .map(|h| std::path::PathBuf::from(h).join("Downloads").to_string_lossy().to_string())
            .unwrap_or_else(|_| ".".into());

        Self {
            welcomed: false,
            onboard_rev: 0,
            confirm_quit: false,
            starts_fresh: false,
            downloads_dir: downloads,
            asks_where_to_save: false,
            downloads_button_always: false,
            gpu_mode: GpuMode::Low,
            low_memory_mode: true,
            sync_dir: None,
            handoff: true,

            look: Look::System,
            glass: true,
            glass_clear: 0.45,
            glass_grain: 0.35,
            liquid_tabs: true,
            accent_color: "mono".into(),
            card_radius: 10.0,
            darkens_pages: false,
            reader_look: Look::System,
            tabs_layout: TabsLayout::Left,
            window_controls: WindowControlsStyle::Mac,
            side_width: 232.0,
            side_hides: false,
            slides_column: false,
            fold_to_icons: false,
            fold_stays_put: false,
            says_opened_behind: true,
            narrows_to_icons: true,
            narrowed: false,
            sidebar_folded: false,
            cards: true,
            floating_column: false,
            compact_strip: false,
            nav_left: true,
            address_shown: true,
            address_place: AddressPlace::Side,
            address_width: AddressWidth::Small,
            scrollbars_fade: true,
            loading_line: true,
            roomy_tabs: false,
            roomy_squares: true,
            hides_back: false,
            hides_forward: false,
            hides_reload: false,
            hides_new_tab_row: false,
            hides_bookmarks_door: false,
            hides_extensions_door: false,
            hides_profile_door: false,
            glyph: GlyphMode::Icons,
            high_contrast_text: false,
            bookmarks_bar: false,
            bookmarks_side: false,
            bookmarks_icons_only: false,
            bookmarks_new_tab_only: false,
            reduce_animations: false,

            home_theme: HomeThemeKind::Off,
            home_tuning: HomeTuning::default(),

            new_tab_place: NewTabPlace::Next,
            new_tabs_are_private: false,
            new_tab_every_time: true,
            lazy_tabs: true,
            sleep_choice: SleepChoice::Normal,
            sleeps_self_saving: false,
            dims_sleeping_tabs: true,
            shows_tab_memory: true,
            tab_life: TabLife::Never,
            close_goes_back: true,
            keep_window_after_last: true,
            shows_tab_shortcuts: true,
            shows_address_on_tab: true,
            tab_click_renames: false,
            clear_keeps_front: true,
            floating_new_tab: true,
            field_on_window: false,
            new_tab_field_high: false,
            home_tiles: true,
            arc_tab_popup: true,
            switcher_behind_first: false,
            switcher_leaves_out_pins: false,

            search_engine: SearchEngine::Google,
            custom_engine: String::new(),
            custom_suggest: String::new(),
            shift_engine: None,
            shift_custom: String::new(),
            engine_suggests: true,
            return_takes_top: false,
            keywords: vec![
                SiteKeyword {
                    word: "yt".into(),
                    name: "YouTube".into(),
                    template: "https://www.youtube.com/results?search_query=%s".into(),
                },
                SiteKeyword {
                    word: "gh".into(),
                    name: "GitHub".into(),
                    template: "https://github.com/search?q=%s".into(),
                },
                SiteKeyword {
                    word: "w".into(),
                    name: "Wikipedia".into(),
                    template: "https://en.wikipedia.org/w/index.php?search=%s".into(),
                },
            ],
            page_zoom: 1.0,
            waits_for_play: false,
            sites_styles: true,

            uses_spaces: true,
            spaces_on_command: false,
            space_buttons: false,
            profiles_in_one_window: true,
            lists_pins: true,
            pin_colours: true,
            pin_slash: true,
            pin_links_new_tab: false,
            pin_cross_deletes: false,

            saves_passwords: true,
            fills_passwords: true,
            passkeys_enabled: true,
            unlock_before_fill: false,
            fills_contacts: true,
            fills_cards: true,

            shielded: true,
            custom_filters: String::new(),
            filter_lists: default_filter_lists(),
            shortcuts: std::collections::HashMap::new(),
            paused_shield_hosts: Vec::new(),
            dusk_paused_everywhere: false,
            dusk_sites: std::collections::HashMap::new(),
            awake_sites: Vec::new(),
            removes_click_ids: true,
            sends_privacy_signal: true,
            tries_https_first: true,

            swipe_back_closes_tab: true,
            floating_video_on_leave: true,
            links_small_window: false,
            translate_lang: "en".into(),
            always_translate_hosts: Vec::new(),
            site_zooms: std::collections::HashMap::new(),

            peeks_links: true,
            option_split: true,
            split_controls: true,
            tabs_drop_onto: true,
            backspace_back: false,
            escape_stops: true,
            launcher_on: false,
            launcher_key: "Ctrl+Alt+Space".into(),
            launcher_in_app: false,
        }
    }
}

impl Preferences {
    /// Applies Search's "Set Up Like Arc" one-click layout preset.
    pub fn set_up_like_arc(&mut self) {
        self.tabs_layout = TabsLayout::Left;
        self.uses_spaces = true;
        self.lists_pins = true;
        self.address_shown = true;
        self.address_place = AddressPlace::Side;
        self.space_buttons = true;
        self.floating_new_tab = true;
        self.peeks_links = true;
        self.option_split = true;
        self.arc_tab_popup = true;
    }

    /// Applies Search's minimal quiet layout.
    pub fn set_up_minimal(&mut self) {
        self.tabs_layout = TabsLayout::Left;
        self.address_shown = false;
        self.space_buttons = false;
        self.cards = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_mode_defaults_to_balanced_low_for_smooth_video() {
        assert_eq!(GpuMode::default(), GpuMode::Low);
        assert_eq!(Preferences::default().gpu_mode, GpuMode::Low);
    }

    #[test]
    fn onboarding_layout_and_window_controls_defaults() {
        let p = Preferences::default();
        assert_eq!(p.window_controls, WindowControlsStyle::Mac);
        assert!(p.new_tab_every_time);
        assert_eq!(CURRENT_ONBOARD_REV, 3);
        let parsed: WindowControlsStyle = serde_json::from_str("\"windows\"").unwrap();
        assert_eq!(parsed, WindowControlsStyle::Windows);
    }
}
