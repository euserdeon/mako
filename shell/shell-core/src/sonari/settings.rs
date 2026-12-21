//! Sonari's settings, pane by pane as in Safari: General, Tabs, AutoFill, Search, Security,
//! Privacy, Websites and Advanced. Every field has a default, so an older file still loads.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{BLANK_URL, START_URL, encode_query};

/// How a window opens when Sonari starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpensWith {
    #[default]
    NewWindow,
    NewPrivateWindow,
    /// The tabs open when Sonari last quit.
    LastSession,
    /// The homepage, as Chrome's "Open a specific page".
    Homepage,
}

/// Light or dark, for Sonari and for the pages that follow it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// As Mako is set.
    #[default]
    Device,
    Light,
    Dark,
}

/// How hard the engine works against trackers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackingLevel {
    Off,
    Basic,
    #[default]
    Balanced,
    Strict,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThirdPartyCookies {
    Allow,
    #[default]
    BlockInPrivate,
    Block,
}

/// A search engine the user added: its name, and its address with `%s` for the words, as
/// Chrome's site search takes it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomEngine {
    pub name: String,
    pub address: String,
}

/// Where the words go in a custom engine's address.
pub const WORDS_MARK: &str = "%s";

impl CustomEngine {
    /// An engine from what was typed: a name (else its site's) and an address over HTTP(S),
    /// with the mark for the words (else they go at its end).
    pub fn new(name: &str, address: &str) -> Option<Self> {
        let address = address.trim();
        let lower = address.to_ascii_lowercase();
        if !(lower.starts_with("https://") || lower.starts_with("http://")) || address.len() < 10 {
            return None;
        }
        let address = if address.contains(WORDS_MARK) { address.to_string() } else { format!("{address}{WORDS_MARK}") };
        let name = match name.trim() {
            "" => super::display_address(&address),
            name => name.to_string(),
        };
        Some(Self { name, address })
    }

    pub fn search_url(&self, words: &str) -> String {
        self.address.replace(WORDS_MARK, &encode_query(words.trim()))
    }
}

/// What is behind the Start Page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartBackground {
    /// The desktop's own wallpaper.
    #[default]
    Wallpaper,
    /// NASA's Astronomy Picture of the Day, a new one each day.
    Space,
    /// A picture of the user's own.
    Picture,
    /// No picture.
    Plain,
}

impl StartBackground {
    pub const ALL: [StartBackground; 4] = [
        StartBackground::Wallpaper,
        StartBackground::Space,
        StartBackground::Picture,
        StartBackground::Plain,
    ];
}

/// How soon a tab left in the back gives its memory back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemorySaver {
    Off,
    Moderate,
    #[default]
    Balanced,
    Maximum,
}

impl MemorySaver {
    /// Minutes in the back before a tab sleeps.
    pub const fn minutes(self) -> Option<u64> {
        match self {
            Self::Off => None,
            Self::Moderate => Some(60),
            Self::Balanced => Some(20),
            Self::Maximum => Some(5),
        }
    }
}

/// What the pages are told the browser is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserAgent {
    /// Sonari's own: it says it is Chrome, the engine it runs on, in its User-Agent and in its
    /// client hints alike, so sites that check the browser (Google's sign-in, the Chrome Web
    /// Store) treat it as one.
    #[default]
    Default,
    Safari,
    /// Kept for old settings: it is Sonari's own.
    Chrome,
    Firefox,
    SafariIphone,
    /// The engine's own: Microsoft Edge WebView2.
    Engine,
}

impl UserAgent {
    pub const ALL: [Self; 5] = [Self::Default, Self::Engine, Self::Safari, Self::Firefox, Self::SafariIphone];

    /// The browser's own name (a name, not a translated text); `None` for Sonari's and the
    /// engine's, which Settings names in its language.
    pub const fn name(self) -> Option<&'static str> {
        match self {
            Self::Default | Self::Chrome | Self::Engine => None,
            Self::Safari => Some("Safari"),
            Self::Firefox => Some("Firefox"),
            Self::SafariIphone => Some("Safari (iPhone)"),
        }
    }

    /// It says it is Chrome, with the client hints to match.
    pub const fn is_chrome(self) -> bool {
        matches!(self, Self::Default | Self::Chrome)
    }

    /// The string sent, `None` for Chrome's (made from the engine's version) and the engine's.
    pub const fn string(self) -> Option<&'static str> {
        match self {
            Self::Default | Self::Chrome | Self::Engine => None,
            Self::Safari => Some("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15"),
            Self::Firefox => Some("Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0"),
            Self::SafariIphone => Some("Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1"),
        }
    }
}

