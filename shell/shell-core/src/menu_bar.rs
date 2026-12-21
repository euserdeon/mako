use serde::{Deserialize, Serialize};

use crate::appearance::AccentColor;
use crate::i18n::{Language, LanguagePreference, ui_strings};
use crate::window::{IconBitmap, WindowId};

/// Controls visibility of the battery indicator in the top menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatteryDisplayMode {
    /// Automatically show only on laptops / devices with a battery.
    #[default]
    Auto,
    Always,
    Never,
}

/// Controls visibility of the System Tray item (and pinned tray icons) in the top menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayDisplayMode {
    /// Automatically show whenever Mako is replacing the Windows taskbar.
    #[default]
    Auto,
    Always,
    Never,
}

impl TrayDisplayMode {
    pub const fn is_visible(self, replace_taskbar: bool) -> bool {
        match self {
            Self::Auto => replace_taskbar,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

/// Controls when upcoming Calendar events appear in the top menu bar's live pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuBarEventMode {
    /// Show events currently in progress or starting within 2 hours.
    #[default]
    Upcoming,
    /// Show events currently in progress or starting within 15 minutes.
    Soon,
    /// Never show Calendar events in the menu bar live pill.
    Never,
}

impl MenuBarEventMode {
    pub const fn lookahead_minutes(self) -> i64 {
        match self {
            Self::Upcoming => 120,
            Self::Soon => 15,
            Self::Never => 0,
        }
    }
}

/// Maximum number of individually pinned System Tray icons displayed directly on the top menu bar.
pub const MAX_PINNED_TRAY_BAR_ICONS: usize = 8;

/// Global keyboard shortcut that opens Mako Spotlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotlightHotkey {
    #[default]
    AltSpace,
    CtrlSpace,
    CtrlAltSpace,
    AltS,
}

impl SpotlightHotkey {
    pub const ALL: [Self; 4] = [
        Self::AltSpace,
        Self::CtrlSpace,
        Self::CtrlAltSpace,
        Self::AltS,
    ];

    pub const fn label(self, t: &crate::i18n::SettingsStrings) -> &'static str {
        match self {
            Self::AltSpace => t.shortcut_alt_space,
            Self::CtrlSpace => t.shortcut_ctrl_space,
            Self::CtrlAltSpace => t.shortcut_ctrl_alt_space,
            Self::AltS => t.shortcut_alt_s,
        }
    }
}

/// When the bar slides away, to come back with the pointer at the top of its display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuBarHideMode {
    Never,
    /// Over an app in full screen.
    #[default]
    FullScreen,
    /// With a window at the top of its display.
    WithWindow,
    Always,
}

impl MenuBarHideMode {
    pub const ALL: [Self; 4] = [Self::Always, Self::WithWindow, Self::FullScreen, Self::Never];

    /// Whether the bar is to be away now.
    pub const fn hides(self, full_screen: bool, window_under: bool) -> bool {
        match self {
            Self::Never => false,
            Self::FullScreen => full_screen,
            Self::WithWindow => full_screen || window_under,
            Self::Always => true,
        }
    }

    /// Whether windows are kept below the bar. One that gets out of their way keeps no place.
    pub const fn keeps_its_place(self) -> bool {
        matches!(self, Self::Never | Self::FullScreen)
    }
}

/// What the bar is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuBarStyle {
    /// Nothing: its text straight on the desktop.
    Clear,
    /// What is behind it, blurred, with some of its colour over it.
    #[default]
    Frosted,
    /// The Dock's glass, which bends and lights what is behind it at its edge.
    LiquidGlass,
}

/// Where the bar lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuBarShape {
    /// Along the whole top edge.
    #[default]
    Attached,
    /// A little off the edges, with round ends, as the Dock is.
    Floating,
}

/// When what the bar is made of shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuBarBackground {
    /// With a window right under it.
    #[default]
    WithWindow,
    Always,
}

/// Whether the bar is light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuBarTone {
    /// As the rest of Mako's glass.
    #[default]
    Mako,
    Light,
    Dark,
}

/// How the bar looks (Settings → Menu Bar → Appearance).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuBarLook {
    pub style: MenuBarStyle,
    pub shape: MenuBarShape,
    pub background: MenuBarBackground,
    pub tone: MenuBarTone,
    /// How much of its colour there is over what is behind it, in hundredths.
    pub opacity: u8,
    /// How far what is behind it is blurred, in hundredths: half is as the Dock's glass has it.
    pub blur: u8,
    /// Its colour, when it is not the Dock's.
    pub tint: Option<AccentColor>,
}

impl MenuBarLook {
    const OPACITY: u8 = 35;
    const BLUR: u8 = 50;

    /// `0..=1`.
    pub fn opacity(&self) -> f32 {
        f32::from(self.opacity.min(100)) / 100.0
    }

    /// `0..=1`.
    pub fn blur(&self) -> f32 {
        f32::from(self.blur.min(100)) / 100.0
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = (opacity.clamp(0.0, 1.0) * 100.0).round() as u8;
    }

    pub fn set_blur(&mut self, blur: f32) {
        self.blur = (blur.clamp(0.0, 1.0) * 100.0).round() as u8;
    }

    /// How many times as far as the Dock's glass it blurs.
    pub fn blur_scale(&self) -> f32 {
        self.blur() * 100.0 / f32::from(Self::BLUR)
    }

    /// The tone of its glass where the Dock's is `own`: the Dock's at the opacity it comes with,
    /// clear at the start of the slider and all colour at its end.
    pub fn glass_tone(&self, own: f32) -> f32 {
        let start = f32::from(Self::OPACITY) / 100.0;
        let opacity = self.opacity();
        if opacity <= start {
            own * opacity / start
        } else {
            own + (1.0 - own) * (opacity - start) / (1.0 - start)
        }
    }

