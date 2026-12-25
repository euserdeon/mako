//! Sonari's settings, pane by pane as in Safari: General, Tabs, AutoFill, Search, Security,
//! Privacy, Websites and Advanced. Every field has a default, so an older file still loads.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::update::Version;

use super::inspector::InspectorPlace;
use super::responsive::Viewport;
use super::reader::ReaderSettings;
use super::translate::TranslateSettings;
use super::{BLANK_URL, START_URL, encode_query};
use crate::i18n::{Language, LanguagePreference};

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

/// The buttons that close, minimize and maximize a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowButtons {
    /// Mako's Marbles, on the left.
    #[default]
    Marbles,
    /// As in any other window of Windows, on the right.
    Windows,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabLayout {
    /// The address field over its own row of tabs.
    #[default]
    Separate,
    /// The tabs and the address field in one row: the tab in front is the address field.
    Compact,
    /// The tabs as drops on a glass island under the toolbar, a site's tabs stacked in one.
    Drops,
    /// The tabs one under the other on the sidebar. With it closed they are in their row, as in
    /// Separate.
    Vertical,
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

/// When a tab that is not looked at closes by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloseTabs {
    #[default]
    Manually,
    AfterOneDay,
    AfterOneWeek,
    AfterOneMonth,
}

impl CloseTabs {
    pub const ALL: [Self; 4] = [Self::Manually, Self::AfterOneDay, Self::AfterOneWeek, Self::AfterOneMonth];

    /// How long that is, in seconds.
    pub const fn after(self) -> Option<i64> {
        const DAY: i64 = 86_400;
        match self {
            Self::Manually => None,
            Self::AfterOneDay => Some(DAY),
            Self::AfterOneWeek => Some(7 * DAY),
            Self::AfterOneMonth => Some(30 * DAY),
        }
    }
}

/// The letters no page may go under, as Safari's settings offer them; 0 lets every page be.
pub const FONT_SIZES: [u8; 8] = [0, 9, 10, 11, 12, 14, 18, 24];

/// A site searched from the address field by its name: `wikipedia sun`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickSite {
    /// The site, as [`site_key`] has it.
    pub site: String,
    /// The address of a search there, `%s` where the words go.
    pub address: String,
}

/// The most sites kept to search quickly.
const MOST_QUICK: usize = 200;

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
    pub downloads: Option<Permission>,
    pub file_editing: Option<Permission>,
    pub clipboard: Option<Permission>,
    pub local_fonts: Option<Permission>,
    pub midi: Option<Permission>,
    pub window_management: Option<Permission>,
    /// The kinds of app links (`roblox-player`) the site may open without asking.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    /// The site may load trackers, though they are kept out everywhere else.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub allow_trackers: bool,
    /// Its pages that can be read open in the Reader by themselves, or never do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader: Option<bool>,
    /// Its light pages are darkened while Sonari is dark, or never are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub darken: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<Permission>,
    /// The profile its links from other programs open in, by its id; the last one used without.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opens_in: Option<String>,
    /// Its pages are never translated, nor is it offered.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_language: bool,
}