/// Chrome's User-Agent for the engine's version (`143.0.3650.75`), and the DevTools
/// `Emulation.setUserAgentOverride` parameters that make the client hints (`Sec-CH-UA`,
/// `navigator.userAgentData`) say the same, as Chrome on Windows does.
pub fn chrome_identity(engine_version: &str) -> (String, String) {
    let major = engine_version
        .split('.')
        .next()
        .filter(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or("140");
    let agent = format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
    );
    let full = format!("{major}.0.0.0");
    let brands = |version: &str| {
        serde_json::json!([
            {"brand": "Google Chrome", "version": version},
            {"brand": "Chromium", "version": version},
            {"brand": "Not_A Brand", "version": if version.contains('.') { "24.0.0.0" } else { "24" }},
        ])
    };
    let params = serde_json::json!({
        "userAgent": agent,
        "platform": "Win32",
        "userAgentMetadata": {
            "brands": brands(major),
            "fullVersionList": brands(&full),
            "fullVersion": full,
            "platform": "Windows",
            "platformVersion": "15.0.0",
            "architecture": "x86",
            "model": "",
            "mobile": false,
            "bitness": "64",
            "wow64": false,
        },
    });
    (agent, params.to_string())
}

/// Languages the pages can be asked in: the tag and the language's own name.
pub const PAGE_LANGUAGES: [(&str, &str); 10] = [
    ("pt-BR", "Português (Brasil)"),
    ("en-US", "English (US)"),
    ("en-GB", "English (UK)"),
    ("es-ES", "Español"),
    ("fr-FR", "Français"),
    ("de-DE", "Deutsch"),
    ("it-IT", "Italiano"),
    ("ja-JP", "日本語"),
    ("ko-KR", "한국어"),
    ("zh-CN", "中文 (简体)"),
];

/// What a new window or tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NewPage {
    #[default]
    StartPage,
    Homepage,
    EmptyPage,
    /// The page of the tab in front.
    SamePage,
}

/// How long History keeps a visit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryKept {
    Day,
    Week,
    TwoWeeks,
    Month,
    #[default]
    Year,
    Manually,
}

impl HistoryKept {
    pub const ALL: [Self; 6] = [
        Self::Day,
        Self::Week,
        Self::TwoWeeks,
        Self::Month,
        Self::Year,
        Self::Manually,
    ];

    pub const fn days(self) -> Option<i64> {
        match self {
            Self::Day => Some(1),
            Self::Week => Some(7),
            Self::TwoWeeks => Some(14),
            Self::Month => Some(31),
            Self::Year => Some(365),
            Self::Manually => None,
        }
    }
}

/// How long a finished download stays in the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadsKept {
    #[default]
    AfterOneDay,
    WhenQuitting,
    UponSuccess,
    Manually,
}

impl DownloadsKept {
    pub const ALL: [Self; 4] = [
        Self::AfterOneDay,
        Self::WhenQuitting,
        Self::UponSuccess,
        Self::Manually,
    ];
}

/// Where Sonari opens a page that asks for a new window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PagesInTabs {
    Never,
    #[default]
    Automatically,
    Always,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabLayout {
    /// The address field over its own row of tabs.
    #[default]
    Separate,
    /// The tabs and the address field in one row: the tab in front is the address field.
    Compact,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchEngine {
    #[default]
    Google,
    Bing,
    DuckDuckGo,
    Yahoo,
    Ecosia,
}

impl SearchEngine {
    pub const ALL: [Self; 5] = [
        Self::Google,
        Self::Bing,
        Self::DuckDuckGo,
        Self::Yahoo,
        Self::Ecosia,
    ];

    /// The engine's own name (a name, not a translated text).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Bing => "Bing",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Yahoo => "Yahoo",
            Self::Ecosia => "Ecosia",
        }
    }

    const fn search_prefix(self) -> &'static str {
        match self {
            Self::Google => "https://www.google.com/search?q=",
            Self::Bing => "https://www.bing.com/search?q=",
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
            Self::Yahoo => "https://search.yahoo.com/search?p=",
            Self::Ecosia => "https://www.ecosia.org/search?q=",
        }
    }

    /// The address that searches for `words`.
    pub fn search_url(self, words: &str) -> String {
        format!("{}{}", self.search_prefix(), encode_query(words.trim()))
    }

    /// Where the engine suggests searches as they are typed (a JSON array, OpenSearch style).
    pub fn suggest_url(self, words: &str) -> String {
        let q = encode_query(words.trim());
        match self {
            Self::Google => {
                format!("https://suggestqueries.google.com/complete/search?client=firefox&ie=utf-8&oe=utf-8&q={q}")
            }
            Self::Bing => format!("https://api.bing.com/osjson.aspx?query={q}"),
            Self::DuckDuckGo => format!("https://duckduckgo.com/ac/?type=list&q={q}"),
            Self::Yahoo => {
                format!("https://search.yahoo.com/sugg/os?command={q}&output=fxjson")
            }
            Self::Ecosia => format!("https://ac.ecosia.org/autocomplete?type=list&q={q}"),
        }
    }

    /// The words searched for, when `url` is this engine's results page.
    pub fn words_of(self, url: &str) -> Option<String> {
        let rest = url.strip_prefix(self.search_prefix())?;
        let raw = rest.split('&').next().unwrap_or(rest);
        Some(decode_query(raw))
    }
}