    /// Whether what it is made of shows, with a window right under it or not.
    pub const fn shows(&self, window_under: bool) -> bool {
        match self.style {
            MenuBarStyle::Clear => false,
            _ => window_under || matches!(self.background, MenuBarBackground::Always),
        }
    }
}

impl Default for MenuBarLook {
    fn default() -> Self {
        Self {
            style: MenuBarStyle::default(),
            shape: MenuBarShape::default(),
            background: MenuBarBackground::default(),
            tone: MenuBarTone::default(),
            opacity: Self::OPACITY,
            blur: Self::BLUR,
            tint: None,
        }
    }
}

/// Persistent configuration for the Mako top menu bar, embedded inside `dock.json`.
///
/// Settings → Menu Bar edits it; it travels with [`crate::Appearance`] to the Dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuBarConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub look: MenuBarLook,
    /// Show the menu bar on all connected monitors (secondary monitors subtly dimmed until focused).
    #[serde(default = "default_true")]
    pub multi_monitor: bool,
    #[serde(default)]
    pub show_battery: BatteryDisplayMode,
    #[serde(default)]
    pub show_battery_percentage: bool,
    /// Visibility of the System Tray button and pinned tray app icons in the top menu bar.
    #[serde(default)]
    pub show_tray: TrayDisplayMode,
    /// `None` = follow Windows regional 12h/24h format, `Some(true)` = 24h, `Some(false)` = 12h.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_24h: Option<bool>,
    /// What all of Mako speaks, not only the menu bar.
    #[serde(default)]
    pub language: LanguagePreference,
    /// Whether it hides over an app in full screen: all there was to choose before `hide`, which
    /// a file of then still says.
    #[serde(default = "default_true")]
    pub auto_hide_fullscreen: bool,
    /// When it hides otherwise: both are read as `hide_mode`.
    #[serde(default)]
    pub hide: MenuBarHideMode,
    /// How long the pointer rests at the top of the display before a hidden bar comes, in
    /// milliseconds.
    #[serde(default = "MenuBarConfig::default_reveal_delay")]
    pub reveal_delay_ms: u32,
    #[serde(default = "default_true")]
    pub search_hotkey_enabled: bool,
    /// Global shortcut key combination that opens Spotlight when `search_hotkey_enabled` is on.
    #[serde(default)]
    pub spotlight_hotkey: SpotlightHotkey,
    /// Show a live countdown pill in the top menu bar while a Calendar timer is active.
    #[serde(default = "default_true")]
    pub show_live_timer: bool,
    /// Show the next Calendar event in the top menu bar live pill.
    #[serde(default)]
    pub show_next_event: MenuBarEventMode,
    /// Show a compact Now Playing media pill in the top menu bar when media is active.
    #[serde(default = "default_true")]
    pub show_now_playing: bool,
    /// Enable quick actions, timers, alarms, and Calendar search inside Spotlight.
    #[serde(default = "default_true")]
    pub spotlight_quick_actions: bool,
    /// Include open desktop windows in Spotlight search results.
    #[serde(default = "default_true")]
    pub spotlight_open_windows: bool,
    /// Record copied text snippets in memory so Spotlight can search clipboard history.
    #[serde(default = "default_true")]
    pub spotlight_clipboard_history: bool,
}

const fn default_true() -> bool {
    true
}

impl MenuBarConfig {
    /// The bar beside the island, which says what the island shows already no second time.
    #[must_use]
    pub fn beside(self, island: &crate::island::IslandPreferences) -> Self {
        use crate::island::IslandModule::{Music, Timers};
        let timers = island.has(Timers);
        Self {
            show_now_playing: self.show_now_playing && !island.has(Music),
            show_live_timer: self.show_live_timer && !timers,
            show_next_event: if timers { MenuBarEventMode::Never } else { self.show_next_event },
            ..self
        }
    }

    const fn default_reveal_delay() -> u32 {
        200
    }

    pub const fn hide_mode(&self) -> MenuBarHideMode {
        if self.auto_hide_fullscreen { self.hide } else { MenuBarHideMode::Never }
    }

    pub const fn set_hide_mode(&mut self, mode: MenuBarHideMode) {
        self.hide = mode;
        self.auto_hide_fullscreen = !matches!(mode, MenuBarHideMode::Never);
    }
}

impl Default for MenuBarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            look: MenuBarLook::default(),
            multi_monitor: true,
            show_battery: BatteryDisplayMode::Auto,
            show_battery_percentage: false,
            show_tray: TrayDisplayMode::Auto,
            clock_24h: None,
            language: LanguagePreference::default(),
            auto_hide_fullscreen: true,
            hide: MenuBarHideMode::default(),
            reveal_delay_ms: Self::default_reveal_delay(),
            search_hotkey_enabled: true,
            spotlight_hotkey: SpotlightHotkey::AltSpace,
            show_live_timer: true,
            show_next_event: MenuBarEventMode::Upcoming,
            show_now_playing: true,
            spotlight_quick_actions: true,
            spotlight_open_windows: true,
            spotlight_clipboard_history: true,
        }
    }
}

/// Left-side menus on the top menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TopBarMenuKind {
    Mako,
    App,
    File,
    Edit,
    View,
    Go,
    Window,
    Help,
}

impl TopBarMenuKind {
    pub const ALL: [Self; 8] = [
        Self::Mako,
        Self::App,
        Self::File,
        Self::Edit,
        Self::View,
        Self::Go,
        Self::Window,
        Self::Help,
    ];
}

/// Right-side system status and control items (left to right).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TopBarSystemItem {
    Tray,
    /// Compact Now Playing media pill (when audio/video playback is active).
    NowPlaying,
    /// Dynamic live timer countdown or imminent calendar event pill.
    Live,
    Battery,
    Network,
    Search,
    ControlCenter,
    Clock,
}