impl SiteSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn slot(&mut self, kind: PermissionKind) -> &mut Option<Permission> {
        match kind {
            PermissionKind::Camera => &mut self.camera,
            PermissionKind::Microphone => &mut self.microphone,
            PermissionKind::Location => &mut self.location,
            PermissionKind::Notifications => &mut self.notifications,
            PermissionKind::Sensors => &mut self.sensors,
            PermissionKind::Downloads => &mut self.downloads,
            PermissionKind::FileEditing => &mut self.file_editing,
            PermissionKind::Clipboard => &mut self.clipboard,
            PermissionKind::LocalFonts => &mut self.local_fonts,
            PermissionKind::Midi => &mut self.midi,
            PermissionKind::WindowManagement => &mut self.window_management,
            PermissionKind::Screen => &mut self.screen,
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
    /// A Sonari of a few hours, in which Drops was the default, moved this file to it once.
    #[serde(default)]
    pub drops_offered: bool,
    /// The glass tab row was shown: a file moved to Drops by that Sonari comes back to it once.
    #[serde(default)]
    pub glass_tabs: bool,
    pub pages_in_tabs: PagesInTabs,
    pub ctrl_click_opens_tab: bool,
    pub new_tab_comes_forward: bool,
    pub ctrl_number_switches_tabs: bool,
    pub website_icons_in_tabs: bool,
    pub always_show_titles: bool,
    /// A tab's × is at its end, as in most browsers, and not at its start, as on the Mac.
    pub close_at_end: bool,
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
    pub show_favorites_in_search: bool,
    // Security
    pub fraud_warning: bool,
    pub javascript: bool,
    // Privacy
    pub tracking: TrackingLevel,
    pub third_party_cookies: ThirdPartyCookies,
    /// Requests to known trackers are stopped, and counted in the Privacy Report.
    pub block_trackers: bool,
    /// Requests for ads are stopped, and the places they leave empty are hidden.
    pub block_ads: bool,
    // Security
    /// Always use secure connections: an `http://` address is tried over HTTPS first.
    pub https_first: bool,
    // Appearance
    pub theme: ThemeChoice,
    /// The dark look is nearly black, whichever way it came to be dark.
    pub deeper_dark: bool,
    pub window_buttons: WindowButtons,
    pub show_home_button: bool,
    // Performance
    pub memory_saver: MemorySaver,
    // Downloads
    pub downloads_ask: bool,
    pub downloads_show_done: bool,
    /// Large files come over several connections, from the sites that allow it.
    pub downloads_in_parts: bool,
    // Languages
    /// The language Sonari itself speaks; none is Mako's.
    pub language: Option<LanguagePreference>,
    /// The one pages are asked in; empty is Sonari's own.
    pub page_language: String,
    // System
    pub hardware_acceleration: bool,
    // Developer
    pub user_agent: UserAgent,
    // Websites: what Chrome lists besides the camera and the rest.
    pub sensors: Permission,
    pub downloads: Permission,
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
    pub reader: ReaderSettings,
    pub sites: BTreeMap<String, SiteSettings>,
    // Advanced
    pub show_full_address: bool,
    /// The toolbar and the tab bar take the page's colour.
    pub color_in_tab_bar: bool,
    pub show_develop: bool,
    /// Where the Web Inspector goes, and how large it is there.
    pub inspector: InspectorPlace,
    /// The viewport of Responsive Design Mode, as it was left.
    pub viewport: Viewport,
    // View
    pub favorites_bar: bool,
    /// The toolbar has a button with the Favorites under it.
    pub favorites_button: bool,
    /// The Privacy Report's shield shows before the address field.
    pub privacy_button: bool,
    /// Which extensions have their button in the toolbar, and in what order.
    pub extension_bar: super::extension_bar::ExtensionBar,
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
    /// Its pages of widgets, once the user has moved something there.
    #[serde(deserialize_with = "super::start::read_pages")]
    pub start_pages: super::start::StartPages,
    // Accessibility
    /// Sonari moves as little as it can, whatever Windows and Mako say.
    pub reduce_motion: bool,
    /// The welcome screen was gone through, or is not for this profile: only one made new has it
    /// to come ([`SonariSettings::first_run`]).
    pub welcomed: bool,
    // Updates
    /// The last version whose news were told; empty is none.
    pub news_told: String,
    /// Sonari looks for new versions of itself and gets them ready.
    pub auto_update: bool,
    // What Safari's settings have besides.
    /// Tabs not looked at for so long close by themselves.
    pub close_tabs: CloseTabs,
    /// What a private window searches with; none is what every other does.
    pub private_engine: Option<SearchEngine>,
    /// A site's name before the words searches there, on those of `quick_sites`.
    pub quick_search: bool,
    pub quick_sites: Vec<QuickSite>,
    /// The first of the suggestions is loaded before it is chosen.
    pub preload_top: bool,
    /// No page shows letters smaller than this; 0 lets them be.
    pub least_font: u8,
    /// The Reading List's articles are kept whole, to be read with no connection.
    pub offline_reading: bool,
    /// A style sheet of the user's own, over every page's; empty is none.
    pub style_sheet: String,
    pub block_cookies: bool,
    /// Private tabs left alone ask who is there before they are seen again.
    pub lock_private: bool,
    /// Light pages are darkened while Sonari is dark.
    pub darken: bool,
    pub screen: Permission,
    pub profiles: super::profiles::Profiles,
    // Translation
    pub translate: TranslateSettings,
}

impl SonariSettings {
    /// Whether the Start Page has Sonari Now: the page in front, for who has pages of their own.
    pub fn shows_start_monitor(&self) -> bool {
        self.start_pages.page().map_or(self.start_monitor, |page| page.has(super::start::Kind::Monitor))
    }