/// The reverse of [`encode_query`].
pub fn decode_query(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a website may do without asking, for camera, microphone, location and notifications.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Permission {
    #[default]
    Ask,
    Deny,
    Allow,
}

impl Permission {
    pub const ALL: [Self; 3] = [Self::Ask, Self::Deny, Self::Allow];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PopUps {
    #[default]
    BlockAndNotify,
    Block,
    Allow,
}

impl PopUps {
    pub const ALL: [Self; 3] = [Self::BlockAndNotify, Self::Block, Self::Allow];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoPlay {
    AllowAll,
    #[default]
    StopMediaWithSound,
    NeverAutoPlay,
}

impl AutoPlay {
    pub const ALL: [Self; 3] = [Self::AllowAll, Self::StopMediaWithSound, Self::NeverAutoPlay];
}

/// Page zoom steps, as in Safari's View menu.
pub const ZOOM_STEPS: [f64; 13] = [
    0.5, 0.75, 0.85, 1.0, 1.15, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

/// The next zoom step from `zoom`, up (`true`) or down.
pub fn zoom_step(zoom: f64, up: bool) -> f64 {
    if up {
        ZOOM_STEPS
            .iter()
            .copied()
            .find(|&z| z > zoom + 0.001)
            .unwrap_or(ZOOM_STEPS[ZOOM_STEPS.len() - 1])
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&z| z < zoom - 0.001)
            .unwrap_or(ZOOM_STEPS[0])
    }
}

/// What one website was set to, where it differs from the defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SiteSettings {
    pub zoom: Option<f64>,
    pub camera: Option<Permission>,
    pub microphone: Option<Permission>,
    pub location: Option<Permission>,
    pub notifications: Option<Permission>,
    pub pop_ups: Option<PopUps>,
    pub auto_play: Option<AutoPlay>,
    pub sensors: Option<Permission>,
    pub auto_downloads: Option<Permission>,
    pub file_editing: Option<Permission>,
    pub clipboard: Option<Permission>,
    pub local_fonts: Option<Permission>,
    pub midi: Option<Permission>,
    pub window_management: Option<Permission>,
}

impl SiteSettings {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn slot(&mut self, kind: PermissionKind) -> &mut Option<Permission> {
        match kind {
            PermissionKind::Camera => &mut self.camera,
            PermissionKind::Microphone => &mut self.microphone,
            PermissionKind::Location => &mut self.location,
            PermissionKind::Notifications => &mut self.notifications,
            PermissionKind::Sensors => &mut self.sensors,
            PermissionKind::AutoDownloads => &mut self.auto_downloads,
            PermissionKind::FileEditing => &mut self.file_editing,
            PermissionKind::Clipboard => &mut self.clipboard,
            PermissionKind::LocalFonts => &mut self.local_fonts,
            PermissionKind::Midi => &mut self.midi,
            PermissionKind::WindowManagement => &mut self.window_management,
        }
    }

    /// What this site was set to for `kind`; None follows the default.
    pub fn permission(&self, kind: PermissionKind) -> Option<Permission> {
        *self.clone().slot(kind)
    }

    pub fn set_permission(&mut self, kind: PermissionKind, value: Option<Permission>) {
        *self.slot(kind) = value;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SonariSettings {
    // General
    pub opens_with: OpensWith,
    pub new_windows: NewPage,
    pub new_tabs: NewPage,
    pub homepage: String,
    pub history_kept: HistoryKept,
    /// Where downloads go; empty is the user's Downloads folder.
    pub download_folder: String,
    pub downloads_kept: DownloadsKept,
    pub open_safe_downloads: bool,
    // Tabs
    pub tab_layout: TabLayout,
    pub pages_in_tabs: PagesInTabs,
    pub ctrl_click_opens_tab: bool,
    pub new_tab_comes_forward: bool,
    pub ctrl_number_switches_tabs: bool,
    pub website_icons_in_tabs: bool,
    pub always_show_titles: bool,
    // AutoFill
    pub autofill_forms: bool,
    pub save_passwords: bool,
    // Search
    pub search_engine: SearchEngine,
    /// The engines the user added, and the one searched with instead of `search_engine`.
    pub custom_engines: Vec<CustomEngine>,
    pub custom_engine: Option<usize>,
    pub engine_suggestions: bool,
    pub sonari_suggestions: bool,
    pub preload_top_hit: bool,
    pub show_favorites_in_search: bool,
    // Security
    pub fraud_warning: bool,
    pub javascript: bool,
    // Privacy
    pub tracking: TrackingLevel,
    pub third_party_cookies: ThirdPartyCookies,
    // Security
    /// Always use secure connections: an `http://` address is tried over HTTPS first.
    pub https_first: bool,
    // Appearance
    pub theme: ThemeChoice,
    pub show_home_button: bool,
    // Performance
    pub memory_saver: MemorySaver,
    // Downloads
    pub downloads_ask: bool,
    pub downloads_show_done: bool,
    // Languages; empty is Mako's own.
    pub page_language: String,
    // System
    pub hardware_acceleration: bool,
    // Developer
    pub user_agent: UserAgent,
    // Websites: what Chrome lists besides the camera and the rest.
    pub sensors: Permission,
    pub auto_downloads: Permission,
    pub file_editing: Permission,
    pub clipboard: Permission,
    pub local_fonts: Permission,
    pub midi: Permission,
    pub window_management: Permission,
    pub sound: bool,
    pub images: bool,
    // Websites
    pub page_zoom: f64,
    pub camera: Permission,
    pub microphone: Permission,
    pub location: Permission,
    pub notifications: Permission,
    pub pop_ups: PopUps,
    pub auto_play: AutoPlay,
    pub sites: BTreeMap<String, SiteSettings>,
    // Advanced
    pub show_full_address: bool,
    /// The toolbar and the tab bar take the page's colour.
    pub color_in_tab_bar: bool,
    pub show_develop: bool,
    // View
    pub favorites_bar: bool,
    pub status_bar: bool,
    pub sidebar: bool,
    // Start Page
    pub start_background: StartBackground,
    /// The picture of the user's own, when that is the background.
    pub start_picture: String,
    /// The background softly out of focus (else sharp).
    pub start_soft: bool,
    /// The Start Page shows what Sonari takes of the computer.
    pub start_monitor: bool,
    // Accessibility
    /// Sonari moves as little as it can, whatever Windows and Mako say.
    pub reduce_motion: bool,
}

impl SonariSettings {
    /// The engine added by the user that is searched with, when one is.
    pub fn chosen_custom(&self) -> Option<&CustomEngine> {
        self.custom_engine.and_then(|n| self.custom_engines.get(n))
    }

    /// The address of a search for `words`, with the engine chosen.
    pub fn search_url(&self, words: &str) -> String {
        match self.chosen_custom() {
            Some(custom) => custom.search_url(words),
            None => self.search_engine.search_url(words),
        }
    }

    /// What the address field takes `input` to mean, searching with the engine chosen.
    pub fn resolve_input(&self, input: &str) -> Option<String> {
        super::resolve_input_by(input, |words| self.search_url(words))
    }

    /// Takes away the engine added `n`th; the one chosen stays chosen.
    pub fn remove_custom_engine(&mut self, n: usize) {
        if n >= self.custom_engines.len() {
            return;
        }
        self.custom_engines.remove(n);
        self.custom_engine = match self.custom_engine {
            Some(c) if c == n => None,
            Some(c) if c > n => Some(c - 1),
            other => other,
        };
    }
}

impl Default for SonariSettings {
    fn default() -> Self {
        Self {
            opens_with: OpensWith::NewWindow,
            new_windows: NewPage::StartPage,
            new_tabs: NewPage::StartPage,
            homepage: String::new(),
            history_kept: HistoryKept::Year,
            download_folder: String::new(),
            downloads_kept: DownloadsKept::AfterOneDay,
            open_safe_downloads: true,
            tab_layout: TabLayout::Separate,
            pages_in_tabs: PagesInTabs::Automatically,
            ctrl_click_opens_tab: true,
            new_tab_comes_forward: false,
            ctrl_number_switches_tabs: true,
            website_icons_in_tabs: true,
            always_show_titles: false,
            autofill_forms: true,
            save_passwords: true,
            search_engine: SearchEngine::Google,
            custom_engines: Vec::new(),
            custom_engine: None,
            engine_suggestions: true,
            sonari_suggestions: true,
            preload_top_hit: true,
            show_favorites_in_search: true,
            fraud_warning: true,
            javascript: true,
            tracking: TrackingLevel::Balanced,
            third_party_cookies: ThirdPartyCookies::BlockInPrivate,
            https_first: false,
            theme: ThemeChoice::Device,
            show_home_button: false,
            memory_saver: MemorySaver::Balanced,
            downloads_ask: false,
            downloads_show_done: true,
            page_language: String::new(),
            hardware_acceleration: true,
            user_agent: UserAgent::Default,
            sensors: Permission::Allow,
            auto_downloads: Permission::Ask,
            file_editing: Permission::Ask,
            clipboard: Permission::Ask,
            local_fonts: Permission::Ask,
            midi: Permission::Ask,
            window_management: Permission::Ask,
            sound: true,
            images: true,
            page_zoom: 1.0,
            camera: Permission::Ask,
            microphone: Permission::Ask,
            location: Permission::Ask,
            notifications: Permission::Ask,
            pop_ups: PopUps::BlockAndNotify,
            auto_play: AutoPlay::StopMediaWithSound,
            sites: BTreeMap::new(),
            show_full_address: false,
            color_in_tab_bar: true,
            show_develop: false,
            favorites_bar: false,
            status_bar: false,
            sidebar: false,
            start_background: StartBackground::Wallpaper,
            start_picture: String::new(),
            start_soft: true,
            start_monitor: true,
            reduce_motion: false,
        }
    }
}

/// A zoom within Safari's steps; actual size for nonsense.
fn clamp_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() {
        zoom.clamp(ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1])
    } else {
        1.0
    }
}

/// The site a setting is kept under: the host, without `www.`.
pub fn site_key(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.strip_prefix("www.").unwrap_or(host).to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

impl SonariSettings {
    /// Keeps every value in its range, whatever the file said.
    pub fn sanitize(&mut self) {
        if self.user_agent == UserAgent::Chrome {
            self.user_agent = UserAgent::Default;
        }
        self.page_zoom = clamp_zoom(self.page_zoom);
        for site in self.sites.values_mut() {
            site.zoom = site.zoom.map(clamp_zoom);
        }
        self.sites.retain(|key, site| !key.is_empty() && !site.is_empty());
        self.homepage = self.homepage.trim().to_string();
    }

    /// The address a new window or tab opens on, for `what`, given the page in front.
    pub fn new_page_url(&self, what: NewPage, current: Option<&str>) -> String {
        match what {
            NewPage::StartPage => START_URL.to_string(),
            NewPage::EmptyPage => BLANK_URL.to_string(),
            NewPage::Homepage if !self.homepage.is_empty() => self.homepage.clone(),
            NewPage::Homepage => START_URL.to_string(),
            NewPage::SamePage => current.unwrap_or(START_URL).to_string(),
        }
    }

    pub fn site(&self, url: &str) -> Option<&SiteSettings> {
        self.sites.get(&site_key(url)?)
    }

    /// Changes what is kept for `url`'s site, and forgets the site once it has nothing of its own.
    pub fn edit_site(&mut self, url: &str, edit: impl FnOnce(&mut SiteSettings)) {
        let Some(key) = site_key(url) else {
            return;
        };
        let site = self.sites.entry(key.clone()).or_default();
        edit(site);
        if site.is_empty() {
            self.sites.remove(&key);
        }
    }

    pub fn zoom_for(&self, url: &str) -> f64 {
        self.site(url)
            .and_then(|s| s.zoom)
            .unwrap_or(self.page_zoom)
    }

    pub fn pop_ups_for(&self, url: &str) -> PopUps {
        self.site(url)
            .and_then(|s| s.pop_ups)
            .unwrap_or(self.pop_ups)
    }

    pub fn auto_play_for(&self, url: &str) -> AutoPlay {
        self.site(url)
            .and_then(|s| s.auto_play)
            .unwrap_or(self.auto_play)
    }

    /// The camera, microphone, location or notifications answer for `url`.
    pub fn permission_for(&self, url: &str, kind: PermissionKind) -> Permission {
        self.site(url).and_then(|s| s.permission(kind)).unwrap_or(self.default_permission(kind))
    }

    /// What a site not set otherwise gets for `kind`.
    pub fn default_permission(&self, kind: PermissionKind) -> Permission {
        match kind {
            PermissionKind::Camera => self.camera,
            PermissionKind::Microphone => self.microphone,
            PermissionKind::Location => self.location,
            PermissionKind::Notifications => self.notifications,
            PermissionKind::Sensors => self.sensors,
            PermissionKind::AutoDownloads => self.auto_downloads,
            PermissionKind::FileEditing => self.file_editing,
            PermissionKind::Clipboard => self.clipboard,
            PermissionKind::LocalFonts => self.local_fonts,
            PermissionKind::Midi => self.midi,
            PermissionKind::WindowManagement => self.window_management,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionKind {
    Camera,
    Microphone,
    Location,
    Notifications,
    Sensors,
    AutoDownloads,
    FileEditing,
    Clipboard,
    LocalFonts,
    Midi,
    WindowManagement,
}

impl PermissionKind {
    pub const ALL: [Self; 11] = [
        Self::Camera,
        Self::Microphone,
        Self::Location,
        Self::Notifications,
        Self::Clipboard,
        Self::AutoDownloads,
        Self::FileEditing,
        Self::Sensors,
        Self::LocalFonts,
        Self::Midi,
        Self::WindowManagement,
    ];
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_permission_can_be_set_for_one_site() {
        let mut set = SonariSettings::default();
        for kind in PermissionKind::ALL {
            set.edit_site("https://a.com/x", |site| site.set_permission(kind, Some(Permission::Allow)));
            assert_eq!(set.permission_for("https://a.com/y", kind), Permission::Allow, "{kind:?}");
            assert_eq!(set.permission_for("https://b.com/", kind), set.default_permission(kind));
        }
        for kind in PermissionKind::ALL {
            set.edit_site("https://a.com/", |site| site.set_permission(kind, None));
        }
        assert!(set.site("https://a.com/").is_none(), "a site with nothing of its own is forgotten");
    }

    #[test]
    fn an_engine_of_ones_own_searches_where_its_mark_is_and_can_go() {
        let wiki = CustomEngine::new("", "https://pt.wikipedia.org/w/index.php?search=%s&go=1").unwrap();
        assert_eq!(wiki.name, "pt.wikipedia.org", "named after its site");
        assert_eq!(wiki.search_url("pão de queijo"), "https://pt.wikipedia.org/w/index.php?search=p%C3%A3o+de+queijo&go=1");
        let end = CustomEngine::new("Docs", "https://docs.rs/releases/search?query=").unwrap();
        assert_eq!(end.search_url("serde"), "https://docs.rs/releases/search?query=serde", "no mark: the words at the end");
        assert!(CustomEngine::new("x", "javascript:alert(%s)").is_none(), "only web addresses");
        let mut set = SonariSettings {
            custom_engines: vec![wiki.clone(), end.clone()],
            custom_engine: Some(1),
            ..SonariSettings::default()
        };
        assert_eq!(set.search_url("tokio"), "https://docs.rs/releases/search?query=tokio");
        assert_eq!(set.resolve_input("tokio runtime").as_deref(), Some("https://docs.rs/releases/search?query=tokio+runtime"));
        assert_eq!(set.resolve_input("example.com").as_deref(), Some("https://example.com"), "an address stays one");
        set.remove_custom_engine(0);
        assert_eq!(set.custom_engine, Some(0), "the one chosen stays chosen");
        set.remove_custom_engine(0);
        assert_eq!(set.custom_engine, None);
        assert!(set.search_url("tokio").starts_with("https://www.google.com/"), "back to the built-in engine");
    }

    #[test]
    fn chrome_identity_says_the_same_in_the_string_and_the_hints() {
        let (agent, params) = chrome_identity("143.0.3650.75");
        assert!(agent.contains("Chrome/143.0.0.0") && !agent.contains("Edg"), "{agent}");
        let json: serde_json::Value = serde_json::from_str(&params).unwrap();
        assert_eq!(json["userAgent"], agent.as_str());
        let brands = json["userAgentMetadata"]["brands"].as_array().unwrap();
        assert!(brands.iter().any(|b| b["brand"] == "Google Chrome" && b["version"] == "143"));
        assert!(!params.contains("WebView2") && !params.contains("Edge"));
        assert!(chrome_identity("").0.contains("Chrome/140.0.0.0"), "a version when none");
        let mut old = SonariSettings { user_agent: UserAgent::Chrome, ..SonariSettings::default() };
        old.sanitize();
        assert_eq!(old.user_agent, UserAgent::Default);
    }

    use super::*;

    #[test]
    fn every_engine_searches_and_reads_its_own_words_back() {
        for engine in SearchEngine::ALL {
            let url = engine.search_url("pão de queijo");
            assert!(url.starts_with("https://"));
            assert_eq!(engine.words_of(&url).as_deref(), Some("pão de queijo"));
            assert!(engine.suggest_url("a b").contains("a+b"));
        }
        assert_eq!(SearchEngine::Bing.words_of("https://www.google.com/search?q=x"), None);
        assert_eq!(decode_query("100%25+sure%"), "100% sure%");
    }

    #[test]
    fn zoom_walks_the_steps_and_stops_at_the_ends() {
        assert_eq!(zoom_step(1.0, true), 1.15);
        assert_eq!(zoom_step(1.0, false), 0.85);
        assert_eq!(zoom_step(5.0, true), 5.0);
        assert_eq!(zoom_step(0.5, false), 0.5);
        assert_eq!(zoom_step(1.07, true), 1.15, "from between two steps");
    }

    #[test]
    fn a_site_keeps_only_what_differs_and_falls_back_to_the_defaults() {
        let mut s = SonariSettings::default();
        assert_eq!(s.zoom_for("https://www.a.com/x"), 1.0);
        s.edit_site("https://www.a.com/x", |site| site.zoom = Some(1.5));
        assert_eq!(s.zoom_for("http://a.com"), 1.5, "the same site without www");
        assert_eq!(s.zoom_for("https://b.com"), 1.0);
        s.edit_site("https://a.com", |site| site.pop_ups = Some(PopUps::Allow));
        assert_eq!(s.pop_ups_for("https://a.com/y"), PopUps::Allow);
        s.camera = Permission::Deny;
        assert_eq!(s.permission_for("https://a.com", PermissionKind::Camera), Permission::Deny);
        s.edit_site("https://a.com", |site| *site = SiteSettings::default());
        assert!(s.sites.is_empty(), "a site with nothing of its own is forgotten");
        assert_eq!(site_key("about:blank"), None);
    }

    #[test]
    fn new_pages_open_on_what_the_settings_say() {
        let mut s = SonariSettings::default();
        assert_eq!(s.new_page_url(NewPage::StartPage, None), START_URL);
        assert_eq!(s.new_page_url(NewPage::Homepage, None), START_URL, "no homepage yet");
        s.homepage = "https://a.com".into();
        assert_eq!(s.new_page_url(NewPage::Homepage, None), "https://a.com");
        assert_eq!(s.new_page_url(NewPage::EmptyPage, None), BLANK_URL);
        assert_eq!(s.new_page_url(NewPage::SamePage, Some("https://b.com")), "https://b.com");
    }

    #[test]
    fn settings_round_trip_are_sanitized_and_old_files_load() {
        let mut s = SonariSettings {
            page_zoom: 9.0,
            tab_layout: TabLayout::Compact,
            ..SonariSettings::default()
        };
        s.sites.insert("x.com".into(), SiteSettings::default());
        s.sanitize();
        assert_eq!(s.page_zoom, 5.0);
        assert!(s.sites.is_empty());
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<SonariSettings>(&json).unwrap(), s);
        let old: SonariSettings = serde_json::from_str(r#"{"javascript":false}"#).unwrap();
        assert!(!old.javascript);
        assert_eq!(old.tracking, TrackingLevel::Balanced, "what the file does not say keeps its default");
        assert_eq!(MemorySaver::Maximum.minutes(), Some(5));
        assert!(UserAgent::Default.string().is_none() && UserAgent::Safari.string().is_some());
    }
}