impl TopBarSystemItem {
    pub const ALL: [Self; 8] = [
        Self::Tray,
        Self::NowPlaying,
        Self::Live,
        Self::Battery,
        Self::Network,
        Self::Search,
        Self::ControlCenter,
        Self::Clock,
    ];
}

/// Unique identifier for any interactive trigger on the top menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TopBarItemId {
    Left(TopBarMenuKind),
    Right(TopBarSystemItem),
    /// An individually pinned System Tray icon sitting directly on the menu bar (`0..MAX_PINNED_TRAY_BAR_ICONS`).
    TrayPin(u8),
}

/// Snapshot of a live third-party application icon discovered in the Windows System Tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayIconEntry {
    /// Stable normalized key used for pinning (`exe` stem when known, otherwise normalized title).
    pub id: String,
    /// Short human-readable app title shown in the Tray popover and context menu.
    pub title: String,
    /// Cleaned live tooltip text from Windows (may include status info like "OBS — Recording").
    pub tooltip: String,
    /// Exact raw UI Automation element name used to re-locate and invoke the live icon.
    pub uia_name: String,
    /// Resolved executable path when matched against `NotifyIconSettings` or running processes.
    pub exe_path: Option<String>,
    /// Premultiplied BGRA app icon bitmap when resolved.
    pub icon: Option<IconBitmap>,
    /// Whether this icon lives inside the Windows overflow flyout rather than the main tray strip.
    pub is_overflow: bool,
    /// Whether the user has pinned this app directly onto Mako's top menu bar.
    pub is_pinned: bool,
}

/// Strips Unicode bidirectional control characters and collapses multi-line Windows tray tooltips
/// into a crisp single-line label.
pub fn sanitize_tray_tooltip(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| {
            !matches!(
                c,
                '\u{200E}'
                    | '\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
        })
        .collect();
    let mut parts = Vec::new();
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }
    parts.join(" · ")
}

/// Produces a stable, lowercase pin key for a tray item (`exe` stem when known, else normalized title).
pub fn normalize_tray_pin_key(exe_path: Option<&str>, title: &str) -> String {
    if let Some(exe) = exe_path {
        let id = crate::window::normalize_app_id(exe, title);
        if !id.is_empty() && id != "app" {
            return id;
        }
    }
    let clean = sanitize_tray_tooltip(title);
    let mut out = String::with_capacity(clean.len());
    let mut prev_sep = false;
    for ch in clean.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('-');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_end_matches('-').to_string();
    if trimmed.is_empty() {
        "tray-item".to_string()
    } else {
        trimmed
    }
}

pub use crate::tray_filter::{is_builtin_windows_tray_exe, is_builtin_windows_tray_item};

/// Selects live tray items that are pinned by the user, preserving the user's pin order
/// and capping at `max_count`.
pub fn select_pinned_tray_items(
    items: &[TrayIconEntry],
    pinned_keys: &[String],
    max_count: usize,
) -> Vec<TrayIconEntry> {
    if max_count == 0 || pinned_keys.is_empty() || items.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(pinned_keys.len().min(max_count));
    for key in pinned_keys {
        if out.len() >= max_count {
            break;
        }
        let norm = key.trim().to_ascii_lowercase();
        if norm.is_empty() {
            continue;
        }
        if let Some(found) = items.iter().find(|it| it.id == norm)
            && !out.iter().any(|existing: &TrayIconEntry| existing.id == found.id)
        {
            let mut pinned = found.clone();
            pinned.is_pinned = true;
            out.push(pinned);
        }
    }
    out
}

/// A window belonging to the currently active application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveAppWindow {
    pub id: WindowId,
    pub title: String,
    pub is_focused: bool,
    pub is_minimized: bool,
}

/// Snapshot of the currently focused application shown in the top menu bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveAppInfo {
    pub app_id: String,
    pub display_name: String,
    pub exe_path: String,
    pub hwnd: Option<WindowId>,
    pub pid: u32,
    pub is_finder_or_desktop: bool,
    pub windows: Vec<ActiveAppWindow>,
}

impl Default for ActiveAppInfo {
    fn default() -> Self {
        Self::finder_desktop()
    }
}

impl ActiveAppInfo {
    pub fn finder_desktop() -> Self {
        Self {
            app_id: "mako-finder".to_string(),
            display_name: "Finder".to_string(),
            exe_path: "mako-finder.exe".to_string(),
            hwnd: None,
            pid: 0,
            is_finder_or_desktop: true,
            windows: Vec::new(),
        }
    }
}

/// Windows power plan / energy mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PowerMode {
    PowerSaver,
    #[default]
    Balanced,
    HighPerformance,
}

/// Live system battery status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    pub present: bool,
    pub percent: u8,
    pub ac_online: bool,
    pub charging: bool,
    pub remaining_secs: Option<u32>,
    pub power_mode: PowerMode,
}

impl Default for BatteryStatus {
    fn default() -> Self {
        Self {
            present: false,
            percent: 100,
            ac_online: true,
            charging: false,
            remaining_secs: None,
            power_mode: PowerMode::Balanced,
        }
    }
}

impl BatteryStatus {
    pub const fn is_critical(&self) -> bool {
        self.present && !self.ac_online && self.percent <= 15
    }

    pub const fn should_show(&self, mode: BatteryDisplayMode) -> bool {
        match mode {
            BatteryDisplayMode::Auto => self.present,
            BatteryDisplayMode::Always => true,
            BatteryDisplayMode::Never => false,
        }
    }
}

/// Network transport state reflected in the top menu bar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NetworkKind {
    Wifi { ssid: String, signal_pct: u8 },
    Ethernet,
    #[default]
    Disconnected,
}

/// A discovered nearby Wi-Fi network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal_pct: u8,
    pub secured: bool,
    pub connected: bool,
}

/// Live network state for the Wi-Fi / Network icon and panel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetworkStatus {
    pub kind: NetworkKind,
    pub wifi_enabled: bool,
    pub wifi_supported: bool,
    pub available_networks: Vec<WifiNetwork>,
}