    /// Puts Sonari Now on the Start Page (on the page in front, where there is room), or takes it
    /// away.
    pub fn show_start_monitor(&mut self, on: bool) {
        self.start_monitor = on;
        let id = self.start_pages.next_id();
        if let Some(page) = self.start_pages.page_mut() {
            page.show_monitor(id, on);
        }
    }

    /// Whether the news of `version` are still to be told: not to who has just met Sonari, to whom
    /// all of it is new.
    pub fn has_news(&self, version: Version) -> bool {
        self.welcomed && Version::parse(&self.news_told).is_none_or(|told| told < version)
    }

    /// What a profile that has nothing yet starts with: the welcome screen to come and, where
    /// Mako has no language of its own to take, the language Windows is in.
    pub fn first_run(mako_here: bool) -> Self {
        Self {
            language: (!mako_here).then_some(LanguagePreference::Auto),
            welcomed: false,
            ..Self::default()
        }
    }

    /// What Sonari can speak, as a list has it: Mako's language, Windows', then each of them.
    pub fn languages() -> Vec<Option<LanguagePreference>> {
        let own = Language::ALL.into_iter().map(|lang| Some(LanguagePreference::from(lang)));
        [None, Some(LanguagePreference::Auto)].into_iter().chain(own).collect()
    }

    /// Every setting as it came, but the language, as a reset is not to be read in another one, the
    /// Start Page's pages, which have a reset of their own, and the profiles, which are the user's
    /// and no setting.
    pub fn reset(&mut self) {
        let start_pages = std::mem::take(&mut self.start_pages);
        let profiles = std::mem::take(&mut self.profiles);
        // The packs downloaded are there still: their page has nothing new to say.
        let translate = TranslateSettings { offered: self.translate.offered, ..Default::default() };
        // Nor have the news, told once.
        let news_told = std::mem::take(&mut self.news_told);
        *self = Self { language: self.language, start_pages, profiles, translate, news_told, ..Self::default() };
    }

    /// The language Sonari speaks, where Mako speaks `mako` and Windows is in `windows`.
    pub fn spoken(&self, mako: LanguagePreference, windows: Language) -> Language {
        self.language.unwrap_or(mako).resolve(windows)
    }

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

    /// The address of a search for `words` in a private window, when it searches with another engine.
    pub fn private_search_url(&self, words: &str) -> String {
        self.private_engine.map_or_else(|| self.search_url(words), |engine| engine.search_url(words))
    }

    /// Where `input` searches one of the quick sites: the site's name (`wikipedia`, or all of
    /// `en.wikipedia.org`), a space and the words.
    pub fn quick_url(&self, input: &str) -> Option<String> {
        let (name, words) = input.trim().split_once(char::is_whitespace)?;
        let words = words.trim();
        if !self.quick_search || words.is_empty() || name.len() < 2 {
            return None;
        }
        let name = name.to_lowercase();
        let named = |site: &str| site == name || site.split('.').rev().nth(1).is_some_and(|own| own == name);
        let quick = self.quick_sites.iter().find(|quick| named(&quick.site))?;
        Some(quick.address.replace("%s", &super::encode_query(words)))
    }

    /// Keeps the search of a site, seen on its page, for it to be searched from the address field.
    /// True when that is new.
    pub fn learn_quick(&mut self, quick: QuickSite) -> bool {
        let fine = !quick.site.is_empty() && quick.address.contains("%s") && site_key(&quick.address).is_some();
        if !fine || self.quick_sites.contains(&quick) {
            return false;
        }
        self.quick_sites.retain(|known| known.site != quick.site);
        self.quick_sites.insert(0, quick);
        self.quick_sites.truncate(MOST_QUICK);
        true
    }