/// Active audio output endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// What a paired Bluetooth device is, read from its class of device (classic) or its
/// appearance (Low Energy). It only chooses the device's symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BluetoothKind {
    Headphones,
    Speaker,
    Keyboard,
    Mouse,
    Phone,
    Computer,
    Gamepad,
    #[default]
    Other,
}

/// A Bluetooth device paired with this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothDevice {
    /// The device's Windows id (`Bluetooth#…` or `BluetoothLE#…`), given back to connect it.
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub kind: BluetoothKind,
}

/// Who may send to this PC with Windows' Nearby sharing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NearbySharing {
    /// The PC cannot share nearby (no Bluetooth, or a policy turns it off).
    #[default]
    Unavailable,
    Off,
    MyDevices,
    Everyone,
}

/// Live media session metadata (SMTC / Now Playing).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaPlaybackState {
    pub active: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub thumbnail: Option<IconBitmap>,
}

impl MediaPlaybackState {
    /// The cover of what is playing, if anything is.
    pub fn cover(&self) -> Option<&IconBitmap> {
        self.thumbnail.as_ref().filter(|_| self.active)
    }
}

/// Compact Now Playing summary displayed as a clickable pill in the top menu bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowPlayingPill {
    pub label: String,
    pub playing: bool,
}

/// Builds a compact menu bar Now Playing pill from the current SMTC playback state.
///
/// Returns `None` when no media session is active or the track has no title.
pub fn format_now_playing_pill(media: &MediaPlaybackState) -> Option<NowPlayingPill> {
    if !media.active {
        return None;
    }
    let title = media.title.trim();
    if title.is_empty() {
        return None;
    }
    let artist = media.artist.trim();
    let label = if artist.is_empty() {
        title.to_string()
    } else {
        format!("{title} — {artist}")
    };
    Some(NowPlayingPill {
        label,
        playing: media.playing,
    })
}

/// Aggregated state for the Control Center glass panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlCenterState {
    pub wifi_enabled: bool,
    pub wifi_label: String,
    /// The PC has a Wi-Fi adapter; without one, Control Center shows the wired network instead.
    pub wifi_supported: bool,
    /// A wired (Ethernet) connection is up.
    pub ethernet_connected: bool,
    pub bluetooth_available: bool,
    pub bluetooth_enabled: bool,
    pub dnd_enabled: bool,
    pub brightness: Option<u8>,
    pub volume: u8,
    pub muted: bool,
    pub audio_devices: Vec<AudioDevice>,
    pub media: MediaPlaybackState,
    /// Paired Bluetooth devices, connected ones first.
    pub bluetooth_devices: Vec<BluetoothDevice>,
    pub nearby_sharing: NearbySharing,
}

impl Default for ControlCenterState {
    fn default() -> Self {
        Self {
            wifi_enabled: false,
            wifi_label: String::new(),
            wifi_supported: false,
            ethernet_connected: false,
            bluetooth_available: false,
            bluetooth_enabled: false,
            dnd_enabled: false,
            brightness: None,
            volume: 50,
            muted: false,
            audio_devices: Vec::new(),
            media: MediaPlaybackState::default(),
            bluetooth_devices: Vec::new(),
            nearby_sharing: NearbySharing::default(),
        }
    }
}

/// Formats the compact top-bar clock string (`Qua 1 Abr  09:41` or `Wed Apr 1  9:41 AM`).
pub fn format_menu_bar_clock(
    month: u8,
    day: u8,
    weekday_sun0: u8,
    hour24: u8,
    minute: u8,
    lang: Language,
    use_24h: bool,
) -> String {
    let s = ui_strings(lang);
    let wd = s.weekdays_short[(weekday_sun0 as usize) % 7];
    let mo = s.months_short[(month.saturating_sub(1) as usize) % 12];
    let time_part = if use_24h {
        format!("{hour24:02}:{minute:02}")
    } else {
        let suffix = if hour24 < 12 { "AM" } else { "PM" };
        let h12 = match hour24 % 12 {
            0 => 12,
            h => h,
        };
        format!("{h12}:{minute:02} {suffix}")
    };
    match lang {
        Language::PtBr => format!("{wd} {day} {mo}  {time_part}"),
        Language::EnUs => format!("{wd} {mo} {day}  {time_part}"),
    }
}

/// Formats a full localized date heading for the Calendar popover (e.g. `Quarta-feira, 1 de Abril`).
pub fn format_calendar_heading(
    month: u8,
    day: u8,
    weekday_sun0: u8,
    lang: Language,
) -> String {
    let s = ui_strings(lang);
    let wd = s.weekdays_full[(weekday_sun0 as usize) % 7];
    let mo = s.months_full[(month.saturating_sub(1) as usize) % 12];
    match lang {
        Language::PtBr => format!("{wd}, {day} de {mo}"),
        Language::EnUs => format!("{wd}, {mo} {day}"),
    }
}

/// Formats estimated remaining battery time (e.g. `"3h 42min"`).
pub fn format_remaining_time(secs: u32) -> String {
    let total_mins = secs / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else {
        format!("{mins} min")
    }
}

/// Pure Gregorian calendar math for the monthly mini-calendar grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarCell {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub in_current_month: bool,
    pub is_today: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarMonth {
    pub year: i32,
    pub month: u8,
    pub cells: [CalendarCell; 42],
}