    /// Whether `url`'s light pages are darkened while Sonari is dark.
    pub fn darken_for(&self, url: &str) -> bool {
        self.site(url).and_then(|s| s.darken).unwrap_or(self.darken)
    }

    /// What the address field takes `input` to mean, searching with the engine chosen.
    pub fn resolve_input(&self, input: &str) -> Option<String> {
        super::resolve_input_by(input, |words| self.search_url(words))
    }

    /// The same for what a person typed, which may be the path of a file.
    pub fn resolve_typed(&self, input: &str) -> Option<String> {
        super::resolve_typed_by(input, |words| self.search_url(words))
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
            drops_offered: false,
            glass_tabs: true,
            pages_in_tabs: PagesInTabs::Automatically,
            ctrl_click_opens_tab: true,
            new_tab_comes_forward: false,
            ctrl_number_switches_tabs: true,
            website_icons_in_tabs: true,
            always_show_titles: false,
            close_at_end: false,
            autofill_forms: true,
            save_passwords: true,
            search_engine: SearchEngine::Google,
            custom_engines: Vec::new(),
            custom_engine: None,
            engine_suggestions: true,
            sonari_suggestions: true,
            show_favorites_in_search: true,
            fraud_warning: true,
            javascript: true,
            tracking: TrackingLevel::Balanced,
            third_party_cookies: ThirdPartyCookies::BlockInPrivate,
            block_trackers: true,
            block_ads: true,
            https_first: false,
            theme: ThemeChoice::Device,
            deeper_dark: false,
            window_buttons: WindowButtons::Marbles,
            show_home_button: false,
            memory_saver: MemorySaver::Balanced,
            downloads_ask: false,
            downloads_show_done: true,
            downloads_in_parts: true,
            language: None,
            page_language: String::new(),
            hardware_acceleration: true,
            user_agent: UserAgent::Default,
            sensors: Permission::Allow,
            downloads: Permission::Ask,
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
            reader: ReaderSettings::default(),
            sites: BTreeMap::new(),
            show_full_address: false,
            color_in_tab_bar: true,
            show_develop: false,
            inspector: InspectorPlace::default(),
            viewport: Viewport::default(),
            favorites_bar: false,
            favorites_button: true,
            privacy_button: true,
            extension_bar: Default::default(),
            status_bar: false,
            sidebar: false,
            start_background: StartBackground::Wallpaper,
            start_picture: String::new(),
            start_soft: true,
            start_monitor: true,
            start_pages: super::start::StartPages::default(),
            reduce_motion: false,
            welcomed: true,
            news_told: String::new(),
            auto_update: true,
            close_tabs: CloseTabs::Manually,
            private_engine: None,
            quick_search: true,
            quick_sites: Vec::new(),
            preload_top: true,
            least_font: 0,
            offline_reading: false,
            style_sheet: String::new(),
            block_cookies: false,
            lock_private: false,
            darken: false,
            screen: Permission::Ask,
            profiles: super::profiles::Profiles::default(),
            translate: TranslateSettings::default(),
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
        self.reader.sanitize();
        for site in self.sites.values_mut() {
            site.zoom = site.zoom.map(clamp_zoom);
        }
        self.sites.retain(|key, site| !key.is_empty() && !site.is_empty());
        self.homepage = self.homepage.trim().to_string();
        if !FONT_SIZES.contains(&self.least_font) {
            self.least_font = 0;
        }
        self.quick_sites.retain(|quick| !quick.site.is_empty() && quick.address.contains("%s"));
        self.quick_sites.truncate(MOST_QUICK);
        self.profiles.sanitize();
        self.translate.sanitize();
        self.extension_bar.sanitize();
    }

    /// Whether the pages of `url`'s site may be translated.
    pub fn translates(&self, url: &str) -> bool {
        site_key(url).is_some() && !self.site(url).is_some_and(|site| site.keep_language)
    }

    /// Leaves the pages of `url`'s site in their own language, or not any more.
    pub fn keep_language(&mut self, url: &str, on: bool) {
        self.edit_site(url, |site| site.keep_language = on);
    }