impl CalendarMonth {
    pub const fn is_leap_year(year: i32) -> bool {
        (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
    }

    pub const fn days_in_month(year: i32, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if Self::is_leap_year(year) {
                    29
                } else {
                    28
                }
            }
            _ => 30,
        }
    }

    /// Sakamoto's algorithm: returns `0 = Sunday .. 6 = Saturday`.
    pub const fn weekday_sun0(year: i32, month: u8, day: u8) -> u8 {
        const OFFSETS: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let y = if month < 3 { year - 1 } else { year };
        let m = if month >= 1 && month <= 12 {
            month as usize - 1
        } else {
            0
        };
        let wd = (y + y / 4 - y / 100 + y / 400 + OFFSETS[m] + day as i32) % 7;
        let normalized = if wd < 0 { wd + 7 } else { wd };
        normalized as u8
    }

    pub const fn prev_month(year: i32, month: u8) -> (i32, u8) {
        if month <= 1 {
            (year - 1, 12)
        } else {
            (year, month - 1)
        }
    }

    pub const fn next_month(year: i32, month: u8) -> (i32, u8) {
        if month >= 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        }
    }

    pub fn build(year: i32, month: u8, today: (i32, u8, u8)) -> Self {
        let month = month.clamp(1, 12);
        let first_wd = Self::weekday_sun0(year, month, 1) as usize;
        let days_this = Self::days_in_month(year, month);
        let (prev_y, prev_m) = Self::prev_month(year, month);
        let days_prev = Self::days_in_month(prev_y, prev_m);
        let (next_y, next_m) = Self::next_month(year, month);

        let mut cells = [CalendarCell {
            year,
            month,
            day: 1,
            in_current_month: false,
            is_today: false,
        }; 42];

        for (i, cell) in cells.iter_mut().enumerate() {
            let (cy, cm, cd, in_curr) = if i < first_wd {
                let d = days_prev - (first_wd - 1 - i) as u8;
                (prev_y, prev_m, d, false)
            } else if i < first_wd + days_this as usize {
                let d = (i - first_wd + 1) as u8;
                (year, month, d, true)
            } else {
                let d = (i - first_wd - days_this as usize + 1) as u8;
                (next_y, next_m, d, false)
            };
            *cell = CalendarCell {
                year: cy,
                month: cm,
                day: cd,
                in_current_month: in_curr,
                is_today: (cy, cm, cd) == today,
            };
        }

        Self { year, month, cells }
    }
}

/// Spotlight universal search item category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightItemKind {
    Calculator,
    Converter,
    OpenWindow,
    Clipboard,
    Timer,
    Alarm,
    CalendarEvent,
    Action,
    Setting,
    App,
    Folder,
    RecentFile,
}

/// Single searchable/launchable entry in Mako Universal Search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotlightItem {
    pub kind: SpotlightItemKind,
    pub title: String,
    pub subtitle: String,
    pub target: String,
}

/// Folds common Latin diacritics to ASCII lowercase so queries like `"calendario"` or
/// `"configuracoes"` match `"Calendário"` and `"Configurações"` naturally.
pub fn fold_latin_lower(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars().flat_map(char::to_lowercase) {
        let mapped = match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'ý' | 'ÿ' => 'y',
            other => other,
        };
        out.push(mapped);
    }
    out
}

/// Case- and diacritic-insensitive fuzzy match scorer for Spotlight search (`None` = no match).
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q_norm = fold_latin_lower(query.trim());
    let q: Vec<char> = q_norm.chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(0);
    }
    let cand_lower = fold_latin_lower(candidate);
    let cand_chars: Vec<char> = cand_lower.chars().collect();

    if cand_lower == q_norm {
        return Some(10_000);
    }
    if cand_lower.starts_with(&q_norm) {
        return Some(6_000 - cand_chars.len() as i32);
    }
    if let Some(pos) = cand_lower.find(&q_norm) {
        let word_bonus = if pos == 0
            || matches!(
                cand_lower.as_bytes().get(pos.saturating_sub(1)),
                Some(b' ' | b'-' | b'_' | b'\\')
            ) {
            1_200
        } else {
            0
        };
        return Some(3_000 + word_bonus - pos as i32 * 10 - cand_chars.len() as i32);
    }

    // Subsequence fuzzy match with consecutive & word-boundary bonuses.
    let mut qi = 0;
    let mut score = 500i32;
    let mut prev_match: Option<usize> = None;
    for (ci, &ch) in cand_chars.iter().enumerate() {
        if ch == q[qi] {
            if let Some(pm) = prev_match {
                if ci == pm + 1 {
                    score += 80;
                } else {
                    score -= ((ci - pm) as i32).min(40);
                }
            }
            if ci == 0 || matches!(cand_chars[ci - 1], ' ' | '-' | '_' | '\\' | '/') {
                score += 60;
            }
            prev_match = Some(ci);
            qi += 1;
            if qi == q.len() {
                return Some(score - cand_chars.len() as i32);
            }
        }
    }
    None
}

/// Evaluates safe arithmetic expressions for Spotlight quick calculations.
///
/// Supports `+`, `-`, `*`, `x`, `×`, `/`, `÷`, `%`, `^`, parentheses, unary `+`/`-`,
/// `sqrt(...)`, `pi`, `e`, and natural percentage phrasing like `15% de 240` or `15% of 240`.
pub fn evaluate_calculator_expr(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }

    // Require at least one digit and either an operator, parentheses, or math function so
    // plain numbers or app names like "7-Zip" aren't spuriously hijacked as calculations.
    let has_digit = trimmed.chars().any(|c| c.is_ascii_digit());
    if !has_digit {
        return None;
    }

    // Normalize friendly percentage forms: "15% de 240" or "15% of 240" -> "(15/100)*240".
    let lower = trimmed.to_lowercase();
    let normalized = if let Some(idx) = lower.find("% de ").or_else(|| lower.find("% of ")) {
        let lhs = trimmed[..idx].trim();
        let rhs = trimmed[idx + 5..].trim();
        format!("(({lhs})/100)*({rhs})")
    } else {
        trimmed
            .replace(['×', '·'], "*")
            .replace('÷', "/")
            .replace(',', ".")
    };

    let tokens = tokenize_calc(&normalized)?;
    // Require at least one operator/function to count as an active expression.
    let has_op = tokens.iter().any(|t| {
        matches!(
            t,
            CalcToken::Plus
                | CalcToken::Minus
                | CalcToken::Star
                | CalcToken::Slash
                | CalcToken::Percent
                | CalcToken::Caret
                | CalcToken::Sqrt
        )
    });
    if !has_op {
        return None;
    }

    let mut parser = CalcParser {
        tokens: &tokens,
        pos: 0,
    };
    let val = parser.parse_expr()?;
    if parser.pos != tokens.len() || !val.is_finite() {
        return None;
    }

    Some(format_calc_number(val))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CalcToken {
    Num(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
    Sqrt,
}

fn tokenize_calc(s: &str) -> Option<Vec<CalcToken>> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b.is_ascii_digit() || b == b'.' {
            let start = i;
            let mut dots = 0;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                if bytes[i] == b'.' {
                    dots += 1;
                }
                i += 1;
            }
            if dots > 1 {
                return None;
            }
            let num: f64 = s[start..i].parse().ok()?;
            out.push(CalcToken::Num(num));
            continue;
        }
        if b.is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let word = s[start..i].to_ascii_lowercase();
            match word.as_str() {
                "sqrt" => out.push(CalcToken::Sqrt),
                "pi" => out.push(CalcToken::Num(std::f64::consts::PI)),
                "e" => out.push(CalcToken::Num(std::f64::consts::E)),
                "x" => out.push(CalcToken::Star),
                _ => return None,
            }
            continue;
        }
        match b {
            b'+' => out.push(CalcToken::Plus),
            b'-' => out.push(CalcToken::Minus),
            b'*' => out.push(CalcToken::Star),
            b'/' => out.push(CalcToken::Slash),
            b'%' => out.push(CalcToken::Percent),
            b'^' => out.push(CalcToken::Caret),
            b'(' => out.push(CalcToken::LParen),
            b')' => out.push(CalcToken::RParen),
            _ => return None,
        }
        i += 1;
    }
    Some(out)
}

struct CalcParser<'a> {
    tokens: &'a [CalcToken],
    pos: usize,
}