    /// The profile links to `url` open in, when its site has one of its own that is still there.
    pub fn profile_for(&self, url: &str) -> Option<&str> {
        let id = self.site(url)?.opens_in.as_deref()?;
        self.profiles.get(id).filter(|_| self.profiles.several()).map(|profile| profile.id.as_str())
    }

    /// Profile `id` goes, and with it what sites had to do with it. Whether it was there.
    pub fn remove_profile(&mut self, id: &str) -> bool {
        let there = self.profiles.remove(id).is_some();
        if there {
            for site in self.sites.values_mut().filter(|site| site.opens_in.as_deref() == Some(id)) {
                site.opens_in = None;
            }
            self.sites.retain(|_, site| !site.is_empty());
        }
        there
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

    /// Whether `url`'s site may open `scheme`'s app without asking.
    pub fn opens_app(&self, url: &str, scheme: &str) -> bool {
        self.site(url).is_some_and(|s| s.apps.iter().any(|a| a.eq_ignore_ascii_case(scheme)))
    }

    /// Lets `url`'s site open `scheme`'s app without asking from now on.
    pub fn allow_app(&mut self, url: &str, scheme: &str) {
        let scheme = scheme.to_ascii_lowercase();
        self.edit_site(url, |site| {
            if !site.apps.contains(&scheme) {
                site.apps.push(scheme);
            }
        });
    }

    /// Whether `url`'s site was let load trackers.
    pub fn trackers_allowed(&self, url: &str) -> bool {
        self.site(url).is_some_and(|s| s.allow_trackers)
    }

    /// The sites let load trackers, in order.
    pub fn sites_with_trackers(&self) -> impl Iterator<Item = &str> {
        self.sites.iter().filter(|(_, site)| site.allow_trackers).map(|(key, _)| key.as_str())
    }

    /// Whether `url`'s pages that can be read open in the Reader by themselves.
    pub fn reader_for(&self, url: &str) -> bool {
        self.site(url).and_then(|s| s.reader).unwrap_or(self.reader.always)
    }

    /// Has `url`'s pages open in the Reader by themselves, or not: kept only where it is not what
    /// every other site does.
    pub fn read_site(&mut self, url: &str, on: bool) {
        let always = self.reader.always;
        self.edit_site(url, |site| site.reader = (on != always).then_some(on));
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
            PermissionKind::Downloads => self.downloads,
            PermissionKind::FileEditing => self.file_editing,
            PermissionKind::Clipboard => self.clipboard,
            PermissionKind::LocalFonts => self.local_fonts,
            PermissionKind::Midi => self.midi,
            PermissionKind::WindowManagement => self.window_management,
            PermissionKind::Screen => self.screen,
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
    Downloads,
    FileEditing,
    Clipboard,
    LocalFonts,
    Midi,
    WindowManagement,
    /// Showing the page a window, a tab or the whole screen.
    Screen,
}

impl PermissionKind {
    pub const ALL: [Self; 12] = [
        Self::Camera,
        Self::Microphone,
        Self::Screen,
        Self::Location,
        Self::Notifications,
        Self::Clipboard,
        Self::Downloads,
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
    fn the_close_button_and_the_darker_look_are_as_before_until_chosen_and_are_kept() {
        let old: SonariSettings = serde_json::from_str("{}").unwrap();
        assert!(!old.close_at_end && !old.deeper_dark, "a file of an older version");
        let chosen = SonariSettings { close_at_end: true, deeper_dark: true, ..old };
        let kept: SonariSettings = serde_json::from_str(&serde_json::to_string(&chosen).unwrap()).unwrap();
        assert!(kept.close_at_end && kept.deeper_dark);
    }

    #[test]
    fn a_site_may_be_let_open_an_app_and_forgets_it_on_reset() {
        use super::*;
        let mut set = SonariSettings::default();
        assert!(!set.opens_app("https://www.roblox.com/games/1", "roblox-player"));
        set.allow_app("https://www.roblox.com/games/1", "Roblox-Player");
        assert!(set.opens_app("https://roblox.com/", "roblox-player"));
        assert!(!set.opens_app("https://roblox.com/", "zoommtg"));
        assert!(!set.opens_app("https://example.com/", "roblox-player"));
        let json = serde_json::to_string(&set).unwrap();
        let back: SonariSettings = serde_json::from_str(&json).unwrap();
        assert!(back.opens_app("https://roblox.com/", "roblox-player"));
        set.edit_site("https://roblox.com/", |site| site.apps.clear());
        assert!(!set.opens_app("https://roblox.com/", "roblox-player"));
        assert!(set.site("https://roblox.com/").is_none(), "a site with nothing of its own is forgotten");
    }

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
    fn a_site_opens_in_the_reader_when_told_and_is_forgotten_when_it_is_as_the_rest() {
        let mut s = SonariSettings::default();
        assert!(!s.reader_for("https://a.com/x"));
        s.read_site("https://www.a.com/x", true);
        assert!(s.reader_for("https://a.com/y") && !s.reader_for("https://b.com"));
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<SonariSettings>(&text).unwrap(), s);
        s.read_site("https://a.com", false);
        assert!(s.sites.is_empty());
        s.reader.always = true;
        assert!(s.reader_for("https://b.com"));
        s.read_site("https://b.com", false);
        assert!(!s.reader_for("https://b.com") && s.reader_for("https://c.com"));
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
            window_buttons: WindowButtons::Windows,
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
        assert_eq!(old.window_buttons, WindowButtons::Marbles, "the Marbles, till Windows' are asked for");
        assert_eq!(old.tracking, TrackingLevel::Balanced, "what the file does not say keeps its default");
        assert_eq!(MemorySaver::Maximum.minutes(), Some(5));
        assert!(UserAgent::Default.string().is_none() && UserAgent::Safari.string().is_some());
    }

    #[test]
    fn a_site_let_load_trackers_is_kept_and_forgotten_once_it_is_not() {
        let mut set = SonariSettings::default();
        assert!(set.block_trackers && set.block_ads && set.privacy_button, "on from the start");
        set.edit_site("https://www.shop.example/cart", |site| site.allow_trackers = true);
        assert!(set.trackers_allowed("https://shop.example/") && !set.trackers_allowed("https://news.example/"));
        assert_eq!(set.sites_with_trackers().collect::<Vec<_>>(), ["shop.example"]);
        let kept = serde_json::to_string(&set).unwrap();
        let mut back: SonariSettings = serde_json::from_str(&kept).unwrap();
        back.sanitize();
        assert_eq!(back, set);
        back.edit_site("https://shop.example/", |site| site.allow_trackers = false);
        assert!(back.sites.is_empty());
        let old: SonariSettings = serde_json::from_str("{}").unwrap();
        assert!(old.block_trackers && old.block_ads, "a file from before has them on");
    }

    #[test]
    fn a_start_page_gone_wrong_does_not_take_the_other_settings() {
        let raw = r#"{"homepage":"https://a.com","start_soft":false,"start_pages":{"pages":7,"current":"x"}}"#;
        let set: SonariSettings = serde_json::from_str(raw).unwrap();
        assert_eq!((set.homepage.as_str(), set.start_soft), ("https://a.com", false));
        assert_eq!(set.start_pages, Default::default());
        // A file from before there were widgets.
        let old: SonariSettings = serde_json::from_str(r#"{"start_monitor":false}"#).unwrap();
        assert!(old.start_pages.pages.is_empty() && !old.start_monitor);
    }

    #[test]
    fn a_profile_from_before_the_welcome_screen_is_not_welcomed_and_speaks_as_mako() {
        use super::*;
        let old: SonariSettings = serde_json::from_str("{}").unwrap();
        assert!(old.welcomed);
        assert_eq!(old.language, None);
        assert_eq!(old.spoken(LanguagePreference::PtBr, Language::FrFr), Language::PtBr);
        assert_eq!(old.spoken(LanguagePreference::Auto, Language::FrFr), Language::FrFr);

        let new = SonariSettings::first_run(true);
        assert!(!new.welcomed && new.language.is_none());
        let alone = SonariSettings::first_run(false);
        assert_eq!(alone.spoken(LanguagePreference::EnUs, Language::ItIt), Language::ItIt, "Windows' own");
        // It is kept from one run to the next.
        let again: SonariSettings = serde_json::from_str(&serde_json::to_string(&alone).unwrap()).unwrap();
        assert_eq!(again, alone);
    }

    #[test]
    fn the_news_are_told_once_to_who_knew_sonari_before_them() {
        let of = |text: &str| Version::parse(text).expect("a version");
        let mut old: SonariSettings = serde_json::from_str("{}").expect("a file of before");
        assert!(old.has_news(of("1.0.4")));
        old.news_told = "1.0.4".into();
        assert!(!old.has_news(of("1.0.4")) && !old.has_news(of("1.0.3")), "neither again nor of one before");
        assert!(old.has_news(of("1.0.10")), "as numbers");
        old.reset();
        assert!(!old.has_news(of("1.0.4")), "a reset does not bring them back");
        old.news_told = "what".into();
        assert!(old.has_news(of("1.0.4")));
        assert!(!SonariSettings::first_run(true).has_news(of("1.0.4")), "all of it is new to them");
    }

    #[test]
    fn a_reset_leaves_the_language_and_does_not_bring_the_welcome_back() {
        use super::*;
        let mut set = SonariSettings { language: Some(LanguagePreference::DeDe), favorites_bar: false, ..SonariSettings::default() };
        set.reset();
        assert_eq!(set, SonariSettings { language: Some(LanguagePreference::DeDe), ..SonariSettings::default() });
        assert!(set.welcomed);
        assert_eq!(set.spoken(LanguagePreference::EnUs, Language::FrFr), Language::DeDe);
    }

    #[test]
    fn every_language_can_be_chosen_once() {
        use super::*;
        let all = SonariSettings::languages();
        assert_eq!(all[..2], [None, Some(LanguagePreference::Auto)]);
        let spoken: Vec<Language> = all[2..].iter().map(|choice| choice.unwrap().resolve(Language::default())).collect();
        assert_eq!(spoken, Language::ALL);
    }

    #[test]
    fn a_site_searched_in_is_searched_by_its_name() {
        let mut set = SonariSettings::default();
        let quick = |site: &str, address: &str| QuickSite { site: site.into(), address: address.into() };
        assert!(set.learn_quick(quick("en.wikipedia.org", "https://en.wikipedia.org/w/index.php?search=%s")));
        assert!(!set.learn_quick(quick("en.wikipedia.org", "https://en.wikipedia.org/w/index.php?search=%s")), "known already");
        assert!(!set.learn_quick(quick("a.example", "https://a.example/?q=")), "nowhere for the words to go");
        assert!(!set.learn_quick(quick("a.example", "javascript:%s")));
        let sun = Some("https://en.wikipedia.org/w/index.php?search=sun+king".to_string());
        assert_eq!(set.quick_url("wikipedia sun king"), sun);
        assert_eq!(set.quick_url(" En.Wikipedia.org  sun king "), sun);
        for not in ["wikipedia", "wikipedia ", "wiki sun", "en sun", "org sun"] {
            assert_eq!(set.quick_url(not), None, "{not}");
        }
        set.quick_search = false;
        assert_eq!(set.quick_url("wikipedia sun"), None);
    }

    #[test]
    fn a_private_window_searches_as_the_others_until_told_otherwise() {
        let mut set = SonariSettings::default();
        assert_eq!(set.private_search_url("a b"), set.search_url("a b"));
        set.private_engine = Some(SearchEngine::DuckDuckGo);
        assert!(set.private_search_url("a b").contains("duckduckgo.com") && !set.search_url("a b").contains("duckduckgo.com"));
    }

    #[test]
    fn a_reset_leaves_the_profiles() {
        let mut set = SonariSettings { least_font: 200, block_cookies: true, ..SonariSettings::default() };
        set.sanitize();
        assert_eq!(set.least_font, 0, "no such size");
        let id = set.profiles.add("Escola", Default::default(), Default::default(), false).unwrap();
        set.reset();
        assert!(set.profiles.get(&id).is_some() && !set.block_cookies);
    }
}