impl CalcParser<'_> {
    fn peek(&self) -> Option<CalcToken> {
        self.tokens.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(tok) = self.peek() {
            match tok {
                CalcToken::Plus => {
                    self.pos += 1;
                    lhs += self.parse_term()?;
                }
                CalcToken::Minus => {
                    self.pos += 1;
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        while let Some(tok) = self.peek() {
            match tok {
                CalcToken::Star => {
                    self.pos += 1;
                    lhs *= self.parse_power()?;
                }
                CalcToken::Slash => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs.abs() < f64::EPSILON {
                        return None;
                    }
                    lhs /= rhs;
                }
                CalcToken::Percent => {
                    self.pos += 1;
                    // Trailing `%` scales by 0.01 unless followed by a rhs number for modulo.
                    if matches!(
                        self.peek(),
                        Some(CalcToken::Num(_) | CalcToken::LParen | CalcToken::Sqrt)
                    ) {
                        let rhs = self.parse_power()?;
                        if rhs.abs() < f64::EPSILON {
                            return None;
                        }
                        lhs %= rhs;
                    } else {
                        lhs *= 0.01;
                    }
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if matches!(self.peek(), Some(CalcToken::Caret)) {
            self.pos += 1;
            let exp = self.parse_power()?;
            Some(base.powf(exp))
        } else {
            Some(base)
        }
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek()? {
            CalcToken::Plus => {
                self.pos += 1;
                self.parse_unary()
            }
            CalcToken::Minus => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            CalcToken::Sqrt => {
                self.pos += 1;
                let v = self.parse_primary()?;
                if v < 0.0 { None } else { Some(v.sqrt()) }
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            CalcToken::Num(n) => {
                self.pos += 1;
                Some(n)
            }
            CalcToken::LParen => {
                self.pos += 1;
                let inner = self.parse_expr()?;
                if matches!(self.peek(), Some(CalcToken::RParen)) {
                    self.pos += 1;
                    Some(inner)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

fn format_calc_number(val: f64) -> String {
    let rounded = val.round();
    if (val - rounded).abs() < 1e-9 && val.abs() < 1e15 {
        format!("{}", rounded as i64)
    } else {
        let s = format!("{val:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_of_the_bar_is_kept_and_an_old_file_has_the_default_one() {
        let old: MenuBarConfig = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert_eq!(old.look, MenuBarLook::default());
        let part: MenuBarLook = serde_json::from_str(r#"{"style":"liquid_glass"}"#).unwrap();
        assert_eq!(part, MenuBarLook { style: MenuBarStyle::LiquidGlass, ..Default::default() });

        let mut look = MenuBarLook {
            style: MenuBarStyle::LiquidGlass,
            shape: MenuBarShape::Floating,
            background: MenuBarBackground::Always,
            tone: MenuBarTone::Dark,
            tint: Some(AccentColor::Purple),
            ..MenuBarLook::default()
        };
        look.set_opacity(0.123);
        look.set_blur(7.0);
        assert_eq!((look.opacity(), look.blur()), (0.12, 1.0));
        let config = MenuBarConfig { look, ..MenuBarConfig::default() };
        let back: MenuBarConfig =
            serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(back, config);
        // Written by hand: never past the end of its slider.
        let wild: MenuBarLook = serde_json::from_str(r#"{"opacity":250,"blur":180}"#).unwrap();
        assert_eq!((wild.opacity(), wild.blur()), (1.0, 1.0));
    }

    #[test]
    fn when_the_bar_hides_is_kept_and_an_old_file_still_says_it() {
        let read = |json: &str| serde_json::from_str::<MenuBarConfig>(json).unwrap();
        assert_eq!(read("{}").hide_mode(), MenuBarHideMode::FullScreen);
        assert_eq!(read(r#"{"auto_hide_fullscreen":true}"#).hide_mode(), MenuBarHideMode::FullScreen);
        assert_eq!(read(r#"{"auto_hide_fullscreen":false}"#).hide_mode(), MenuBarHideMode::Never);
        for mode in MenuBarHideMode::ALL {
            let mut config = MenuBarConfig::default();
            config.set_hide_mode(mode);
            config.reveal_delay_ms = 75;
            let back = read(&serde_json::to_string(&config).unwrap());
            assert_eq!((back.hide_mode(), back.reveal_delay_ms), (mode, 75));
        }
    }

    #[test]
    fn the_bar_hides_for_what_it_was_told_to() {
        use MenuBarHideMode::{Always, FullScreen, Never, WithWindow};
        let hides = |mode: MenuBarHideMode| {
            [(false, false), (false, true), (true, false)].map(|(full, under)| mode.hides(full, under))
        };
        assert_eq!(hides(Never), [false, false, false]);
        assert_eq!(hides(FullScreen), [false, false, true]);
        assert_eq!(hides(WithWindow), [false, true, true]);
        assert_eq!(hides(Always), [true, true, true]);
        let keep = MenuBarHideMode::ALL.map(MenuBarHideMode::keeps_its_place);
        assert_eq!(keep, [false, false, true, true]);
    }

    #[test]
    fn the_bar_shows_what_it_is_made_of_when_it_is_asked_to() {
        let of = |style, background| MenuBarLook { style, background, ..Default::default() };
        for style in [MenuBarStyle::Frosted, MenuBarStyle::LiquidGlass] {
            assert!(!of(style, MenuBarBackground::WithWindow).shows(false));
            assert!(of(style, MenuBarBackground::WithWindow).shows(true));
            assert!(of(style, MenuBarBackground::Always).shows(false));
        }
        assert!(!of(MenuBarStyle::Clear, MenuBarBackground::Always).shows(true));
    }

    #[test]
    fn its_glass_is_the_docks_until_its_opacity_is_changed() {
        let mut look = MenuBarLook::default();
        assert!((look.glass_tone(0.12) - 0.12).abs() < 1e-6);
        assert!((look.blur_scale() - 1.0).abs() < 1e-6);
        let mut last = -1.0;
        for step in 0..=20 {
            look.set_opacity(step as f32 / 20.0);
            let tone = look.glass_tone(0.12);
            assert!(tone > last, "more colour with every step");
            last = tone;
        }
        assert_eq!(last, 1.0);
        look.set_opacity(0.0);
        assert_eq!(look.glass_tone(0.12), 0.0);
    }

    #[test]
    fn clock_formats_localized_date_and_time() {
        assert_eq!(
            format_menu_bar_clock(4, 1, 3, 9, 41, Language::PtBr, true),
            "Qua 1 Abr  09:41"
        );
        assert_eq!(
            format_menu_bar_clock(4, 1, 3, 9, 41, Language::EnUs, false),
            "Wed Apr 1  9:41 AM"
        );
        assert_eq!(
            format_menu_bar_clock(12, 25, 5, 14, 5, Language::EnUs, false),
            "Fri Dec 25  2:05 PM"
        );
    }

    #[test]
    fn calendar_month_handles_leap_years_and_today() {
        assert!(CalendarMonth::is_leap_year(2024));
        assert!(!CalendarMonth::is_leap_year(2026));
        assert_eq!(CalendarMonth::days_in_month(2024, 2), 29);
        assert_eq!(CalendarMonth::days_in_month(2026, 2), 28);
        // 2026-04-01 is Wednesday (3)
        assert_eq!(CalendarMonth::weekday_sun0(2026, 4, 1), 3);

        let cal = CalendarMonth::build(2026, 4, (2026, 4, 1));
        assert_eq!(cal.cells[3].day, 1);
        assert!(cal.cells[3].in_current_month);
        assert!(cal.cells[3].is_today);
        assert!(!cal.cells[2].in_current_month);
        assert_eq!(cal.cells[2].day, 31); // March 31
    }

    #[test]
    fn calculator_evaluates_expressions_and_ignores_app_names() {
        assert_eq!(evaluate_calculator_expr("24 * 18"), Some("432".to_string()));
        assert_eq!(
            evaluate_calculator_expr("(150 + 30) / 4"),
            Some("45".to_string())
        );
        assert_eq!(evaluate_calculator_expr("2^10"), Some("1024".to_string()));
        assert_eq!(
            evaluate_calculator_expr("15% de 240"),
            Some("36".to_string())
        );
        assert_eq!(
            evaluate_calculator_expr("sqrt(81) + 1"),
            Some("10".to_string())
        );
        assert_eq!(evaluate_calculator_expr("7-Zip"), None);
        assert_eq!(evaluate_calculator_expr("Finder"), None);
        assert_eq!(evaluate_calculator_expr("10 / 0"), None);
    }

    #[test]
    fn fuzzy_matcher_ranks_prefix_higher_than_subsequence() {
        let exact = fuzzy_score("finder", "Finder").unwrap();
        let prefix = fuzzy_score("fin", "Finder").unwrap();
        let subseq = fuzzy_score("fdr", "Finder").unwrap();
        assert!(exact > prefix);
        assert!(prefix > subseq);
        assert!(fuzzy_score("xyz", "Finder").is_none());
    }

    #[test]
    fn tray_display_mode_auto_follows_replace_taskbar_and_survives_old_json() {
        assert!(TrayDisplayMode::Auto.is_visible(true));
        assert!(!TrayDisplayMode::Auto.is_visible(false));
        assert!(TrayDisplayMode::Always.is_visible(false));
        assert!(!TrayDisplayMode::Never.is_visible(true));

        let legacy_json = r#"{"enabled":true,"multi_monitor":true}"#;
        let cfg: MenuBarConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(cfg.show_tray, TrayDisplayMode::Auto);

        let rt = serde_json::to_string(&MenuBarConfig {
            show_tray: TrayDisplayMode::Always,
            ..MenuBarConfig::default()
        })
        .unwrap();
        let parsed: MenuBarConfig = serde_json::from_str(&rt).unwrap();
        assert_eq!(parsed.show_tray, TrayDisplayMode::Always);
    }

    #[test]
    fn tray_tooltip_sanitization_and_builtin_filtering_work() {
        let raw = "\u{202A}Microsoft 365\nEm segundo plano\u{202C}";
        assert_eq!(
            sanitize_tray_tooltip(raw),
            "Microsoft 365 · Em segundo plano"
        );
        assert_eq!(
            normalize_tray_pin_key(Some(r"C:\Program Files\obs-studio\bin\64bit\obs64.exe"), "OBS"),
            "obs64"
        );
        assert_eq!(normalize_tray_pin_key(None, "Parsec 150-104a"), "parsec-150-104a");

        assert!(is_builtin_windows_tray_item(
            "Mostrar ícones ocultos",
            "SystemTrayIcon",
            "SystemTray.ShowHiddenIconsButton"
        ));
        assert!(is_builtin_windows_tray_item("Show Hidden Icons", "", ""));
        assert!(!is_builtin_windows_tray_item(
            "Discord",
            "NotifyItemIcon",
            "SystemTray.NormalButton"
        ));
        assert!(!is_builtin_windows_tray_item(
            "OBS Studio",
            "NotifyItemIcon",
            "SystemTray.NotifyIconView"
        ));

        // Built-in Volume / Network / Battery / Explorer icons are filtered out, while USB eject stays.
        assert!(is_builtin_windows_tray_exe(
            Some(r"C:\Windows\explorer.exe"),
            "Alto-falantes (Realtek Audio): 74%"
        ));
        assert!(is_builtin_windows_tray_exe(
            Some(r"C:\Windows\System32\SndVol.exe"),
            "Volume"
        ));
        assert!(is_builtin_windows_tray_exe(
            Some(r"C:\Windows\explorer.exe"),
            "Rede: Acesso à Internet"
        ));
        assert!(!is_builtin_windows_tray_exe(
            Some(r"C:\Windows\explorer.exe"),
            "Remover Hardware com Segurança e Ejetar Mídia"
        ));
        assert!(!is_builtin_windows_tray_exe(
            Some(r"C:\Users\Daniel\AppData\Local\Discord\app\Discord.exe"),
            "Discord"
        ));
    }

    #[test]
    fn select_pinned_tray_items_preserves_order_and_caps_max() {
        let make = |id: &str| TrayIconEntry {
            id: id.to_string(),
            title: id.to_string(),
            tooltip: id.to_string(),
            uia_name: id.to_string(),
            exe_path: None,
            icon: None,
            is_overflow: true,
            is_pinned: false,
        };
        let live = vec![make("steam"), make("discord"), make("obs64")];
        let pins = vec![
            "obs64".to_string(),
            "missing".to_string(),
            "discord".to_string(),
            "obs64".to_string(),
        ];
        let selected = select_pinned_tray_items(&live, &pins, 2);
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0].id, "obs64");
        assert_eq!(selected[1].id, "discord");
        assert!(selected[0].is_pinned);
    }

    #[test]
    fn live_menu_bar_and_spotlight_settings_round_trip_and_survive_legacy_json() {
        let legacy: MenuBarConfig = serde_json::from_str("{}").unwrap();
        assert!(legacy.show_live_timer);
        assert_eq!(legacy.show_next_event, MenuBarEventMode::Upcoming);
        assert!(legacy.show_now_playing);
        assert_eq!(legacy.spotlight_hotkey, SpotlightHotkey::AltSpace);
        assert!(legacy.spotlight_quick_actions);
        assert!(legacy.spotlight_open_windows);
        assert!(legacy.spotlight_clipboard_history);

        let custom = MenuBarConfig {
            show_live_timer: false,
            show_next_event: MenuBarEventMode::Soon,
            show_now_playing: false,
            spotlight_hotkey: SpotlightHotkey::CtrlSpace,
            spotlight_quick_actions: false,
            spotlight_open_windows: false,
            spotlight_clipboard_history: false,
            ..MenuBarConfig::default()
        };
        let encoded = serde_json::to_string(&custom).unwrap();
        let decoded: MenuBarConfig = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, custom);
        assert_eq!(MenuBarEventMode::Upcoming.lookahead_minutes(), 120);
        assert_eq!(MenuBarEventMode::Soon.lookahead_minutes(), 15);
        assert_eq!(MenuBarEventMode::Never.lookahead_minutes(), 0);
    }

    #[test]
    fn now_playing_pill_formats_active_tracks_and_hides_when_idle() {
        assert_eq!(format_now_playing_pill(&MediaPlaybackState::default()), None);
        assert_eq!(
            format_now_playing_pill(&MediaPlaybackState {
                active: true,
                playing: true,
                title: "   ".into(),
                artist: "Artist".into(),
                thumbnail: None,
            }),
            None
        );
        let pill = format_now_playing_pill(&MediaPlaybackState {
            active: true,
            playing: true,
            title: "Instant Crush".into(),
            artist: "Daft Punk".into(),
            thumbnail: None,
        })
        .unwrap();
        assert_eq!(pill.label, "Instant Crush — Daft Punk");
        assert!(pill.playing);

        let no_artist = format_now_playing_pill(&MediaPlaybackState {
            active: true,
            playing: false,
            title: "Podcast Episode 42".into(),
            artist: String::new(),
            thumbnail: None,
        })
        .unwrap();
        assert_eq!(no_artist.label, "Podcast Episode 42");
        assert!(!no_artist.playing);
    }
}
