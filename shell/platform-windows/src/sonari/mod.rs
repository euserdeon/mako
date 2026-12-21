//! Sonari, Mako's web browser (`mako-sonari.exe`), in the Golden Gate window shared with
//! Settings, Calendar and Activity Monitor, made after Safari: Separate and Compact tab
//! layouts, the Smart Search field with its Top Hit, the Start Page, the sidebar (Bookmarks,
//! Reading List, History), the tab overview, Favorites, pinned tabs, private windows and
//! Safari's settings, pane by pane.
//!
//! - `layout.rs`: the chrome's geometry, in pixels.
//! - `scene.rs`: the chrome drawn on the CPU canvas.
//! - `pages.rs`: the Start Page, the tab overview and the sidebar.
//! - `prefs.rs`: the settings page.
//! - `menus.rs`: the glass menus and what they do.
//! - `input.rs`: mouse, keyboard and the window's events.
//! - `web.rs` and `image.rs`: the pages, on the WebView2 runtime Windows keeps up to date.

mod controls;
mod corner;
mod dialog;
mod dialogs;
mod errors;
mod extensions;
mod find;
mod find_ui;
mod extensions_ui;
mod fade;
mod favicons;
mod glass;
mod history_page;
mod marks;
mod menu_look;
mod monitor;
mod downloads_page;
mod downloads_view;
mod image;
mod import;
mod input;
mod layout;
mod menus;
mod pages;
mod prefs;
mod scene;
mod sheets;
mod space;
mod start_work;
mod site_panel;
mod site_ui;
mod status;
mod store;
mod suggestions;
mod transitions;
mod web;

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mako_chrome::{ChromeAnimation, WindowCapabilities, WindowChromeState};
use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::geom::inflate;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens, Typography};
use mako_ui::widgets::chrome::Lights;
use mako_ui::widgets::text_field::TextField;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::library::Library;
use shell_core::sonari::settings::{
    NewPage, OpensWith, SonariSettings, TabLayout, site_key, zoom_step,
};
use shell_core::sonari::suggest::{SuggestionKind, completion, suggest};
use shell_core::sonari::{
    BLANK_URL, DOWNLOADS_URL, HISTORY_URL, OwnPage, SETTINGS_URL, SonariPreferences, Tabs,
    display_address, editable_address, own_page,
    encode_query, is_address, is_own_page,
};
use shell_core::{
    Appearance, DockConfig, IconBitmap, Language, MonitorMetrics, ScreenRect, SonariStrings,
    set_active_language,
};
use shell_ports::{FontSourcePort, PortError};
use shell_ui::{AnchorPlacement, RectF};

use crate::app_window::{
    AppWindowConfig, MakoAppWindow, WinModifiers, vk, windows_apps_use_dark_theme,
};
use crate::dpi::{all_monitors_metrics, pointer_monitor_metrics};
use crate::finder_fonts::Win32FontSource;
use crate::settings::dock_config_path;
use crate::system_ui_language;

use self::layout::{Hit, Layout, LayoutInput};
use self::menus::{Action, PendingMenu};
use self::pages::{
    Entry, OverviewGeom, PageHit, SideLine, SideRow, SidebarGeom, SidebarList, StartData,
    StartGeom, overview_geometry, sidebar_geometry, start_geometry,
};
use mako_ui::cupertino as cup;
use shell_core::i18n::fill;
use shell_core::sonari::is_dark_color;
use self::prefs::{Pane, PrefHit, PrefsGeom};
use self::scene::{Scene, View};
use self::downloads_view::DownloadHit;
use self::suggestions::{Fetcher, Line, ListGeom};
use self::web::DownloadEnd;
use shell_core::sonari::downloads::DownloadState;
use self::web::{Note, Web};

const DEFAULT_SIZE: (f32, f32) = (1240.0, 840.0);
const MIN_SIZE: (i32, i32) = (560, 380);
const PRESENT_ATTEMPTS: u8 = 3;
/// Characters the address field takes.
const ADDRESS_MOST: usize = 8192;
/// The argument that makes a window private.
const PRIVATE_ARG: &str = "--private";
/// How long a notice stays in the address field.
const NOTICE_FOR: Duration = Duration::from_millis(2600);
/// How often the library is written while pages load.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// How many lines Start Page sections show.
const START_ROWS: usize = 6;

/// `%APPDATA%\MakoShell\sonari.json`: the window, the settings, pinned tabs and the session.
pub fn default_sonari_prefs_path() -> PathBuf {
    data_dir().join("sonari.json")
}

/// `%APPDATA%\MakoShell\sonari-library.json`: Favorites, the Reading List and History.
fn default_library_path() -> PathBuf {
    data_dir().join("sonari-library.json")
}

fn data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("MakoShell")
}

/// A browser's name as Settings shows it.
fn browser_name(t: &SonariStrings, browser: import::Browser) -> &'static str {
    match browser {
        import::Browser::Chrome => t.browser_chrome,
        import::Browser::Edge => t.browser_edge,
        import::Browser::Brave => t.browser_brave,
        import::Browser::Vivaldi => t.browser_vivaldi,
        import::Browser::Opera => t.browser_opera,
        import::Browser::Firefox => t.browser_firefox,
    }
}

/// When `path` was last written.
fn file_stamp(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn write_atomically(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Hands `url` to the program Windows opens it with (a `mailto:` to the mail app).
fn open_external(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let target = windows::core::HSTRING::from(url);
    // SAFETY: Asks the shell to open an address with its own program.
    unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            &target,
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Mako's colours in light or dark, whatever the interface is set to (a page's colour or a
/// private window decides, not the setting).
fn tokens(appearance: &Appearance, dark: bool) -> ThemeTokens {
    let mut look = *appearance;
    look.interface = if dark {
        shell_core::InterfaceTheme::Dark
    } else {
        shell_core::InterfaceTheme::Light
    };
    ThemeTokens::from_appearance(&look, dark)
}

/// Blurs opaque `pixels` with a box of `radius` across, then down (twice of it is close to a
/// gaussian).
fn soften(pixels: &mut [u32], w: usize, h: usize, radius: usize) {
    if w == 0 || h == 0 || radius == 0 {
        return;
    }
    let mut line = Vec::new();
    let mut pass = |pixels: &mut [u32], count: usize, len: usize, at: &dyn Fn(usize, usize) -> usize| {
        for n in 0..count {
            line.clear();
            line.extend((0..len).map(|i| pixels[at(n, i)]));
            let mut sum = [0u32; 3];
            let take = |p: u32| [(p >> 16) & 255, (p >> 8) & 255, p & 255];
            let span = (radius * 2 + 1) as u32;
            for i in 0..=radius * 2 {
                let c = take(line[i.saturating_sub(radius).min(len - 1)]);
                for k in 0..3 {
                    sum[k] += c[k];
                }
            }
            for i in 0..len {
                pixels[at(n, i)] = 0xFF00_0000 | ((sum[0] / span) << 16) | ((sum[1] / span) << 8) | (sum[2] / span);
                let out = take(line[i.saturating_sub(radius)]);
                let inn = take(line[(i + radius + 1).min(len - 1)]);
                for k in 0..3 {
                    sum[k] = sum[k] + inn[k] - out[k];
                }
            }
        }
    };
    pass(pixels, h, w, &|row, i| row * w + i);
    pass(pixels, w, h, &|col, i| i * w + col);
}

/// Files Safari calls "safe" to open once downloaded: pictures, movies, sounds, PDF and text.
fn is_safe_file(path: &str) -> bool {
    const SAFE: [&str; 18] = [
        "pdf", "txt", "jpg", "jpeg", "png", "gif", "webp", "heic", "bmp", "mp3", "wav", "m4a",
        "flac", "ogg", "mp4", "mov", "webm", "mkv",
    ];
    std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SAFE.iter().any(|s| e.eq_ignore_ascii_case(s)))
}

/// Opens the folder `path` is in, with it selected.
fn show_in_folder(path: &str) {
    let _ = std::process::Command::new("explorer.exe")
        .arg(format!("/select,{path}"))
        .spawn();
}

/// The language tag the pages are asked in.
const fn page_language(lang: Language) -> &'static str {
    match lang {
        Language::PtBr => "pt-BR",
        Language::EnUs => "en-US",
    }
}

fn opening_rect(
    stored: Option<(i32, i32, i32, i32)>,
    work_areas: &[ScreenRect],
    monitor: MonitorMetrics,
) -> ScreenRect {
    if let Some((x, y, width, height)) = stored {
        let reachable = work_areas.iter().any(|area| {
            let across = (x + width).min(area.x + area.width) - x.max(area.x);
            let down = (y + 48).min(area.y + area.height) - y.max(area.y);
            across >= 160 && down >= 24
        });
        if reachable && width >= MIN_SIZE.0 && height >= MIN_SIZE.1 {
            return ScreenRect::new(x, y, width, height);
        }
    }
    let area = monitor.work_area;
    let width = ((DEFAULT_SIZE.0 * monitor.dpi_scale).round() as i32).min(area.width - 24);
    let height = ((DEFAULT_SIZE.1 * monitor.dpi_scale).round() as i32).min(area.height - 24);
    ScreenRect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn window_config(rect: ScreenRect, dark: bool, glass: bool, title: &str) -> AppWindowConfig {
    AppWindowConfig {
        class_name: "MakoSonariWindow".to_string(),
        title: title.to_string(),
        initial_rect: rect,
        min_size: MIN_SIZE,
        dark_mode: dark,
        enable_glass_backdrop: glass,
        golden_gate_frame: true,
        accept_drops: false,
        auto_capture_on_lbutton: false,
        capabilities: WindowCapabilities::STANDARD,
    }
}

/// What a key does in Sonari, wherever the keyboard is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    FocusAddress,
    NewTab,
    NewWindow,
    NewPrivateWindow,
    CloseTab,
    ReopenTab,
    NextTab,
    PreviousTab,
    /// The tab at this place (Ctrl+1 is the first).
    Tab(usize),
    LastTab,
    Reload,
    Stop,
    Back,
    Forward,
    Home,
    ZoomIn,
    ZoomOut,
    ActualSize,
    Print,
    SaveAs,
    Settings,
    AddFavorite,
    AddReadingList,
    ToggleSidebar,
    ShowHistory,
    /// The History page (Chrome's Ctrl+H).
    OpenHistory,
    ToggleFavoritesBar,
    ToggleStatusBar,
    Overview,
    WebInspector,
    ShowDownloads,
    Find,
    FindNext,
    FindPrevious,
}

const VK_B: u16 = b'B' as u16;
const VK_D: u16 = b'D' as u16;
const VK_F: u16 = b'F' as u16;
const VK_G: u16 = b'G' as u16;
const VK_H: u16 = b'H' as u16;
const VK_I: u16 = b'I' as u16;
const VK_L: u16 = b'L' as u16;
const VK_N: u16 = b'N' as u16;
const VK_P: u16 = b'P' as u16;
const VK_R: u16 = b'R' as u16;
const VK_S: u16 = b'S' as u16;
const VK_T: u16 = b'T' as u16;
const VK_W: u16 = b'W' as u16;
const VK_Y: u16 = b'Y' as u16;
const VK_F4: u16 = 0x73;
const VK_F6: u16 = 0x75;
const VK_OEM_COMMA: u16 = 0xBC;
const VK_OEM_PERIOD: u16 = 0xBE;
/// `/` on US layouts.
const VK_OEM_2: u16 = 0xBF;
/// `\` on US layouts.
const VK_OEM_5: u16 = 0xDC;

/// Safari's keys, with Ctrl for Command, as Windows browsers have them.
fn command_for(key: u16, mods: WinModifiers) -> Option<Command> {
    let ctrl = mods.ctrl && !mods.alt;
    let alt = mods.alt && !mods.ctrl;
    let shift = mods.shift;
    Some(match key {
        VK_L if ctrl && !shift => Command::FocusAddress,
        VK_D if alt => Command::FocusAddress,
        VK_F6 if !mods.ctrl && !mods.alt => Command::FocusAddress,
        VK_T if ctrl && shift => Command::ReopenTab,
        VK_T if ctrl => Command::NewTab,
        VK_N if ctrl && shift => Command::NewPrivateWindow,
        VK_N if ctrl => Command::NewWindow,
        VK_W | VK_F4 if ctrl && !shift => Command::CloseTab,
        vk::TAB if ctrl && shift => Command::PreviousTab,
        vk::TAB if ctrl => Command::NextTab,
        vk::PAGE_DOWN if ctrl => Command::NextTab,
        vk::PAGE_UP if ctrl => Command::PreviousTab,
        vk::OEM_CLOSE_BRACKET if ctrl && shift => Command::NextTab,
        vk::OEM_OPEN_BRACKET if ctrl && shift => Command::PreviousTab,
        0x31..=0x38 if ctrl && !shift => Command::Tab(usize::from(key - 0x31)),
        0x39 if ctrl && !shift => Command::LastTab,
        vk::F5 if !mods.alt => Command::Reload,
        VK_R if ctrl && !shift => Command::Reload,
        VK_OEM_PERIOD if ctrl => Command::Stop,
        vk::LEFT if alt => Command::Back,
        vk::RIGHT if alt => Command::Forward,
        vk::OEM_OPEN_BRACKET if ctrl => Command::Back,
        vk::OEM_CLOSE_BRACKET if ctrl => Command::Forward,
        vk::BROWSER_BACK => Command::Back,
        vk::BROWSER_FORWARD => Command::Forward,
        VK_H if ctrl && shift => Command::Home,
        VK_H if ctrl => Command::OpenHistory,
        vk::HOME if alt => Command::Home,
        vk::OEM_PLUS | vk::ADD if ctrl => Command::ZoomIn,
        vk::OEM_MINUS | vk::SUBTRACT if ctrl => Command::ZoomOut,
        0x30 if ctrl => Command::ActualSize,
        k if k == vk::NUMPAD0 && ctrl => Command::ActualSize,
        VK_P if ctrl && !shift => Command::Print,
        VK_F if ctrl && !shift => Command::Find,
        VK_G if ctrl && !shift => Command::FindNext,
        VK_G if ctrl && shift => Command::FindPrevious,
        VK_S if ctrl && !shift => Command::SaveAs,
        VK_OEM_COMMA if ctrl => Command::Settings,
        VK_D if ctrl && shift => Command::AddReadingList,
        VK_D if ctrl => Command::AddFavorite,
        VK_L if ctrl && shift => Command::ToggleSidebar,
        VK_Y if ctrl => Command::ShowHistory,
        VK_B if ctrl && shift => Command::ToggleFavoritesBar,
        VK_OEM_2 if ctrl => Command::ToggleStatusBar,
        VK_OEM_5 if ctrl && shift => Command::Overview,
        VK_I if ctrl && shift => Command::WebInspector,
        0x4A if ctrl && !shift => Command::ShowDownloads,
        _ => return None,
    })
}

/// The keys Sonari keeps while a page has the keyboard. Zoom, print, stop and the inspector
/// stay the page's own: the engine does them the same way.
fn claims(key: u16, mods: WinModifiers) -> bool {
    !matches!(
        command_for(key, mods),
        None | Some(
            Command::ZoomIn
                | Command::ZoomOut
                | Command::ActualSize
                | Command::Print
                | Command::Stop
                | Command::WebInspector
        )
    )
}

/// The thin bar under the address while the page in front loads.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Progress {
    value: f32,
    shown: bool,
    finishing: bool,
}

impl Progress {
    fn start(&mut self) {
        *self = Self {
            value: 0.08,
            shown: true,
            finishing: false,
        };
    }

    fn finish(&mut self) {
        if self.shown {
            self.finishing = true;
        }
    }

    fn hide(&mut self) {
        *self = Self::default();
    }

    /// Moves on by `dt` seconds. Returns whether it is still moving.
    fn step(&mut self, dt: f32) -> bool {
        if !self.shown {
            return false;
        }
        if self.finishing {
            self.value += (1.0 - self.value) * (1.0 - (-dt * 14.0).exp());
            if self.value > 0.995 {
                self.hide();
                return false;
            }
        } else {
            // Slows as it goes, and never gets there by itself.
            self.value += (0.9 - self.value) * (1.0 - (-dt * 0.9).exp());
        }
        true
    }

    fn shown(&self) -> Option<f32> {
        self.shown.then_some(self.value)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Damage {
    #[default]
    Clean,
    Chrome,
    /// Only the Start Page's system monitor (its measures changed).
    Monitor,
    /// The whole window, with Sonari's own surfaces as they were laid out (a hover changed).
    Redraw,
    /// The whole window, laid out again.
    Full,
}

impl Damage {
    fn mark(&mut self, next: Self) {
        *self = match (*self, next) {
            (Self::Full, _) | (_, Self::Full) => Self::Full,
            (Self::Redraw, _) | (_, Self::Redraw) => Self::Redraw,
            // Two places apart: the whole window.
            (Self::Chrome, Self::Monitor) | (Self::Monitor, Self::Chrome) => Self::Redraw,
            (Self::Chrome, _) | (_, Self::Chrome) => Self::Chrome,
            (Self::Monitor, _) | (_, Self::Monitor) => Self::Monitor,
            _ => Self::Clean,
        };
    }
}

/// What the area under the chrome shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    Web,
    Start,
    Settings,
    Downloads,
    History,
    Overview,
    /// The page in front did not load: Sonari's own page says why.
    Error,
}

/// What a file or folder dialog for an extension answered: its kind, and the path or none.
type Picked = (extensions_ui::Pick, Option<String>);

/// Sonari's own surfaces as last laid out: drawn from on a full repaint, and read by the
/// mouse between repaints, so moving it costs nothing.
#[derive(Default)]
struct Surfaces {
    downloads: Option<downloads_page::PageGeom>,
    history: Option<history_page::PageGeom>,
    start: Option<(StartData, StartGeom)>,
    overview: Option<OverviewGeom>,
    sidebar: Option<(SidebarGeom, Vec<SideLine>)>,
    prefs: Option<(Vec<prefs::Group>, PrefsGeom)>,
    error: Option<errors::ErrorGeom>,
    ready: bool,
}

/// A tab held by the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TabDrag {
    index: usize,
    start_x: f32,
    dx: f32,
    moved: bool,
}

/// How long the reload arrow takes to turn once, in seconds.
const RELOAD_TURN: f32 = 0.55;

/// The popovers that have a pill under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PillOwner {
    Downloads,
    Corner,
}

struct SonariApp {
    prefs_path: PathBuf,
    prefs: SonariPreferences,
    library_path: PathBuf,
    library: Library,
    library_dirty: bool,
    last_save: Instant,
    /// When the library file was last read or written by this window.
    library_seen: Option<SystemTime>,
    last_favorite: Instant,
    appearance: Appearance,
    lang: Language,
    os_dark: bool,
    host_dark: bool,
    active: bool,
    minimized: bool,
    maximized: bool,
    closing: bool,
    present_failures: u8,
    width: u32,
    height: u32,
    scale: f32,
    frame: Vec<u32>,
    damage: Damage,
    scene: Scene,
    layout: Layout,
    tabs: Tabs,
    web: Web,
    engine_failed: bool,
    private: bool,
    field: TextField,
    field_focused: bool,
    completion: Option<String>,
    hovered: Option<Hit>,
    pressed: Option<Hit>,
    page_hover: Option<PageHit>,
    page_pressed: Option<PageHit>,
    pref_hover: Option<PrefHit>,
    chrome_state: WindowChromeState,
    chrome_anim: ChromeAnimation,
    progress: Progress,
    full_screen: bool,
    last_tick: Option<Instant>,
    icons: HashMap<u64, IconBitmap>,
    site_icons: HashMap<String, IconBitmap>,
    previews: HashMap<u64, IconBitmap>,
    overview: bool,
    overview_scroll: f32,
    /// The saved list open in the sidebar.
    sidebar_list: Option<SidebarList>,
    sidebar_scroll: f32,
    /// Each tab's page colour, for the toolbar.
    tints: HashMap<u64, u32>,
    /// The toolbar's colour on its way to the page's.
    fade: fade::Fade,
    start_scroll: f32,
    prefs_scroll: f32,
    pane: Pane,
    pref_field: Option<TextField>,
    drag: Option<TabDrag>,
    pending_menu: Option<PendingMenu>,
    chosen: Rc<Cell<Option<Option<Action>>>>,
    notice: Option<(&'static str, Instant)>,
    favorite_widths: Vec<f32>,
    /// The suggestions under the Smart Search field, and what draws them above the page.
    fetcher: Fetcher,
    engine_lines: Vec<String>,
    lines: Vec<Line>,
    selected: Option<usize>,
    top_layer: Option<crate::comp_backdrop::TopLayer>,
    list: Option<ListGeom>,
    list_dirty: bool,
    list_pixels: Vec<u32>,
    over_list: bool,
    /// The toolbar buttons' springs.
    buttons: mako_ui::widgets::button::ButtonPhysics<Hit>,
    surfaces: Surfaces,
    /// The settings' search, and whether it has the keyboard.
    prefs_search: TextField,
    prefs_search_focused: bool,
    about: prefs::About,
    /// Tabs sent to HTTPS first, with the `http://` address to fall back to.
    https_tries: HashMap<u64, String>,
    /// When each tab was last in front (Memory Saver puts the others to sleep).
    last_front: HashMap<u64, Instant>,
    /// A folder picker waiting for the window to be free, and what it answered.
    /// Getting extensions ready, what the engine has, what other browsers have, and the one
    /// waiting for a yes.
    installer: extensions::Installer,
    engine_extensions: Vec<web::ExtensionInfo>,
    elsewhere: Vec<extensions::Elsewhere>,
    pending_install: Option<extensions::Staged>,
    /// The store's own install waiting for the person's answer, and its `completeInstall`s.
    store_begin: Option<store::StoreWait>,
    store_complete: Vec<store::StoreWait>,
    /// A file or folder dialog asked for, and what it gave.
    pending_pick: Option<extensions_ui::Pick>,
    picked: Rc<Cell<Option<Picked>>>,
    /// The extensions' corner, where its parts are, and the extensions' icons.
    corner: Option<corner::Corner>,
    corner_geom: Option<corner::Geom>,
    ext_icons: HashMap<String, IconBitmap>,
    /// The site panel, where its parts are, and what each tab's page asked for.
    site_panel: Option<site_panel::SitePanel>,
    site_geom: Option<site_panel::Geom>,
    asked: HashMap<u64, Vec<shell_core::sonari::settings::PermissionKind>>,
    /// Find on Page: its search, where its parts are, and the layer it is drawn in.
    find: Option<find::FindBar>,
    find_geom: Option<find::Geom>,
    find_layer: Option<crate::comp_backdrop::TopLayer>,
    find_pixels: Vec<u32>,
    /// The keyboard is in the search field.
    find_focused: bool,
    /// The Settings page's switches, list and slider.
    controls: controls::Controls,
    /// When the reload arrow began its turn.
    reload_spun: Option<Instant>,
    /// When the tabs' loading arcs began turning.
    spin_epoch: Instant,
    /// The accent pill under the pointer in the open popover, as in Mako's menus.
    pill: menu_look::Pill,
    /// Which popover the pill is in.
    pill_in: Option<PillOwner>,
    /// The icons of the files' types, for files the Downloads popover has no icon of its own for.
    type_icons: crate::finder_fs::Win32FileIconProvider,
    /// The tabs whose next page comes from the address typed: its visit counts as typed.
    typed_next: std::collections::HashSet<u64>,
    /// The tab and the address of the link under the mouse.
    status: Option<(u64, String)>,
    /// The sidebar, strip, bar and tabs on their way.
    transitions: transitions::Transitions,
    /// The next layout moves there instead of jumping (a tab or a panel opened or closed).
    animate_next: bool,
    /// While parts slide, the pages keep this size and only move, so they are laid out once.
    hold: Option<(i32, i32)>,
    /// The tabs whose page failed to load, and why.
    errors: HashMap<u64, errors::PageError>,
    /// The page's context menu on screen, waiting for its choice.
    page_menu: Option<u64>,
    /// Where the mouse last was over the page, for its context menu.
    page_pointer: (f32, f32),
    /// Questions pages are asking, the oldest first.
    sheets: VecDeque<dialog::Sheet>,
    /// Where the parts of the sheet on screen are.
    sheet_geom: Option<dialog::Geom>,
    pending_folder: bool,
    folder_chosen: Rc<Cell<Option<Option<String>>>>,
    /// The other browsers found on this PC, in the order Settings lists them.
    browsers: Vec<import::Found>,
    importer: import::Importer,
    pending_import_file: bool,
    import_file_chosen: Rc<Cell<Option<Option<String>>>>,
    /// The desktop wallpaper, and the Start Page's background made from it.
    wallpaper: crate::app_kit::wallpaper::WallpaperProbe,
    start_backdrop: Option<((u32, u32, bool), IconBitmap)>,
    /// The picture behind the Start Page, decoded once, with where it came from.
    start_source: Option<(start_work::SourceKey, IconBitmap)>,
    /// NASA's picture of the day, and the one kept.
    space: space::Space,
    space_picture: Option<space::Picture>,
    /// What Sonari takes of the computer, while the Start Page shows it.
    monitor: monitor::Monitor,
    monitor_stats: Option<monitor::Stats>,
    /// Frames presented since the last measure, since when, and so how many a second.
    frames_drawn: u32,
    frames_since: Instant,
    frame_rate: f32,
    /// What the Start Page's picture was made from: its background, its picture, soft or not.
    start_seen: Option<(shell_core::sonari::settings::StartBackground, String, bool)>,
    /// The Downloads page's search, scroll and pointer.
    downloads_search: TextField,
    downloads_search_focused: bool,
    downloads_scroll: f32,
    download_page_hover: Option<downloads_page::PageItem>,
    /// The History page: its search, period, scroll, pointer, chosen lines and laid-out list.
    history_search: TextField,
    history_search_focused: bool,
    history_scroll: f32,
    history_period: shell_core::sonari::history::Period,
    history_selected: std::collections::HashSet<(String, i64)>,
    history_listing: history_page::Listing,
    /// The keys held when a page's item was pressed: Ctrl opens a line in a new tab.
    page_mods: WinModifiers,
    /// Sites' icons kept on disk.
    favicons: favicons::Store,
    file_icons: HashMap<String, IconBitmap>,
    /// The Downloads popover, and which engine download each line is.
    downloads_open: bool,
    download_keys: HashMap<u64, u64>,
    download_hover: Option<DownloadHit>,
    /// The popover shown above the page (the suggestions or Downloads), for the mouse.
    popover_panel: Option<RectF>,
    clock: Instant,
}

impl SonariApp {
    fn strings(&self) -> &'static SonariStrings {
        sonari_strings_in(self.lang)
    }

    fn settings(&self) -> &SonariSettings {
        &self.prefs.settings
    }

    fn palette(&self) -> ThemeTokens {
        tokens(&self.appearance, self.dark())
    }

    fn dark(&self) -> bool {
        self.private
            || match self.prefs.settings.theme {
                shell_core::sonari::settings::ThemeChoice::Device => self.appearance.interface.dark(self.os_dark),
                shell_core::sonari::settings::ThemeChoice::Light => false,
                shell_core::sonari::settings::ThemeChoice::Dark => true,
            }
    }

    fn surface(&self) -> Surface {
        if self.overview {
            return Surface::Overview;
        }
        match self.tabs.active().and_then(|t| own_page(&t.url)) {
            Some(OwnPage::NewTab) => Surface::Start,
            Some(OwnPage::Settings(_)) => Surface::Settings,
            Some(OwnPage::Downloads) => Surface::Downloads,
            Some(OwnPage::History) => Surface::History,
            None if self.tabs.active_id().is_some_and(|id| self.errors.contains_key(&id)) => Surface::Error,
            None => Surface::Web,
        }
    }

    /// The failure of the page in front, and the server it was for.
    fn front_error(&self) -> Option<(errors::PageError, String)> {
        if self.surface() != Surface::Error {
            return None;
        }
        let tab = self.tabs.active()?;
        let error = *self.errors.get(&tab.id)?;
        Some((error, site_key(&tab.url).unwrap_or_else(|| tab.url.clone())))
    }

    fn favorites(&self) -> Vec<Entry> {
        self.library
            .favorites
            .iter()
            .map(|b| Entry::new(&b.title, &b.url))
            .collect()
    }

    fn relayout(&mut self) {
        let size = (Typography::FOOTNOTE * self.scale).round();
        let titles: Vec<String> = self.favorites().into_iter().map(|f| f.title).collect();
        self.favorite_widths = titles
            .iter()
            .map(|title| {
                self.scene.text.measure_width(title, FontFace::Regular, size) + 18.0 * self.scale
            })
            .collect();
        let animate = std::mem::take(&mut self.animate_next) && !self.reduced_motion() && self.layout.scale > 0.0;
        let before = self.layout.page;
        let target = self.layout_input(None).settled();
        self.transitions.aim(target, animate);
        let end = Layout::compute(self.layout_input(None)).page;
        self.lay_out(animate);
        self.hold = (animate && self.transitions.moving()).then(|| {
            let (w, h) = self.hold.unwrap_or((0, 0));
            (
                w.max(before.width as i32).max(end.width as i32),
                h.max(before.height as i32).max(end.height as i32),
            )
        });
        self.place_page();
        self.sync_front();
        self.damage.mark(Damage::Full);
        self.list_dirty = true;
    }

    fn layout_input(&self, slide: Option<transitions::Slide>) -> LayoutInput<'_> {
        let settings = &self.prefs.settings;
        // While the bar slides away it still shows its favorites.
        let bar = settings.favorites_bar || slide.is_some_and(|s| s.favorites > 0.0);
        LayoutInput {
            width: self.width,
            height: self.height,
            scale: self.scale,
            mode: settings.tab_layout,
            tabs: self.tabs.len(),
            pinned: self.tabs.pinned_count(),
            active: self.tabs.active_index(),
            favorites: bar.then_some(self.favorite_widths.as_slice()),
            sidebar: settings.sidebar,
            full_screen: self.full_screen,
            downloads: !self.library.downloads.is_empty(),
            extensions: !self.private && !self.engine_extensions.is_empty(),
            slide,
        }
    }

    /// Lays the chrome out where the sliding parts are now, the tabs gliding there.
    fn lay_out(&mut self, animate: bool) {
        let slide = self.transitions.slide();
        let mut layout = Layout::compute(self.layout_input(Some(slide)));
        let ids: Vec<u64> = self.tabs.all().iter().map(|t| t.id).collect();
        self.transitions.keep_tabs(&ids);
        if let Some(strip) = layout.tab_strip {
            for (n, rect) in layout.tabs.iter_mut().enumerate() {
                if let Some(&id) = ids.get(n) {
                    let (x, width) = self.transitions.tab(id, rect.x - strip.x, rect.width, animate);
                    rect.x = strip.x + x;
                    rect.width = width;
                }
            }
        }
        self.layout = layout;
    }

    /// Puts the engine's pages where the page goes now.
    fn place_page(&mut self) {
        let mut bounds = self.layout.page_bounds();
        if let Some((width, height)) = self.hold {
            bounds.width = width;
            bounds.height = height;
        }
        self.web.set_bounds(bounds, self.scale, !self.minimized);
    }

    fn reduced_motion(&self) -> bool {
        self.appearance.reduce_motion || self.prefs.settings.reduce_motion || crate::app_kit::input::system_prefers_reduced_motion()
    }
    /// The engine's page in front when the tab in front shows one, else none.
    fn sync_front(&mut self) {
        let front = (self.surface() == Surface::Web)
            .then(|| self.tabs.active_id())
            .flatten();
        self.web.bring_to_front(front);
    }

    fn mark_chrome(&mut self) {
        self.damage.mark(Damage::Chrome);
    }

    fn persist(&mut self, window: &MakoAppWindow) {
        if self.private {
            return;
        }
        if !window.is_minimized() && !window.is_maximized() {
            let r = window.window_rect();
            if r.width >= MIN_SIZE.0 && r.height >= MIN_SIZE.1 {
                self.prefs.window_rect = Some((r.x, r.y, r.width, r.height));
            }
        }
        let kept = |url: &str| !url.is_empty() && !url.eq_ignore_ascii_case(BLANK_URL);
        self.prefs.pinned = self
            .tabs
            .all()
            .iter()
            .filter(|t| t.pinned && kept(&t.url))
            .map(|t| t.url.clone())
            .collect();
        self.prefs.session = self
            .tabs
            .all()
            .iter()
            .filter(|t| !t.pinned && kept(&t.url))
            .map(|t| t.url.clone())
            .collect();
        if let Some(json) = self.prefs.to_json_pretty() {
            write_atomically(&self.prefs_path, &json);
        }
        self.save_library();
    }

    /// Writes the history this window visited, after taking in what another window wrote.
    fn save_library(&mut self) {
        if self.private || !self.library_dirty {
            return;
        }
        self.sync_library();
        self.write_library();
    }

    /// Something the person did to the library (a favorite, the Reading List, a visit taken
    /// out): written at once, so another window or a crash never loses it.
    fn touch_library(&mut self) {
        self.library_dirty = true;
        self.write_library();
    }

    fn write_library(&mut self) {
        if self.private {
            return;
        }
        if let Some(json) = self.library.to_json() {
            write_atomically(&self.library_path, &json);
        }
        self.library_seen = file_stamp(&self.library_path);
        self.library_dirty = false;
        self.last_save = Instant::now();
    }

    /// The other browsers on this PC, found again (one may have been installed since).
    fn find_browsers(&mut self) {
        self.browsers = import::find_all();
        let t = self.strings();
        self.about.browsers = self.browsers.iter().map(|f| browser_name(t, f.browser).to_string()).collect();
    }

    /// Starts bringing over the bookmarks and history of the `n`th browser found.
    fn import_browser(&mut self, n: usize) {
        if self.private || self.importer.busy {
            return;
        }
        if let Some(found) = self.browsers.get(n).cloned() {
            self.about.import_status = self.strings().import_busy.to_string();
            self.importer.start_browser(found);
            self.damage.mark(Damage::Full);
        }
    }

    fn import_file(&mut self, path: &str) {
        if self.private || self.importer.busy {
            return;
        }
        self.about.import_status = self.strings().import_busy.to_string();
        self.importer.start_file(PathBuf::from(path));
        self.damage.mark(Damage::Full);
    }

    /// An import finished: what it read joins the library, and Settings says how it went.
    fn imported(&mut self, outcome: import::Outcome) {
        let t = self.strings();
        let source = |from: Option<import::Browser>| from.map_or(t.import_the_file, |b| browser_name(t, b));
        self.about.import_status = match outcome {
            import::Outcome::Read {
                from,
                imported,
                history_locked,
            } => {
                self.sync_library();
                let taken = self.library.import(imported);
                self.touch_library();
                self.relayout();
                let mut status = fill(t.import_done, &[&source(from), &taken.favorites, &taken.history]);
                if history_locked {
                    status.push(' ');
                    status.push_str(&fill(t.import_locked, &[&source(from)]));
                }
                status
            }
            import::Outcome::Failed(from) => fill(t.import_failed, &[&source(from)]),
        };
        self.damage.mark(Damage::Full);
    }

    /// Every window is a process of its own: when another one wrote the library since this one
    /// last read it, this one takes its Favorites and Reading List, keeping both histories.
    fn sync_library(&mut self) {
        if self.private {
            return;
        }
        let stamp = file_stamp(&self.library_path);
        if stamp.is_none() || stamp == self.library_seen {
            return;
        }
        if let Some(disk) = std::fs::read_to_string(&self.library_path)
            .ok()
            .and_then(|text| Library::from_json(&text))
        {
            self.library.take_shared(disk);
            self.relayout();
        }
        self.library_seen = stamp;
    }

    fn sync_title(&self, window: &MakoAppWindow) {
        let strings = self.strings();
        let title = self
            .tabs
            .active()
            .map(|tab| tab.label(strings.new_tab).into_owned())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| strings.app_title.to_string());
        window.set_title(&title);
    }

    /// Brings the tab in front's page forward and has the chrome follow it.
    fn show_active(&mut self, window: &mut MakoAppWindow) {
        if let Some(id) = self.tabs.active_id() {
            self.last_front.insert(id, Instant::now());
        }
        self.sync_pane_from_url();
        self.sync_front();
        match self.tabs.active() {
            Some(tab) if tab.loading => {
                self.progress.start();
                self.progress.value = 0.3;
            }
            _ => self.progress.hide(),
        }
        self.start_scroll = 0.0;
        self.pref_field = None;
        self.sync_title(window);
        self.damage.mark(Damage::Full);
        self.list_dirty = true;
        self.take_sheet_focus(window);
    }

    fn open_tab(&mut self, window: &mut MakoAppWindow, url: &str, activate: bool) -> u64 {
        self.animate_next = true;
        let id = self.tabs.open(url, activate);
        if !is_own_page(url) {
            self.web.open(id, url);
        }
        self.relayout();
        if activate {
            self.show_active(window);
        }
        id
    }

    fn new_tab(&mut self, window: &mut MakoAppWindow) {
        self.overview = false;
        let current = self.tabs.active().map(|t| t.url.clone());
        let url = self
            .settings()
            .new_page_url(self.settings().new_tabs, current.as_deref());
        self.open_tab(window, &url, true);
        self.after_switch(window);
    }

    fn close_tab(&mut self, window: &mut MakoAppWindow, id: u64) {
        self.web.close(id);
        if self.find.as_ref().is_some_and(|b| b.tab == id) {
            self.find = None;
            self.find_focused = false;
            self.list_dirty = true;
        }
        // A confirmation for an extension goes with its tab.
        if self.sheets.iter().any(|s| s.ask.tab == id && s.ask.kind == dialog::AskKind::Install) {
            self.finish_install(false);
        }
        self.sheets.retain(|s| s.ask.tab != id);
        self.errors.remove(&id);
        self.icons.remove(&id);
        self.previews.remove(&id);
        if !self.tabs.close(id) {
            return;
        }
        if self.tabs.is_empty() {
            // The last tab takes the window with it, as in Safari.
            self.closing = true;
            self.persist(window);
            window.request_close();
            return;
        }
        self.hovered = None;
        self.pressed = None;
        self.animate_next = true;
        self.relayout();
        self.show_active(window);
        self.after_switch(window);
    }

    fn close_many(&mut self, window: &mut MakoAppWindow, ids: Vec<u64>) {
        for id in ids {
            self.web.close(id);
            self.sheets.retain(|s| s.ask.tab != id);
            self.icons.remove(&id);
            self.previews.remove(&id);
            self.tabs.close(id);
        }
        self.animate_next = true;
        self.relayout();
        self.show_active(window);
    }

    fn select_tab(&mut self, window: &mut MakoAppWindow, index: usize) {
        if self.tabs.select(index) {
            self.relayout();
            self.show_active(window);
            self.after_switch(window);
        }
    }

    /// A blank tab comes forward with its address field ready; any other with its page.
    fn after_switch(&mut self, window: &mut MakoAppWindow) {
        let blank = self.tabs.active().is_some_and(|tab| {
            editable_address(&tab.url).is_empty() && !tab.url.eq_ignore_ascii_case(SETTINGS_URL)
        });
        if blank {
            self.focus_address(window);
        } else {
            self.focus_page(window);
        }
    }

    fn focus_address(&mut self, window: &mut MakoAppWindow) {
        let url = self.tabs.active().map_or("", |tab| tab.url.as_str());
        let engine = self.settings().search_engine;
        // A results page shows what was searched for, as Safari does.
        let text = engine
            .words_of(url)
            .unwrap_or_else(|| editable_address(url));
        self.field = TextField::new(&text, ADDRESS_MOST);
        self.field.select_all();
        self.field_focused = true;
        self.completion = None;
        if self.overview {
            self.overview = false;
            self.sync_front();
            self.damage.mark(Damage::Full);
        }
        window.take_keyboard_focus();
        self.mark_chrome();
    }

    fn blur_address(&mut self) {
        if self.field_focused {
            self.field_focused = false;
            self.completion = None;
            self.mark_chrome();
        }
        self.close_suggestions();
    }

    fn close_suggestions(&mut self) {
        if !self.lines.is_empty() || self.list.is_some() {
            self.lines.clear();
            self.selected = None;
            self.list_dirty = true;
        }
        self.engine_lines.clear();
        self.fetcher.forget();
    }

    /// What was typed changed: the Top Hit, the engine's suggestions and the list follow.
    fn typed(&mut self) {
        self.update_completion();
        let words = self.field.text().to_string();
        // An engine of the user's own has no suggestions to ask.
        if self.settings().engine_suggestions && self.settings().chosen_custom().is_none() && !is_address(&words) {
            self.fetcher.ask(self.settings().search_engine, &words);
        } else {
            self.fetcher.forget();
            self.engine_lines.clear();
        }
        self.refresh_suggestions();
    }

    fn refresh_suggestions(&mut self) {
        let typed = self.field.text().to_string();
        self.lines = if self.field_focused {
            suggestions::lines(
                &typed,
                &self.library,
                is_address(&typed),
                self.settings().sonari_suggestions,
                &self.engine_lines,
            )
        } else {
            Vec::new()
        };
        self.selected = None;
        self.list_dirty = true;
    }

    /// Opens line `n` of the list: its page, or its search.
    fn open_line(&mut self, window: &mut MakoAppWindow, n: usize, new_tab: bool) {
        let Some(line) = self.lines.get(n).cloned() else {
            return;
        };
        let url = match line.kind {
            SuggestionKind::Search => self.settings().search_url(&line.target),
            SuggestionKind::Address => self.settings().resolve_input(&line.target).unwrap_or_default(),
            _ => line.target.clone(),
        };
        if url.is_empty() {
            return;
        }
        self.completion = None;
        let id = match self.tabs.active_id() {
            Some(id) if !new_tab => {
                self.navigate(window, id, &url);
                id
            }
            _ => self.open_tab(window, &url, true),
        };
        // A page chosen from the field is typed, as Chrome counts it; a search is not.
        if line.kind != SuggestionKind::Search {
            self.typed_next.insert(id);
        }
        self.focus_page(window);
    }

    /// With nothing else over the page, the status bar says where the link under the mouse goes.
    fn show_status(&mut self) {
        let front = self.tabs.active_id();
        let shown = self.prefs.settings.status_bar && self.surface() == Surface::Web;
        let dark = self.dark();
        let palette = tokens(&self.appearance, dark);
        let link = self.status.as_ref().filter(|(tab, _)| shown && Some(*tab) == front);
        let at = link.map(|(_, link)| {
            status::draw(&mut self.scene.text, link, self.layout.page, &palette, self.scale, &mut self.list_pixels)
        });
        let Some(layer) = self.top_layer.as_mut() else {
            return;
        };
        match at {
            Some(at) => {
                let _ = layer.show(at.x as i32, at.y as i32, at.width as u32, at.height as u32, &self.list_pixels);
            }
            None => layer.hide(),
        }
    }

    /// Draws the list into the layer above the page, or hides it.
    fn show_suggestions(&mut self) {
        if !self.list_dirty {
            return;
        }
        self.list_dirty = false;
        self.show_find();
        if self.show_sheet() || self.show_site_panel() || self.show_corner() {
            return;
        }
        if self.top_layer.is_none() {
            return;
        }
        if self.downloads_open
            && let Some(button) = self.layout.downloads.filter(|_| self.layout.has_chrome())
        {
            let items = &self.library.downloads.items;
            let geom = downloads_view::geometry(button, self.layout.width, self.scale, items.len());
            let (w, h) = (geom.canvas.width.max(1.0) as usize, geom.canvas.height.max(1.0) as usize);
            self.list_pixels.resize(w * h, 0);
            let palette = tokens(&self.appearance, self.private || self.appearance.interface.dark(self.os_dark));
            let dark = self.private || self.appearance.interface.dark(self.os_dark);
            let side = (32.0 * self.scale).round() as u32;
            let icons: Vec<Option<shell_core::IconBitmap>> = items
                .iter()
                .take(downloads_view::MOST_ROWS)
                .map(|d| {
                    use shell_ports::FileIconPort;
                    match self.file_icons.get(&d.path) {
                        Some(own) => Some(own.clone()),
                        None => self.type_icons.get_extension_icon(downloads_view::extension(&d.name), side),
                    }
                })
                .collect();
            let hover = match self.download_hover {
                Some(downloads_view::DownloadHit::Row(n) | downloads_view::DownloadHit::Action(n)) => geom.rows.get(n).map(|r| {
                    RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height)
                }),
                _ => None,
            };
            self.pill_owner(PillOwner::Downloads);
            self.pill.aim(hover, !self.reduced_motion());
            self.scene.draw_downloads(
                &mut self.list_pixels,
                &geom,
                &self.library.downloads.items,
                &icons,
                self.download_hover,
                &self.pill,
                sonari_strings_in(self.lang),
                &palette,
                dark,
                self.scale,
            );
            let glass = glass::panel_glass(geom.panel, geom.canvas, menu_look::radii(self.scale).0);
            let Some(layer) = self.top_layer.as_mut() else {
                return;
            };
            let _ = layer.show_panel(geom.canvas.x as i32, geom.canvas.y as i32, w as u32, h as u32, &self.list_pixels, Some(glass));
            self.list = None;
            self.popover_panel = Some(geom.panel);
            return;
        }
        self.downloads_open = false;
        if !self.field_focused || self.lines.is_empty() || !self.layout.has_chrome() {
            self.list = None;
            self.popover_panel = None;
            self.pill.reset();
            self.show_status();
            return;
        }
        let geom = suggestions::geometry(self.layout.address, self.layout.width, self.scale, &self.lines);
        let (w, h) = (geom.canvas.width.max(1.0) as usize, geom.canvas.height.max(1.0) as usize);
        self.list_pixels.resize(w * h, 0);
        let palette = tokens(&self.appearance, self.private || self.appearance.interface.dark(self.os_dark));
        let dark = self.private || self.appearance.interface.dark(self.os_dark);
        let strings = sonari_strings_in(self.lang);
        let set = &self.prefs.settings;
        let engine_name = set.chosen_custom().map_or_else(|| set.search_engine.name().to_string(), |c| c.name.clone());
        self.scene.draw_suggestions(
            &mut self.list_pixels,
            &geom,
            &self.lines,
            self.selected,
            &engine_name,
            strings,
            &self.site_icons,
            &palette,
            dark,
            self.scale,
        );
        let glass = glass::panel_glass(geom.panel, geom.canvas, (14.0 * self.scale).round());
        let Some(layer) = self.top_layer.as_mut() else {
            return;
        };
        let _ = layer.show_panel(
            geom.canvas.x as i32,
            geom.canvas.y as i32,
            w as u32,
            h as u32,
            &self.list_pixels,
            Some(glass),
        );
        self.popover_panel = Some(geom.panel);
        self.list = Some(geom);
    }

    /// The Downloads popover's geometry as drawn now.
    fn downloads_geom(&self) -> Option<downloads_view::PopoverGeom> {
        let button = self.layout.downloads.filter(|_| self.downloads_open)?;
        Some(downloads_view::geometry(button, self.layout.width, self.scale, self.library.downloads.items.len()))
    }

    fn engine_key(&self, id: u64) -> Option<u64> {
        self.download_keys.iter().find(|(_, v)| **v == id).map(|(k, _)| *k)
    }

    fn toggle_downloads(&mut self) {
        self.downloads_open = !self.downloads_open && !self.library.downloads.is_empty();
        if self.downloads_open {
            self.blur_address();
        }
        self.download_hover = None;
        self.list_dirty = true;
    }

    /// A click on the Downloads popover.
    fn download_action(&mut self, hit: DownloadHit) {
        let item = |n: usize| self.library.downloads.items.get(n).cloned();
        match hit {
            DownloadHit::Clear => {
                for d in self.library.downloads.items.iter().filter(|d| !d.is_active()) {
                    if let Some(key) = self.engine_key(d.id) {
                        self.web.forget_download(key);
                    }
                }
                self.library.downloads.clear();
                if self.library.downloads.is_empty() {
                    self.downloads_open = false;
                }
                self.relayout();
            }
            DownloadHit::Row(n) => {
                if let Some(d) = item(n).filter(|d| d.state == DownloadState::Completed) {
                    open_external(&d.path);
                }
            }
            DownloadHit::Action(n) => {
                let Some(d) = item(n) else {
                    return;
                };
                let key = self.engine_key(d.id);
                match d.state {
                    DownloadState::InProgress => {
                        if let Some(key) = key {
                            self.web.cancel_download(key);
                        }
                        let kept = self.prefs.settings.downloads_kept;
                        self.library.downloads.finish(d.id, DownloadState::Canceled, now_secs(), kept);
                    }
                    DownloadState::Paused | DownloadState::Interrupted => {
                        if let Some(key) = key {
                            self.web.pause_download(key, false);
                        }
                        if let Some(item) = self.library.downloads.get_mut(d.id) {
                            item.state = DownloadState::InProgress;
                        }
                    }
                    DownloadState::Completed | DownloadState::Canceled => show_in_folder(&d.path),
                }
            }
        }
        self.touch_library();
        self.list_dirty = true;
        self.mark_chrome();
    }

    fn focus_page(&mut self, window: &mut MakoAppWindow) {
        self.blur_address();
        match (self.surface(), self.tabs.active_id()) {
            (Surface::Web, Some(id)) => self.web.focus(id),
            _ => window.take_keyboard_focus(),
        }
    }

    /// The Top Hit's completion of what was typed, when Sonari Suggestions are on.
    fn update_completion(&mut self) {
        self.completion = None;
        if !self.settings().sonari_suggestions
            || self.field.selection().is_some()
            || self.field.cursor() != self.field.len()
        {
            return;
        }
        let typed = self.field.text();
        let list = suggest(typed, &self.library, is_address(typed));
        if let Some(top) = list.first().filter(|s| s.kind == SuggestionKind::TopHit) {
            self.completion = completion(typed, &top.target);
        }
    }

    fn commit_address(&mut self, window: &mut MakoAppWindow, new_tab: bool) {
        let mut typed = self.field.text().to_string();
        let completed = self.completion.take().inspect(|rest| typed.push_str(rest)).is_some();
        let Some(url) = self.settings().resolve_input(&typed) else {
            return;
        };
        let id = match self.tabs.active_id() {
            Some(id) if !new_tab => {
                self.navigate(window, id, &url);
                id
            }
            _ => self.open_tab(window, &url, true),
        };
        // An address typed (or completed) is a typed visit, as Chrome's `typed_count` counts it.
        if completed || is_address(&typed) {
            self.typed_next.insert(id);
        }
        self.focus_page(window);
    }

    /// Sends tab `id` to `url`: one of Sonari's own pages, or the engine's.
    fn navigate(&mut self, window: &mut MakoAppWindow, id: u64, url: &str) {
        if let Some(tab) = self.tabs.get_mut(id) {
            tab.url = url.to_string();
        }
        if !is_own_page(url) {
            self.web.navigate(id, url);
        }
        self.overview = false;
        self.show_active(window);
    }

    /// Opens a page from Favorites, the Reading List, History or the Start Page.
    fn open_entry(&mut self, window: &mut MakoAppWindow, url: &str, new_tab: bool) {
        self.library.mark_read(url);
        self.library_dirty = true;
        if new_tab {
            let forward = self.settings().new_tab_comes_forward;
            self.open_tab(window, url, forward);
        } else if let Some(id) = self.tabs.active_id() {
            self.navigate(window, id, url);
            self.focus_page(window);
        } else {
            self.open_tab(window, url, true);
        }
    }

    fn open_settings(&mut self, window: &mut MakoAppWindow, pane: Pane) {
        self.open_own(window, &format!("{SETTINGS_URL}/{}", pane.slug()), |p| matches!(p, OwnPage::Settings(_)));
        self.set_pane(pane);
    }

    /// Brings `url`, one of Sonari's own pages, forward: in the tab that shows that page, or
    /// in a new one.
    fn open_own(&mut self, window: &mut MakoAppWindow, url: &str, same: impl Fn(OwnPage<'_>) -> bool) {
        self.overview = false;
        let open = self
            .tabs
            .all()
            .iter()
            .position(|t| own_page(&t.url).is_some_and(&same));
        match open {
            Some(index) => {
                self.tabs.select(index);
                if let Some(id) = self.tabs.active_id()
                    && let Some(tab) = self.tabs.get_mut(id)
                {
                    tab.url = url.to_string();
                }
                self.relayout();
                self.show_active(window);
            }
            None => {
                self.open_tab(window, url, true);
            }
        }
        self.blur_address();
        window.take_keyboard_focus();
    }

    /// Shows settings section `pane`, and says so in the address.
    fn set_pane(&mut self, pane: Pane) {
        self.controls.reset();
        self.pane = pane;
        self.entered_pane(pane);
        self.prefs_scroll = 0.0;
        self.pref_field = None;
        if let Some(id) = self.tabs.active_id()
            && let Some(tab) = self.tabs.get_mut(id)
            && matches!(own_page(&tab.url), Some(OwnPage::Settings(_)))
        {
            tab.url = format!("{SETTINGS_URL}/{}", pane.slug());
        }
        self.damage.mark(Damage::Full);
    }

    /// The section an address of the settings names.
    fn sync_pane_from_url(&mut self) {
        if let Some(OwnPage::Settings(section)) = self.tabs.active().and_then(|t| own_page(&t.url))
        {
            let pane = section.and_then(Pane::from_slug).unwrap_or(self.pane);
            if pane != self.pane {
                self.pane = pane;
                self.prefs_scroll = 0.0;
                self.entered_pane(pane);
            }
        }
    }

    /// Shows the page's context menu where the mouse is; only for the page in front.
    fn open_page_menu(&mut self, window: &mut MakoAppWindow, request: u64, tab: u64, items: &[web::PageMenuItem]) {
        if self.tabs.active_id() != Some(tab) {
            return self.web.answer(request, dialog::Answer::Cancel);
        }
        if let Some(older) = self.page_menu.take() {
            self.web.answer(older, dialog::Answer::Cancel);
        }
        let builder = menus::page_context_menu(items);
        if builder.entries.is_empty() {
            return self.web.answer(request, dialog::Answer::Cancel);
        }
        window.release_pointer();
        self.page_menu = Some(request);
        self.pending_menu = Some(builder.pending(self.page_pointer, AnchorPlacement::Cursor));
    }

    /// The popovers move unless motion is reduced.
    fn sync_motion(&mut self) {
        let animated = !self.reduced_motion();
        self.buttons.set_reduced_motion(!animated);
        for layer in [self.top_layer.as_mut(), self.find_layer.as_mut()].into_iter().flatten() {
            layer.set_animated(animated);
        }
    }

    /// Pages show the interface's colour before they draw.
    fn sync_backdrop(&self) {
        let palette = tokens(&self.appearance, self.dark());
        self.web.set_backdrop(palette.background | 0xFF00_0000);
    }

    /// The settings changed: everything that follows them follows them now.
    fn settings_changed(&mut self, window: &mut MakoAppWindow) {
        self.animate_next = true;
        self.prefs.settings.sanitize();
        self.web.set_settings(&self.prefs.settings);
        self.sync_backdrop();
        self.sync_motion();
        // The Start Page's picture is made again when what it shows changed.
        let set = &self.prefs.settings;
        let start = (set.start_background, set.start_picture.clone(), set.start_soft);
        if self.start_seen.as_ref() != Some(&start) {
            if self.start_seen.is_some() {
                self.start_backdrop = None;
                self.start_source = None;
                self.damage.mark(Damage::Full);
            }
            // Their own picture, before one was chosen: it is asked for.
            if start.0 == shell_core::sonari::settings::StartBackground::Picture && start.1.is_empty() {
                self.pending_pick = Some(extensions_ui::Pick::StartPicture);
            }
            self.start_seen = Some(start);
        }
        self.library.prune(self.prefs.settings.history_kept, now_secs());
        self.relayout();
        self.persist(window);
    }

    fn spawn_window(&self, private: bool) {
        if let Ok(exe) = std::env::current_exe() {
            crate::app_window::allow_foreground_handoff();
            let mut command = std::process::Command::new(exe);
            if private {
                command.arg(PRIVATE_ARG);
            }
            let _ = command.spawn();
        }
    }

    fn zoom(&mut self, window: &mut MakoAppWindow, how: Option<bool>) {
        let Some(tab) = self.tabs.active().filter(|t| !is_own_page(&t.url)) else {
            return;
        };
        let (id, url) = (tab.id, tab.url.clone());
        let now = self.settings().zoom_for(&url);
        let next = how.map_or(1.0, |up| zoom_step(now, up));
        self.store_zoom(&url, next);
        self.web.set_zoom(id, next);
        self.persist(window);
    }

    fn store_zoom(&mut self, url: &str, zoom: f64) {
        let default = self.prefs.settings.page_zoom;
        self.prefs.settings.edit_site(url, |site| {
            site.zoom = ((zoom - default).abs() > 0.001).then_some(zoom);
        });
    }

    fn toggle_favorite(&mut self) {
        // One press, one change: a key held or seen twice never takes it straight back out.
        if self.last_favorite.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_favorite = Instant::now();
        if let Some(tab) = self.tabs.active() {
            let (url, title) = (tab.url.clone(), tab.title.clone());
            self.library.toggle_favorite(&url, &title);
            self.touch_library();
            self.relayout();
        }
    }

    fn add_to_reading_list(&mut self) {
        if let Some(tab) = self.tabs.active() {
            let (url, title) = (tab.url.clone(), tab.title.clone());
            if self.library.add_to_reading_list(&url, &title, now_secs()) {
                self.touch_library();
                self.damage.mark(Damage::Full);
            }
        }
    }

    fn toggle_sidebar(&mut self, list: Option<SidebarList>) {
        self.animate_next = true;
        let open = self.prefs.settings.sidebar;
        match list {
            Some(list) if !open || self.sidebar_list != Some(list) => {
                self.prefs.settings.sidebar = true;
                self.sidebar_list = Some(list);
            }
            _ => self.prefs.settings.sidebar = !open,
        }
        self.sidebar_scroll = 0.0;
        self.relayout();
    }

    fn toggle_overview(&mut self, window: &mut MakoAppWindow) {
        self.overview = !self.overview;
        self.overview_scroll = 0.0;
        if self.overview {
            self.blur_address();
            window.take_keyboard_focus();
            for tab in self.tabs.all() {
                if !is_own_page(&tab.url) {
                    self.web.capture(tab.id);
                }
            }
        }
        self.sync_front();
        self.damage.mark(Damage::Full);
    }

    fn copy_link(&self, id: u64) {
        let tab = if id == 0 {
            self.tabs.active()
        } else {
            self.tabs.get(id)
        };
        if let Some(tab) = tab.filter(|t| !is_own_page(&t.url)) {
            use mako_ui::widgets::text_field::Clipboard;
            crate::app_kit::clipboard::SystemClipboard.set_text(&tab.url);
        }
    }

    fn email_link(&self) {
        if let Some(tab) = self.tabs.active().filter(|t| !is_own_page(&t.url)) {
            let subject = encode_query(&tab.title).replace('+', "%20");
            let body = encode_query(&tab.url).replace('+', "%20");
            open_external(&format!("mailto:?subject={subject}&body={body}"));
        }
    }

    fn run(&mut self, window: &mut MakoAppWindow, command: Command) {
        let active = self.tabs.active_id();
        match command {
            Command::FocusAddress => self.focus_address(window),
            Command::NewTab => self.new_tab(window),
            Command::NewWindow => self.spawn_window(self.private),
            Command::NewPrivateWindow => self.spawn_window(true),
            Command::CloseTab => {
                if let Some(id) = active {
                    self.close_tab(window, id);
                }
            }
            Command::ReopenTab => {
                if let Some(url) = self.tabs.take_closed() {
                    self.open_tab(window, &url, true);
                    self.focus_page(window);
                }
            }
            Command::NextTab | Command::PreviousTab => {
                let step = if command == Command::NextTab { 1 } else { -1 };
                if self.tabs.cycle(step) {
                    self.relayout();
                    self.show_active(window);
                    self.after_switch(window);
                }
            }
            Command::Tab(index) => {
                if self.settings().ctrl_number_switches_tabs {
                    self.select_tab(window, index);
                }
            }
            Command::LastTab => {
                if self.settings().ctrl_number_switches_tabs {
                    let last = self.tabs.len().saturating_sub(1);
                    self.select_tab(window, last);
                }
            }
            Command::Reload => {
                if let Some(id) = active {
                    self.web.reload(id);
                    // The arrow turns once as the page goes again.
                    if !self.reduced_motion() {
                        self.reload_spun = Some(Instant::now());
                        self.mark_chrome();
                    }
                }
            }
            Command::Stop => {
                if let Some(id) = active {
                    self.web.stop(id);
                }
            }
            Command::Back => {
                if let Some(id) =
                    active.filter(|&id| self.tabs.get(id).is_some_and(|t| t.can_back))
                {
                    self.web.back(id);
                }
            }
            Command::Forward => {
                if let Some(id) =
                    active.filter(|&id| self.tabs.get(id).is_some_and(|t| t.can_forward))
                {
                    self.web.forward(id);
                }
            }
            Command::Home => {
                if let Some(id) = active {
                    let url = self.settings().new_page_url(NewPage::Homepage, None);
                    self.navigate(window, id, &url);
                }
            }
            Command::ZoomIn => self.zoom(window, Some(true)),
            Command::ZoomOut => self.zoom(window, Some(false)),
            Command::ActualSize => self.zoom(window, None),
            Command::Find => self.open_find(window),
            Command::FindNext => self.find_step(true),
            Command::FindPrevious => self.find_step(false),
            Command::Print => {
                if let Some(id) = active {
                    self.web.print(id);
                }
            }
            Command::SaveAs => {
                if let Some(id) = active {
                    self.web.save_as(id);
                }
            }
            Command::Settings => self.open_settings(window, self.pane),
            Command::AddFavorite => self.toggle_favorite(),
            Command::AddReadingList => self.add_to_reading_list(),
            Command::ToggleSidebar => self.toggle_sidebar(None),
            Command::ShowHistory => self.toggle_sidebar(Some(SidebarList::History)),
            Command::ToggleFavoritesBar => {
                self.animate_next = true;
                self.prefs.settings.favorites_bar = !self.prefs.settings.favorites_bar;
                self.settings_changed(window);
            }
            Command::ToggleStatusBar => {
                self.prefs.settings.status_bar = !self.prefs.settings.status_bar;
                self.settings_changed(window);
            }
            Command::Overview => self.toggle_overview(window),
            Command::WebInspector => {
                if let Some(id) = active.filter(|_| self.settings().show_develop) {
                    self.web.open_dev_tools(id);
                }
            }
            Command::ShowDownloads => {
                self.downloads_open = false;
                self.list_dirty = true;
                self.open_own(window, DOWNLOADS_URL, |p| p == OwnPage::Downloads);
            }
            Command::OpenHistory => self.open_own(window, HISTORY_URL, |p| p == OwnPage::History),
        }
    }

    fn act(&mut self, window: &mut MakoAppWindow, action: Action) {
        match action {
            Action::NewTab => self.new_tab(window),
            Action::NewWindow => self.spawn_window(self.private),
            Action::NewPrivateWindow => self.spawn_window(true),
            Action::ReopenTab => self.run(window, Command::ReopenTab),
            Action::Reload(id) => self.web.reload(id),
            Action::Duplicate(id) => {
                if let Some(url) = self.tabs.get(id).map(|t| t.url.clone()) {
                    self.open_tab(window, &url, true);
                }
            }
            Action::Pin(id, on) => {
                self.tabs.set_pinned(id, on);
                self.relayout();
                self.persist(window);
            }
            Action::Mute(id, on) => {
                self.web.set_muted(id, on);
                if let Some(tab) = self.tabs.get_mut(id) {
                    tab.muted = on;
                }
            }
            Action::CopyLink(id) => self.copy_link(id),
            Action::CloseTab(id) => self.close_tab(window, id),
            Action::CloseOthers(id) => {
                let others = self.tabs.others(id);
                if let Some(index) = self.tabs.index_of(id) {
                    self.tabs.select(index);
                }
                self.close_many(window, others);
            }
            Action::CloseRight(id) => {
                let after = self.tabs.after(id);
                self.close_many(window, after);
            }
            Action::ShowAllTabs => self.toggle_overview(window),
            Action::ShowDownloads => self.run(window, Command::ShowDownloads),
            Action::ZoomIn => self.run(window, Command::ZoomIn),
            Action::ZoomOut => self.run(window, Command::ZoomOut),
            Action::ActualSize => self.run(window, Command::ActualSize),
            Action::Find => self.run(window, Command::Find),
            Action::Print => self.run(window, Command::Print),
            Action::SaveAs => self.run(window, Command::SaveAs),
            Action::WebInspector => self.run(window, Command::WebInspector),
            Action::Settings => self.open_settings(window, self.pane),
            Action::SiteSettings => self.open_settings(window, Pane::Websites),
            Action::ToggleSidebar => self.toggle_sidebar(None),
            Action::ToggleFavoritesBar => self.run(window, Command::ToggleFavoritesBar),
            Action::ToggleStatusBar => self.run(window, Command::ToggleStatusBar),
            Action::ClearHistory => {
                self.library.clear_history();
                self.history_selected.clear();
                self.write_library();
                self.web.clear_browsing_data();
                self.favicons.clear();
            }
            Action::StartBackground(background) => self.set_start_background(window, background),
            Action::StartPicture => self.pending_pick = Some(extensions_ui::Pick::StartPicture),
            Action::StartSoft => {
                self.prefs.settings.start_soft = !self.prefs.settings.start_soft;
                self.start_changed(window);
            }
            Action::StartMonitor => {
                self.prefs.settings.start_monitor = !self.prefs.settings.start_monitor;
                self.start_changed(window);
            }
            Action::ClearHistorySince(since) => {
                self.library.remove_since(since);
                self.history_selected.clear();
                self.write_library();
                self.web.clear_browsing_data_since(since);
            }
            Action::ToggleFavorite => self.toggle_favorite(),
            // Answered where the menu closes.
            Action::PageCommand(_) => {}
            Action::AddToReadingList => self.add_to_reading_list(),
            Action::EmailLink => self.email_link(),
            Action::Open { url, new_tab } => self.open_entry(window, &url, new_tab),
            Action::DeleteFavorite(n) => {
                self.library.remove_favorite(n);
                self.touch_library();
                self.relayout();
            }
            Action::RemoveReading(n) => {
                self.library.remove_from_reading_list(n);
                self.touch_library();
            }
            Action::MarkRead(n) => {
                if let Some(url) = self.library.reading_list.get(n).map(|r| r.url.clone()) {
                    self.library.mark_read(&url);
                    self.touch_library();
                }
            }
            Action::RemoveVisit(url) => {
                self.library.remove_visit(&url);
                self.touch_library();
            }
        }
        self.damage.mark(Damage::Full);
    }

    fn take_notes(&mut self, window: &mut MakoAppWindow) {
        self.sleep_idle_tabs();
        self.extension_ready(window);
        self.monitor_arrived();
        self.space_arrived();
        if let Some(outcome) = self.importer.take() {
            self.imported(outcome);
        }
        // History is written now and then, never on every page.
        if self.library_dirty && self.last_save.elapsed() >= SAVE_EVERY {
            self.save_library();
        }
        // The wallpaper came: the Start Page puts it under itself.
        if self.surface() == Surface::Start && self.start_backdrop.is_none() {
            self.damage.mark(Damage::Full);
        }
        if let Some(list) = self.fetcher.take() {
            self.engine_lines = list;
            if self.field_focused {
                self.refresh_suggestions();
            }
        }
        for note in self.web.take_notes() {
            let front = self.tabs.active_id();
            match note {
                Note::Engine(ok) => {
                    self.engine_failed = !ok;
                    self.damage.mark(Damage::Full);
                }
                Note::Failed { id } => {
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.loading = false;
                    }
                    if Some(id) == front {
                        self.progress.hide();
                        self.mark_chrome();
                    }
                }
                Note::Starting { id } => {
                    self.drop_sheets(id);
                    self.asked.remove(&id);
                    if self.site_panel.as_ref().is_some_and(|p| p.tab == id) {
                        self.close_site_panel();
                    }
                    if self.find.as_ref().is_some_and(|b| b.tab == id) {
                        self.close_find(window, false);
                    }
                    if self.status.as_ref().is_some_and(|(tab, _)| *tab == id) {
                        self.status = None;
                        self.list_dirty = true;
                    }
                    if self.errors.remove(&id).is_some() && Some(id) == front {
                        self.sync_front();
                        self.damage.mark(Damage::Full);
                    }
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.loading = true;
                    }
                    if Some(id) == front {
                        self.progress.start();
                        self.mark_chrome();
                    }
                }
                Note::Finished { id, ok, status } => {
                    // A site with no HTTPS: back to the address as typed, and let it through.
                    if let Some(http) = self.https_tries.remove(&id)
                        && !ok
                        && status != 14
                    {
                        if let Some(host) = http.strip_prefix("http://").and_then(|r| r.split(['/', ':', '?', '#']).next()) {
                            self.web.allow_http(host);
                        }
                        self.web.navigate(id, &http);
                        continue;
                    }
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.loading = false;
                    }
                    if Some(id) == front {
                        self.progress.finish();
                        self.mark_chrome();
                    }
                    let failed = errors::PageError::from_status(status).filter(|_| !ok);
                    let changed = match failed {
                        Some(error) => self.errors.insert(id, error) != Some(error),
                        None => self.errors.remove(&id).is_some(),
                    };
                    if changed && Some(id) == front {
                        self.sync_front();
                        self.damage.mark(Damage::Full);
                    }
                }
                Note::Source { id, url } => {
                    let zoom = self.settings().zoom_for(&url);
                    self.web.set_zoom(id, zoom);
                    if !self.private {
                        let title = self
                            .tabs
                            .get(id)
                            .map(|t| t.title.clone())
                            .unwrap_or_default();
                        let typed = self.typed_next.remove(&id);
                        self.library.record_visit_typed(&url, &title, now_secs(), typed);
                        self.library_dirty = true;
                    }
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.url = url;
                    }
                    if Some(id) == front {
                        self.sync_title(window);
                    }
                    self.mark_chrome();
                }
                Note::Title { id, title } => {
                    if !self.private
                        && let Some(url) = self.tabs.get(id).map(|t| t.url.clone())
                    {
                        self.library.retitle(&url, &title);
                        self.library_dirty = true;
                    }
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.title = title;
                    }
                    if Some(id) == front {
                        self.sync_title(window);
                    }
                    // The sidebar and the overview name the tabs too.
                    if self.settings().sidebar || self.overview {
                        self.damage.mark(Damage::Full);
                    } else {
                        self.mark_chrome();
                    }
                }
                Note::History { id, back, forward } => {
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.can_back = back;
                        tab.can_forward = forward;
                    }
                    if Some(id) == front {
                        self.mark_chrome();
                    }
                }
                Note::Popup(popup) => {
                    let held = |key: u16| {
                        // SAFETY: Reads this thread's keyboard state.
                        let state = unsafe {
                            windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(key as i32)
                        };
                        state < 0
                    };
                    // A Ctrl-click opens behind, unless asked otherwise; other new windows
                    // come forward.
                    let behind = popup.user
                        && held(0x11)
                        && self.settings().ctrl_click_opens_tab
                        && !held(0x10)
                        && !self.settings().new_tab_comes_forward;
                    let id = self.tabs.open(&popup.url, !behind);
                    self.web.open_popup(id, popup);
                    self.relayout();
                    if !behind {
                        self.show_active(window);
                        self.blur_address();
                    }
                }
                Note::CloseAsked { id } => self.close_tab(window, id),
                Note::Focused { id } => {
                    if Some(id) == front {
                        self.blur_address();
                    }
                }
                Note::FullScreen { id, on } => {
                    if Some(id) == front && on != self.full_screen {
                        self.full_screen = on;
                        self.relayout();
                    }
                }
                Note::Key { vk: key, mods } => {
                    if let Some(command) = command_for(key, mods) {
                        self.run(window, command);
                    }
                }
                Note::Favicon { id, icon } => {
                    let site = self.tabs.get(id).and_then(|t| site_key(&t.url));
                    match icon {
                        Some(icon) => {
                            if let Some(site) = site {
                                if !self.private {
                                    self.favicons.save(&site, &icon);
                                }
                                self.site_icons.insert(site, icon.clone());
                            }
                            self.icons.insert(id, icon);
                        }
                        None => {
                            self.icons.remove(&id);
                        }
                    }
                    if self.surface() != Surface::Web || self.settings().sidebar {
                        self.damage.mark(Damage::Full);
                    } else {
                        self.mark_chrome();
                    }
                }
                Note::Audio { id, playing } => {
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.playing_audio = playing;
                    }
                    self.mark_chrome();
                }
                Note::Zoom { id, zoom } => {
                    if let Some(url) = self.tabs.get(id).map(|t| t.url.clone())
                        && (self.settings().zoom_for(&url) - zoom).abs() > 0.001
                    {
                        self.store_zoom(&url, zoom);
                        self.persist(window);
                    }
                }
                Note::Preview { id, image } => {
                    if let Some(image) = image {
                        self.previews.insert(id, image);
                    }
                    if self.overview {
                        self.damage.mark(Damage::Full);
                    }
                }
                Note::Status { id, text } => {
                    self.status = (!text.is_empty()).then_some((id, text));
                    self.list_dirty = true;
                    self.mark_chrome();
                }
                Note::PermissionSeen { id, kind } => {
                    let kinds = self.asked.entry(id).or_default();
                    if !kinds.contains(&kind) {
                        kinds.push(kind);
                        self.list_dirty = true;
                    }
                }
                Note::SiteCookies { id, count } => self.site_counted(id, count),
                Note::SiteCleared { id } => self.site_cleared(id),
                Note::FindCount { id, count, active } => {
                    if let Some(bar) = self.find.as_mut().filter(|b| b.tab == id) {
                        bar.count = count;
                        bar.active = active;
                        self.list_dirty = true;
                        self.mark_chrome();
                    }
                }
                Note::Ask(ask) => self.ask(window, ask),
                Note::Extensions(list) => self.extensions_listed(list),
                Note::Store { id, message } => self.store_message(id, &message),
                Note::OverlayClosed | Note::OverlaySize { .. } | Note::OverlayTabs(_) => {}
                Note::ExtensionAdded { id, folder } => self.extension_added(&id, &folder),
                Note::ExtensionFailed => self.extension_refused(),
                Note::ContextMenu { request, tab, items } => self.open_page_menu(window, request, tab, &items),
                Note::PopupBlocked => {
                    self.notice = Some((self.strings().popup_blocked, Instant::now()));
                    self.mark_chrome();
                }
                Note::Crashed { id } => {
                    self.web.reload(id);
                    if Some(id) == front {
                        self.notice = Some((self.strings().page_crashed, Instant::now()));
                        self.mark_chrome();
                    }
                }
                Note::DownloadStarted { key, url, path, total } => {
                    let id = self.library.downloads.start(&url, &path, total, now_secs());
                    self.download_keys.insert(key, id);
                    self.touch_library();
                    self.relayout();
                }
                Note::DownloadProgress { key, received } => {
                    let now = self.clock.elapsed().as_secs_f64();
                    if let Some(item) = self.download_keys.get(&key).and_then(|id| self.library.downloads.get_mut(*id)) {
                        item.sample(received, now);
                    }
                    self.list_dirty = self.downloads_open;
                    self.mark_chrome();
                }
                Note::DownloadState { key, state } => {
                    if let Some(&id) = self.download_keys.get(&key) {
                        let kept = self.prefs.settings.downloads_kept;
                        let now = now_secs();
                        let user_stopped = self.library.downloads.get(id).is_some_and(|d| d.state == DownloadState::Canceled);
                        match state {
                            DownloadEnd::Completed => {
                                let path = self.library.downloads.get(id).map(|d| d.path.clone());
                                self.library.downloads.finish(id, DownloadState::Completed, now, kept);
                                self.web.forget_download(key);
                                if self.prefs.settings.downloads_show_done && self.surface() != Surface::Downloads {
                                    self.downloads_open = true;
                                    self.list_dirty = true;
                                }
                                if self.prefs.settings.open_safe_downloads
                                    && let Some(path) = path.filter(|p| is_safe_file(p))
                                {
                                    open_external(&path);
                                }
                            }
                            DownloadEnd::Interrupted if !user_stopped => {
                                self.library.downloads.finish(id, DownloadState::Interrupted, now, kept);
                            }
                            DownloadEnd::Interrupted => self.web.forget_download(key),
                            DownloadEnd::Resumed => {
                                if let Some(item) = self.library.downloads.get_mut(id) {
                                    item.state = DownloadState::InProgress;
                                    item.finished = None;
                                }
                            }
                        }
                        self.touch_library();
                        self.relayout();
                    }
                }
                Note::Tint { id, color } => {
                    match color {
                        Some(color) => self.tints.insert(id, color),
                        None => self.tints.remove(&id),
                    };
                    if Some(id) == front {
                        self.mark_chrome();
                        self.list_dirty = true;
                    }
                }
                Note::Upgrade { id, http, https } => {
                    self.https_tries.insert(id, http);
                    self.web.navigate(id, &https);
                }
                Note::Cursor | Note::EnvironmentMade(_) | Note::PageMade { .. } => {}
            }
        }
    }

    /// The pill starts afresh in a popover other than the one it was in.
    fn pill_owner(&mut self, owner: PillOwner) {
        if self.pill_in != Some(owner) {
            self.pill.reset();
            self.pill_in = Some(owner);
        }
    }

    /// How far the reload arrow is in its turn (eased), 0 when it is still.
    fn reload_turn(&self) -> f32 {
        let Some(at) = self.reload_spun else {
            return 0.0;
        };
        let u = (at.elapsed().as_secs_f32() / RELOAD_TURN).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - u).powi(3);
        if u >= 1.0 { 0.0 } else { eased }
    }

    /// Whether a tab on screen is loading, so its arc turns.
    fn spinning(&self) -> bool {
        if self.reduced_motion() || self.layout.tabs.is_empty() {
            return false;
        }
        let front = self.tabs.active_index();
        let separate = self.layout.tab_strip.is_some();
        self.tabs
            .all()
            .iter()
            .enumerate()
            .any(|(n, t)| t.loading && !is_own_page(&t.url) && (separate || n != front))
    }

    fn needs_animation(&self) -> bool {
        self.pill.moving()
            || self.reload_spun.is_some()
            || self.spinning()
            || self.chrome_anim.is_animating()
            || self.progress.shown
            || self.notice.is_some()
            || self.buttons.is_moving()
            || self.transitions.moving()
            || self.controls.moving()
            || self.fade.moving()
    }

    fn step(&mut self, now: Instant) {
        let dt = self
            .last_tick
            .map_or(1.0 / 120.0, |last| now.duration_since(last).as_secs_f32().min(0.05));
        self.last_tick = Some(now);
        if self.controls.moving() || self.controls.switch.is_some() || self.controls.list.is_some() {
            self.step_controls();
        }
        if self.transitions.moving() {
            let motion = mako_ui::motion::MotionPreference::from_reduced(self.reduced_motion());
            self.transitions.step(dt, motion);
            self.lay_out(true);
            if !self.transitions.moving() {
                self.hold = None;
            }
            self.place_page();
            self.damage.mark(Damage::Full);
        }
        if self.pill.moving() {
            self.pill.step(dt);
            self.list_dirty = true;
        }
        if self.reload_spun.is_some_and(|at| at.elapsed().as_secs_f32() >= RELOAD_TURN) {
            self.reload_spun = None;
            self.mark_chrome();
        }
        if self.reload_spun.is_some() || self.spinning() {
            self.mark_chrome();
        }
        if self.fade.moving() {
            let reduced = self.reduced_motion();
            self.fade.step(dt, reduced);
            self.mark_chrome();
        }
        if self.chrome_anim.is_animating() {
            self.chrome_anim.step(dt);
            self.mark_chrome();
        }
        if self.progress.shown {
            self.progress.step(dt);
            self.mark_chrome();
        }
        if self.buttons.is_moving() && self.buttons.step(now) {
            self.mark_chrome();
        }
        if self.notice.is_some_and(|(_, at)| at.elapsed() >= NOTICE_FOR) {
            self.notice = None;
            self.mark_chrome();
        }
        if !self.needs_animation() {
            self.last_tick = None;
        }
    }

    fn start_data(&self) -> StartData {
        let mut data = StartData {
            favorites: self.favorites(),
            private: self.private,
            monitor: self.settings().start_monitor,
            shortcut: !self.private,
            credit: self.settings().start_background == shell_core::sonari::settings::StartBackground::Space,
            ..StartData::default()
        };
        if !self.private {
            data.frequent = self
                .library
                .frequently_visited(12)
                .iter()
                .map(|v| Entry::new(&v.title, &v.url))
                .collect();
            data.reading = self
                .library
                .reading_list
                .iter()
                .filter(|r| !r.read)
                .take(START_ROWS)
                .map(|r| {
                    let mut e = Entry::new(&r.title, &r.url);
                    e.detail = display_address(&r.url);
                    e
                })
                .collect();
        }
        data.closed = self
            .tabs
            .closed()
            .take(START_ROWS)
            .map(|url| Entry::new("", url))
            .collect();
        data
    }

    fn start_geom(&self, data: &StartData) -> StartGeom {
        start_geometry(self.layout.page, self.scale, data, self.start_scroll)
    }

    /// The tab overview covers the sidebar's column too.
    fn overview_area(&self) -> RectF {
        RectF::new(0.0, self.layout.page.y, self.layout.width, self.layout.page.height)
    }

    fn overview_geom(&self) -> OverviewGeom {
        overview_geometry(self.overview_area(), self.scale, self.tabs.len(), self.overview_scroll)
    }

    /// The sidebar's lines: the Start Page, the window's tabs, then the saved lists, the one
    /// open with its items under it (History grouped by day).
    fn sidebar_lines(&self) -> Vec<SideLine> {
        let t = self.strings();
        let line = |row, entry: Entry, glyph: Option<char>| SideLine {
            row,
            entry,
            glyph,
            selected: false,
            expanded: false,
        };
        let header = |title: &str| line(SideRow::Header, Entry::new(title, ""), None);
        let mut lines = Vec::new();
        let mut start = line(SideRow::StartPage, Entry::new(t.page_start, ""), Some(cup::HOUSE));
        start.selected = self.surface() == Surface::Start;
        lines.push(start);
        lines.push(header(&fill(t.tab_count, &[&self.tabs.len()])));
        for (n, tab) in self.tabs.all().iter().enumerate() {
            let mut l = line(SideRow::Tab(n), Entry::new(&tab.label(t.new_tab), &tab.url), None);
            l.selected = n == self.tabs.active_index() && self.surface() != Surface::Start;
            l.glyph = match own_page(&tab.url) {
                Some(OwnPage::NewTab) => Some(cup::HOUSE),
                Some(OwnPage::Settings(_)) => Some(cup::GEAR_ALT),
                Some(OwnPage::Downloads) => Some(cup::ARROW_DOWN_CIRCLE),
                Some(OwnPage::History) => Some(cup::CLOCK),
                None => None,
            };
            lines.push(l);
        }
        lines.push(header(t.sidebar_saved));
        for (list, title, glyph) in [
            (SidebarList::Bookmarks, t.sidebar_bookmarks, cup::TAG),
            (SidebarList::ReadingList, t.sidebar_reading_list, cup::LIST_BULLET),
            (SidebarList::History, t.sidebar_history, cup::CLOCK),
        ] {
            let open = self.sidebar_list == Some(list);
            let mut l = line(SideRow::Saved(list), Entry::new(title, ""), Some(glyph));
            l.expanded = open;
            lines.push(l);
            if !open {
                continue;
            }
            match list {
                SidebarList::Bookmarks => {
                    for (n, f) in self.favorites().into_iter().enumerate() {
                        lines.push(line(SideRow::Item(list, n), f, None));
                    }
                }
                SidebarList::ReadingList => {
                    for (n, r) in self.library.reading_list.iter().enumerate() {
                        let mut e = Entry::new(&r.title, &r.url);
                        e.detail = display_address(&r.url);
                        e.dimmed = r.read;
                        lines.push(line(SideRow::Item(list, n), e, None));
                    }
                }
                SidebarList::History => {
                    let day = 24 * 60 * 60;
                    let now = now_secs();
                    let today = now - now.rem_euclid(day);
                    let mut last = "";
                    for (n, visit) in self.library.history.iter().take(200).enumerate() {
                        let heading = if visit.last >= today {
                            t.history_today
                        } else if visit.last >= today - day {
                            t.history_yesterday
                        } else {
                            t.history_earlier
                        };
                        if heading != last {
                            lines.push(header(heading));
                            last = heading;
                        }
                        lines.push(line(SideRow::Item(list, n), Entry::new(&visit.title, &visit.url), None));
                    }
                    lines.push(line(SideRow::AllHistory, Entry::new(t.history_show_all, ""), Some(cup::CLOCK)));
                    if !self.library.history.is_empty() {
                        lines.push(line(SideRow::ClearHistory, Entry::new(t.clear_history, ""), Some(cup::TRASH)));
                    }
                }
            }
        }
        lines
    }

    /// The url of a sidebar item.
    fn side_url(&self, list: SidebarList, n: usize) -> Option<String> {
        match list {
            SidebarList::Bookmarks => self.library.favorites.get(n).map(|b| b.url.clone()),
            SidebarList::ReadingList => self.library.reading_list.get(n).map(|r| r.url.clone()),
            SidebarList::History => self.library.history.get(n).map(|v| v.url.clone()),
        }
    }

    fn sidebar_geom(&self) -> Option<(SidebarGeom, Vec<SideLine>)> {
        let area = self.layout.sidebar?;
        let lines = self.sidebar_lines();
        Some((
            sidebar_geometry(area, self.layout.toolbar.height, self.scale, &lines, self.sidebar_scroll),
            lines,
        ))
    }

    fn prefs_groups(&self) -> Vec<prefs::Group> {
        if self.prefs_search.is_empty() {
            prefs::groups(self.pane, self.settings(), self.strings(), &self.about)
        } else {
            prefs::search(self.prefs_search.text(), self.settings(), self.strings(), &self.about)
        }
    }

    fn prefs_geom(&mut self, groups: &[prefs::Group]) -> PrefsGeom {
        let s = self.scale;
        let size = (Typography::BODY * s).round();
        let text = &mut self.scene.text;
        prefs::geometry(self.layout.page, s, groups, self.prefs_scroll, |row| {
            match &row.control {
                prefs::Control::Toggle(_) => (mako_ui::widgets::switch::TRACK_WIDTH * s).round(),
                prefs::Control::Text => 300.0 * s,
                prefs::Control::Slider { .. } => 240.0 * s,
                prefs::Control::Choice(choices, _) => {
                    let widest = choices
                        .iter()
                        .map(|c| text.measure_width(c, FontFace::Regular, size))
                        .fold(0.0f32, f32::max);
                    widest + 44.0 * s
                }
                prefs::Control::Button(caption) => {
                    text.measure_width(caption, FontFace::Regular, size) + 28.0 * s
                }
                prefs::Control::Info(value) => text.measure_width(value, FontFace::Regular, size) + 4.0 * s,
            }
        })
    }

    /// The History page's list, built again only when the history, the words, the period or the
    /// day changed.
    fn refresh_history_listing(&mut self) {
        use shell_core::sonari::library::local_day;
        let offset = self.library.utc_offset;
        let now = now_secs();
        let print = self
            .library
            .history
            .iter()
            .fold(self.library.history.len() as u64, |h, v| {
                h.wrapping_mul(1_000_003) ^ (v.last as u64).wrapping_add(u64::from(v.count)).wrapping_add(v.days.len() as u64)
            });
        let key = (print, self.history_search.text().to_string(), self.history_period, local_day(now, offset));
        if self.history_listing.key != key || (self.history_listing.lines.is_empty() && !self.library.history.is_empty()) {
            let lines = shell_core::sonari::history::lines(&self.library.history, &key.1, key.2, now, offset);
            self.history_listing = history_page::Listing::new(key, lines);
        }
    }

    /// The History page laid out; the icons of the sites on screen are read from disk then.
    fn history_page_geom(&mut self) -> history_page::PageGeom {
        self.refresh_history_listing();
        let t = self.strings();
        let size = (Typography::BODY * self.scale).round();
        let text = &mut self.scene.text;
        let geom = history_page::geometry(
            self.layout.page,
            self.scale,
            &self.history_listing,
            self.history_scroll,
            |caption| text.measure_width(caption, FontFace::Regular, size),
            &history_page::Captions {
                clear: t.clear_history,
                remove: t.menu_remove,
                cancel: t.ask_cancel,
                remove_day: t.history_remove_day,
            },
        );
        for &(row, _) in &geom.shown {
            let shell_core::sonari::history::Row::Line(n) = self.history_listing.rows[row] else {
                continue;
            };
            let Some(visit) = self.history_listing.lines.get(n).and_then(|l| self.library.history.get(l.visit)) else {
                continue;
            };
            if let Some(site) = site_key(&visit.url)
                && !self.site_icons.contains_key(&site)
                && let Some(icon) = self.favicons.load(&site)
            {
                self.site_icons.insert(site, icon);
            }
        }
        geom
    }

    fn history_page_action(&mut self, window: &mut MakoAppWindow, item: history_page::HistoryItem) {
        use history_page::{HistoryItem, LinePart};
        match item {
            HistoryItem::Search => {
                self.history_search_focused = true;
            }
            HistoryItem::Period(period) => {
                self.history_period = period;
                self.history_scroll = 0.0;
            }
            HistoryItem::Clear => {
                let Some(g) = self.surfaces.history.as_ref() else {
                    return;
                };
                let now = now_secs();
                let offset = self.library.utc_offset;
                let today_began = shell_core::sonari::library::local_day(now, offset) * 86_400 - offset;
                let builder = menus::clear_history_menu(self.strings(), now, today_began);
                self.pending_menu = Some(builder.pending((g.clear.x, g.clear.bottom()), AnchorPlacement::Below));
            }
            HistoryItem::CancelSelection => self.history_selected.clear(),
            HistoryItem::RemoveSelected => {
                for (url, day) in std::mem::take(&mut self.history_selected) {
                    self.library.remove_visit_on(&url, day);
                }
                self.write_library();
            }
            HistoryItem::RemoveDay(day) => {
                self.library.remove_day(day);
                self.history_selected.retain(|(_, d)| *d != day);
                self.write_library();
            }
            HistoryItem::Line(n, part) => {
                let Some(line) = self.history_listing.lines.get(n).copied() else {
                    return;
                };
                let Some(key) = history_page::chosen(&line, &self.library.history) else {
                    return;
                };
                match part {
                    LinePart::Check => {
                        if !self.history_selected.remove(&key) {
                            self.history_selected.insert(key);
                        }
                    }
                    LinePart::Remove => {
                        self.library.remove_visit_on(&key.0, key.1);
                        self.history_selected.remove(&key);
                        self.write_library();
                    }
                    // With lines chosen a click chooses another, as in Chrome.
                    LinePart::Body if !self.history_selected.is_empty() => {
                        if !self.history_selected.remove(&key) {
                            self.history_selected.insert(key);
                        }
                    }
                    LinePart::Body => {
                        let new_tab = self.page_mods.ctrl;
                        self.open_entry(window, &key.0, new_tab);
                    }
                }
            }
        }
        self.damage.mark(Damage::Full);
    }

    /// The Downloads page laid out, with the files' own icons loaded once each.
    fn downloads_page_geom(&mut self) -> downloads_page::PageGeom {
        let side = (52.0 * self.scale).round() as u32;
        let missing: Vec<String> = self
            .library
            .downloads
            .items
            .iter()
            .filter(|d| d.state == DownloadState::Completed && !self.file_icons.contains_key(&d.path))
            .map(|d| d.path.clone())
            .collect();
        for path in missing {
            let icon = crate::icons::extract_path_icon_bitmap(std::path::Path::new(&path), false, side);
            if icon.is_valid() {
                self.file_icons.insert(path, icon);
            }
        }
        let strings = self.strings();
        let size = (Typography::BODY * self.scale).round();
        let shown = downloads_page::matching(&self.library.downloads.items, self.downloads_search.text());
        let text = &mut self.scene.text;
        downloads_page::geometry(
            self.layout.page,
            self.scale,
            &shown,
            now_secs(),
            self.downloads_scroll,
            |caption| text.measure_width(caption, FontFace::Regular, size),
            (strings.downloads_open_folder, strings.downloads_clear_all),
        )
    }

    /// A click on the Downloads page.
    fn download_page_action(&mut self, window: &mut MakoAppWindow, item: downloads_page::PageItem) {
        use downloads_page::{PageItem, Part};
        match item {
            PageItem::OpenFolder => {
                let folder = if self.prefs.settings.download_folder.is_empty() {
                    std::env::var("USERPROFILE").map(|home| format!(r"{home}\Downloads")).unwrap_or_default()
                } else {
                    self.prefs.settings.download_folder.clone()
                };
                if !folder.is_empty() {
                    open_external(&folder);
                }
            }
            PageItem::ClearAll => self.download_action(DownloadHit::Clear),
            PageItem::Search => {
                self.downloads_search_focused = true;
                window.take_keyboard_focus();
            }
            PageItem::Item(id, part) => {
                let Some(d) = self.library.downloads.get(id).cloned() else {
                    return;
                };
                let key = self.engine_key(id);
                match part {
                    Part::Body if d.state == DownloadState::Completed => open_external(&d.path),
                    Part::Body => {}
                    Part::Pause => {
                        if let Some(key) = key {
                            self.web.pause_download(key, true);
                        }
                        if let Some(item) = self.library.downloads.get_mut(id) {
                            item.state = DownloadState::Paused;
                        }
                    }
                    Part::Cancel => {
                        if let Some(key) = key {
                            self.web.cancel_download(key);
                        }
                        let kept = self.prefs.settings.downloads_kept;
                        self.library.downloads.finish(id, DownloadState::Canceled, now_secs(), kept);
                    }
                    Part::Show => show_in_folder(&d.path),
                    Part::Retry if d.state == DownloadState::Paused => {
                        if let Some(key) = key {
                            self.web.pause_download(key, false);
                        }
                        if let Some(item) = self.library.downloads.get_mut(id) {
                            item.state = DownloadState::InProgress;
                        }
                    }
                    Part::Retry => {
                        // The address again, in a tab behind: the file comes as a new download.
                        self.library.downloads.remove(id);
                        self.open_tab(window, &d.url, false);
                    }
                    Part::Copy => {
                        use mako_ui::widgets::text_field::Clipboard;
                        crate::app_kit::clipboard::SystemClipboard.set_text(&d.url);
                    }
                    Part::Remove => {
                        if let Some(key) = key {
                            self.web.forget_download(key);
                        }
                        self.library.downloads.remove(id);
                    }
                }
                self.touch_library();
            }
        }
        self.relayout();
    }

    /// Memory Saver: tabs left in the back long enough give their memory back.
    fn sleep_idle_tabs(&mut self) {
        let Some(minutes) = self.prefs.settings.memory_saver.minutes() else {
            return;
        };
        let front = self.tabs.active_id();
        let now = Instant::now();
        for tab in self.tabs.all() {
            if Some(tab.id) == front || tab.playing_audio || is_own_page(&tab.url) {
                continue;
            }
            let since = *self.last_front.entry(tab.id).or_insert(now);
            if now.duration_since(since).as_secs() >= minutes * 60 {
                self.web.suspend(tab.id);
            }
        }
    }

    /// The Start Page's background: the desktop wallpaper, small and drawn large again (which
    /// blurs it), under a veil of the theme; made once for a size and a theme.
    fn refresh_start_backdrop(&mut self) {
        let (w, h) = (self.layout.page.width as u32, self.layout.page.height as u32);
        let dark = self.dark();
        if w == 0 || h == 0 || self.start_backdrop.as_ref().is_some_and(|b| b.0 == (w, h, dark)) {
            return;
        }
        self.ensure_start_source(w, h);
        let soft = self.settings().start_soft;
        let Some((_, thumb)) = self.start_source.as_ref() else {
            return;
        };
        if thumb.width <= 1 {
            // No picture: the page's own colours.
            self.start_backdrop = Some(((w, h, dark), IconBitmap::new(1, 1, vec![0])));
            return;
        }
        let mut pixels = vec![0u32; (w * h) as usize];
        {
            let mut c = Canvas::new(&mut pixels, w as usize, h as usize);
            // Cover the page, the picture's middle in its middle.
            let k = (w as f32 / thumb.width as f32).max(h as f32 / thumb.height as f32);
            let (cw, ch) = (thumb.width as f32 * k, thumb.height as f32 * k);
            c.blit_bitmap(thumb, RectF::new((w as f32 - cw) * 0.5, (h as f32 - ch) * 0.5, cw, ch), 1.0);
        }
        // Softly out of focus, as Safari's background picture behind the Start Page; sharp, it
        // is only veiled enough for the panels over it to read.
        if soft {
            let radius = ((w.max(h) as f32) / 60.0).max(6.0) as usize;
            soften(&mut pixels, w as usize, h as usize, radius);
            soften(&mut pixels, w as usize, h as usize, radius);
        }
        {
            let mut c = Canvas::new(&mut pixels, w as usize, h as usize);
            let veil = match (soft, dark) {
                (true, true) => 0x80_000000,
                (true, false) => 0x66_FFFFFF,
                (false, true) => 0x50_000000,
                (false, false) => 0x38_FFFFFF,
            };
            c.fill_rect(RectF::new(0.0, 0.0, w as f32, h as f32), veil);
        }
        self.start_backdrop = Some(((w, h, dark), IconBitmap::new(w, h, pixels)));
    }

    /// Lays Sonari's own surfaces out again.
    fn build_surfaces(&mut self) -> Surfaces {
        let surface = self.surface();
        if surface == Surface::Start && (self.start_backdrop.is_none() || !self.transitions.moving()) {
            self.refresh_start_backdrop();
        }
        let start = (surface == Surface::Start).then(|| {
            let data = self.start_data();
            // The sites' own icons, kept from their visits.
            for entry in data.favorites.iter().chain(&data.frequent).chain(&data.reading).chain(&data.closed) {
                if let Some(site) = site_key(&entry.url)
                    && !self.site_icons.contains_key(&site)
                    && let Some(icon) = self.favicons.load(&site)
                {
                    self.site_icons.insert(site, icon);
                }
            }
            let geom = self.start_geom(&data);
            (data, geom)
        });
        let overview = (surface == Surface::Overview).then(|| self.overview_geom());
        let sidebar = if surface == Surface::Overview {
            None
        } else {
            self.sidebar_geom()
        };
        let prefs = (surface == Surface::Settings).then(|| {
            let groups = self.prefs_groups();
            let geom = self.prefs_geom(&groups);
            (groups, geom)
        });
        let downloads = (surface == Surface::Downloads).then(|| self.downloads_page_geom());
        let history = (surface == Surface::History).then(|| self.history_page_geom());
        let error = self.front_error().map(|(error, host)| {
            let t = self.strings();
            errors::geometry(&mut self.scene.text, t, error, &host, self.layout.page, self.scale)
        });
        Surfaces {
            error,
            downloads,
            history,
            start,
            overview,
            sidebar,
            prefs,
            ready: true,
        }
    }

    /// Draws `dirty`; `full` lays Sonari's own surfaces out again first.
    fn render(&mut self, dirty: ScreenRect, full: bool) {
        let reload_turn = self.reload_turn();
        let start_work = self.start_work();
        let len = self.width.max(1) as usize * self.height.max(1) as usize;
        if self.frame.len() != len {
            self.frame.resize(len, 0);
        }
        let palette = self.palette();
        let dark = self.dark();
        let s = self.scale;
        let strings = self.strings();
        let surface = self.surface();
        let add_extension = self.store_page().is_some();
        if full || !self.surfaces.ready {
            self.surfaces = self.build_surfaces();
        }
        let surfaces = std::mem::take(&mut self.surfaces);
        let (start, overview, sidebar, prefs) =
            (&surfaces.start, &surfaces.overview, &surfaces.sidebar, &surfaces.prefs);
        let favorites = self.favorites();
        let overview_tabs: Vec<Entry> = self
            .tabs
            .all()
            .iter()
            .map(|t| Entry::new(&t.label(strings.new_tab), &t.url))
            .collect();

        let mut root = Canvas::new(&mut self.frame, self.width as usize, self.height as usize);
        let mut canvas = root.with_clip(ClipRect {
            x0: dirty.x,
            y0: dirty.y,
            x1: dirty.right(),
            y1: dirty.bottom(),
        });
        if canvas.clip.is_empty() {
            return;
        }
        let page = self.layout.page;
        if canvas.is_visible(page) {
            canvas.fill_rect(page, palette.background | 0xFF00_0000);
            match (surface, start, prefs) {
                (Surface::Web, _, _) if self.engine_failed => {
                    self.scene
                        .draw_no_engine(&mut canvas, page, strings, &palette, s);
                }
                (Surface::Start, Some((data, geom)), _) => {
                    // The wallpaper, softened, under the Start Page, as Safari's background image.
                    // While parts slide it stays the size it was made, only moving with the page:
                    // resampling it each frame would cost more than the whole rest of the frame.
                    let picture = self.start_backdrop.as_ref().filter(|b| b.0.2 == dark);
                    if picture.is_none_or(|(_, p)| (p.width as f32) < page.width || (p.height as f32) < page.height) {
                        let (top, bottom) = if dark { (0xFF_1B2433, 0xFF_0F1016) } else { (0xFF_E6EDF8, 0xFF_F7F1FA) };
                        canvas.fill_rounded_gradient(page, 0.0, top, bottom);
                    }
                    if let Some((_, picture)) = picture {
                        let own = RectF::new(page.x, page.y, picture.width as f32, picture.height as f32);
                        let mut within = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(page));
                        within.blit_bitmap(picture, own, 1.0);
                    }
                    self.scene.draw_start(
                        &mut canvas,
                        page,
                        geom,
                        data,
                        [
                            strings.start_favorites,
                            strings.start_frequent,
                            strings.start_reading_list,
                            strings.start_recently_closed,
                        ],
                        (strings.private_browsing, strings.private_detail),
                        strings.start_no_favorites,
                        strings.address_placeholder,
                        &self.site_icons,
                        self.page_hover,
                        &start_work,
                        &palette,
                        s,
                    );
                }
                (Surface::Error, _, _) if surfaces.error.is_some() => {
                    let geom = surfaces.error.as_ref().expect("laid out");
                    errors::draw(
                        &mut canvas,
                        &mut self.scene.text,
                        strings,
                        geom,
                        page,
                        self.page_hover == Some(PageHit::Retry),
                        &palette,
                        self.appearance.glass,
                        s,
                    );
                }
                (Surface::History, _, _) if surfaces.history.is_some() => {
                    let geom = surfaces.history.as_ref().expect("laid out");
                    let offset = self.library.utc_offset;
                    self.scene.draw_history_page(
                        &mut canvas,
                        page,
                        &history_page::PageView {
                            listing: &self.history_listing,
                            history: &self.library.history,
                            geom,
                            hovered: match self.page_hover {
                                Some(PageHit::History(item)) => Some(item),
                                _ => None,
                            },
                            selected: &self.history_selected,
                            period: self.history_period,
                            search: &self.history_search,
                            search_focused: self.history_search_focused,
                            icons: &self.site_icons,
                            strings,
                            ui: shell_core::i18n::ui_strings(self.lang),
                            cal: shell_core::calendar::calendar_strings(self.lang),
                            today: shell_core::sonari::library::local_day(now_secs(), offset),
                            offset,
                            h24: self.lang == Language::PtBr,
                        },
                        &palette,
                        dark,
                        s,
                    );
                }
                (Surface::Downloads, _, _) if surfaces.downloads.is_some() => {
                    let geom = surfaces.downloads.as_ref().expect("laid out");
                    let shown = downloads_page::matching(&self.library.downloads.items, self.downloads_search.text());
                    self.scene.draw_downloads_page(
                        &mut canvas,
                        page,
                        &downloads_page::PageView {
                            items: &shown,
                            all: &self.library.downloads.items,
                            geom,
                            hovered: match self.page_hover {
                                Some(PageHit::Download(item)) => Some(item),
                                _ => self.download_page_hover,
                            },
                            search: &self.downloads_search,
                            search_focused: self.downloads_search_focused,
                            icons: &self.file_icons,
                            strings,
                        },
                        &palette,
                        dark,
                        s,
                    );
                }
                (Surface::Settings, _, Some((groups, geom))) => {
                    self.scene.draw_prefs(
                        &mut canvas,
                        page,
                        &prefs::PrefsView {
                            pane: self.pane,
                            icons: &self.ext_icons,
                            groups,
                            geom,
                            hovered: self.pref_hover,
                            field: self.pref_field.as_ref(),
                            homepage: &self.prefs.settings.homepage,
                            search: &self.prefs_search,
                            search_focused: self.prefs_search_focused,
                            strings,
                            glass: self.appearance.glass,
                            switch: self.controls.switch,
                            list: self.controls.list.as_ref(),
                            slider: self.controls.slider,
                        },
                        &palette,
                        dark,
                        s,
                    );
                }
                _ => {}
            }
        }
        if let Some(geom) = overview {
            let previews: Vec<Option<&IconBitmap>> = self
                .tabs
                .all()
                .iter()
                .map(|t| self.previews.get(&t.id))
                .collect();
            self.scene.draw_overview(
                &mut canvas,
                RectF::new(0.0, page.y, self.layout.width, page.height),
                geom,
                &overview_tabs,
                self.tabs.active_index(),
                &previews,
                strings.overview_title,
                &self.site_icons,
                self.page_hover,
                &palette,
                dark,
                s,
            );
        }
        if let (Some((geom, lines)), Some(area)) = (sidebar, self.layout.sidebar) {
            self.scene.draw_sidebar(
                &mut canvas,
                area,
                geom,
                lines,
                &self.site_icons,
                self.page_hover,
                &palette,
                dark,
                s,
            );
        }
        // The toolbar takes the page's colour, and its ink follows how dark that is.
        let tint = self
            .tabs
            .active_id()
            .filter(|_| surface == Surface::Web && self.prefs.settings.color_in_tab_bar && !self.private)
            .and_then(|id| self.tints.get(&id).copied());
        // From one colour to the next, never a jump.
        let base = palette.background | 0xFF00_0000;
        self.fade.aim(tint.map_or(base, |t| fade::toolbar_tint(base, t, dark)));
        let shown = self.fade.now();
        let tint = (!self.private && shown != base).then_some(shown);
        let (chrome_palette, chrome_dark) = match tint {
            Some(tint) => (tokens(&self.appearance, is_dark_color(tint)), is_dark_color(tint)),
            None => (palette, dark),
        };
        let view = View {
            lights: Lights {
                state: self.chrome_state,
                anim: self.chrome_anim.snapshot(),
            },
            strings,
            tabs: &self.tabs,
            field: &self.field,
            field_focused: self.field_focused,
            completion: self.completion.as_deref(),
            hovered: self.hovered,
            progress: self.progress.shown(),
            spin: self.spin_epoch.elapsed().as_secs_f32() * 1.25 % 1.0,
            reload_turn,
            private: self.private,
            icons: &self.icons,
            show_icons: self.prefs.settings.website_icons_in_tabs,
            always_titles: self.prefs.settings.always_show_titles,
            full_address: self.prefs.settings.show_full_address,
            add_extension,
            site_panel_open: self.site_panel.is_some(),
            extensions_open: self.corner.is_some(),
            drag: self.drag.filter(|d| d.moved).map(|d| (d.index, d.dx)),
            favorites: &favorites,
            site_icons: &self.site_icons,
            notice: self.notice.map(|(n, _)| n),
            overview: self.overview,
            downloads: (!self.library.downloads.is_empty()).then(|| {
                let got = self.library.downloads.items.iter().filter(|d| d.is_active()).map(|d| d.received).sum();
                (self.library.downloads.any_active(), self.library.downloads.overall(), got)
            }),
            tint,
            buttons: &self.buttons,
            glass: self.appearance.glass,
        };
        self.scene
            .draw_chrome(&mut canvas, &self.layout, &view, &chrome_palette, chrome_dark);
        self.surfaces = surfaces;
    }

    fn paint(&mut self, window: &mut MakoAppWindow) {
        self.sync_monitor(window);
        if self.closing || window.is_minimized() {
            window.set_animating(false);
            return;
        }
        self.show_suggestions();
        let damage = std::mem::take(&mut self.damage);
        let (w, h) = (self.width as i32, self.height as i32);
        let rect = match damage {
            Damage::Clean => {
                window.set_animating(self.needs_animation());
                return;
            }
            Damage::Full | Damage::Redraw => ScreenRect::new(0, 0, w, h),
            Damage::Chrome => {
                let chrome = inflate(self.layout.chrome, 2.0 * self.scale);
                ScreenRect::new(0, 0, w, (chrome.bottom().ceil() as i32).min(h))
            }
            // The monitor's panel and its shadow; the whole window when it is not laid out.
            Damage::Monitor => match self.surfaces.start.as_ref().and_then(|(_, g)| g.monitor) {
                Some((panel, _)) => {
                    let r = inflate(panel, 28.0 * self.scale);
                    let (x0, y0) = ((r.x.floor() as i32).max(0), (r.y.floor() as i32).max(0));
                    let (x1, y1) = ((r.right().ceil() as i32).min(w), (r.bottom().ceil() as i32).min(h));
                    ScreenRect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
                }
                None => ScreenRect::new(0, 0, w, h),
            },
        };
        if rect.is_empty() {
            window.set_animating(self.needs_animation());
            return;
        }
        self.render(rect, damage == Damage::Full);
        match window.present_rects(self.width, self.height, &self.frame, &[rect]) {
            Ok(()) => {
                self.present_failures = 0;
                self.frames_drawn = self.frames_drawn.saturating_add(1);
            }
            Err(_) => {
                self.damage = Damage::Full;
                self.present_failures = self.present_failures.saturating_add(1);
                if self.present_failures >= PRESENT_ATTEMPTS {
                    window.request_close();
                }
            }
        }
        window.set_animating(self.needs_animation());
    }
}

/// Runs a Sonari window on the calling thread until it closes. `args` are what it was started
/// with: addresses or files to open, and `--private` for a private window.
pub fn run_sonari_app(args: Vec<String>) -> Result<(), PortError> {
    let prefs_path = default_sonari_prefs_path();
    let mut prefs = std::fs::read_to_string(&prefs_path)
        .ok()
        .and_then(|text| SonariPreferences::from_json(&text))
        .unwrap_or_default();
    let library_path = default_library_path();
    let favicons_dir = library_path.with_file_name("favicons");
    let space_dir = library_path.with_file_name("start");
    let library_seen = file_stamp(&library_path);
    let mut library = std::fs::read_to_string(&library_path)
        .ok()
        .and_then(|text| Library::from_json(&text))
        .unwrap_or_default();
    library.utc_offset = i64::from(crate::finder_fs::local_utc_offset_secs());
    library.prune(prefs.settings.history_kept, now_secs());
    // What was coming when Sonari last closed did not finish.
    for item in library.downloads.items.iter_mut().filter(|d| d.is_active()) {
        item.state = DownloadState::Interrupted;
    }
    library
        .downloads
        .prune(prefs.settings.downloads_kept, now_secs(), false);
    let urls: Vec<String> = args.iter().filter(|a| *a != PRIVATE_ARG).cloned().collect();
    let private = args.iter().any(|a| a == PRIVATE_ARG)
        || (urls.is_empty() && prefs.settings.opens_with == OpensWith::NewPrivateWindow);

    let appearance = DockConfig::load_or_create(&dock_config_path())
        .map(|config| config.appearance())
        .unwrap_or_default();
    let lang = appearance.menu_bar.language.resolve(system_ui_language());
    set_active_language(lang);
    let os_dark = windows_apps_use_dark_theme();
    let dark = private || appearance.interface.dark(os_dark);
    let work_areas: Vec<ScreenRect> = all_monitors_metrics()
        .iter()
        .map(|monitor| monitor.metrics.work_area)
        .collect();
    let rect = opening_rect(prefs.window_rect, &work_areas, pointer_monitor_metrics());
    let strings = sonari_strings_in(lang);
    let title = if private {
        strings.private_browsing
    } else {
        strings.app_title
    };

    let mut window = MakoAppWindow::create(&window_config(rect, dark, true, title))?;
    let (width, height, scale) = window.client_size_and_dpi();
    let fonts = Win32FontSource.load_ui_fonts();
    let host = window.content_visual();
    let web = Web::start(
        window.hwnd(),
        host,
        window.wake_handle(),
        page_language(lang),
        claims,
        private,
        &prefs.settings,
    );
    let pinned = if private {
        Vec::new()
    } else {
        std::mem::take(&mut prefs.pinned)
    };
    let session = std::mem::take(&mut prefs.session);
    let restore =
        !private && urls.is_empty() && prefs.settings.opens_with == OpensWith::LastSession;
    let mut app = SonariApp {
        prefs_path,
        prefs,
        library_path,
        library,
        library_dirty: false,
        last_save: Instant::now(),
        library_seen,
        last_favorite: Instant::now() - Duration::from_secs(1),
        appearance,
        lang,
        os_dark,
        host_dark: dark,
        active: true,
        minimized: false,
        maximized: window.is_maximized(),
        closing: false,
        present_failures: 0,
        width,
        height,
        scale,
        frame: Vec::new(),
        damage: Damage::Full,
        scene: Scene::new(&fonts),
        layout: Layout::compute(LayoutInput {
            width,
            height,
            scale,
            mode: TabLayout::Separate,
            tabs: 1,
            pinned: 0,
            active: 0,
            favorites: None,
            sidebar: false,
            full_screen: false,
            downloads: false,
            slide: None,
            extensions: false,
        }),
        tabs: Tabs::new(),
        engine_failed: web.failed(),
        web,
        private,
        field: TextField::new("", ADDRESS_MOST),
        field_focused: false,
        completion: None,
        hovered: None,
        pressed: None,
        page_hover: None,
        page_pressed: None,
        pref_hover: None,
        chrome_state: WindowChromeState::new(WindowCapabilities::STANDARD),
        chrome_anim: ChromeAnimation::default(),
        progress: Progress::default(),
        full_screen: false,
        last_tick: None,
        icons: HashMap::new(),
        site_icons: HashMap::new(),
        previews: HashMap::new(),
        overview: false,
        overview_scroll: 0.0,
        sidebar_list: None,
        sidebar_scroll: 0.0,
        tints: HashMap::new(),
        fade: fade::Fade::default(),
        start_scroll: 0.0,
        prefs_scroll: 0.0,
        pane: Pane::default(),
        pref_field: None,
        drag: None,
        pending_menu: None,
        chosen: Rc::new(Cell::new(None)),
        notice: None,
        favorite_widths: Vec::new(),
        fetcher: Fetcher::new(window.wake_handle()),
        engine_lines: Vec::new(),
        lines: Vec::new(),
        selected: None,
        // Made first, so it lies under the layer of the sheets and popovers.
        corner: None,
        corner_geom: None,
        ext_icons: HashMap::new(),
        site_panel: None,
        site_geom: None,
        asked: HashMap::new(),
        find: None,
        find_geom: None,
        find_layer: window.top_layer(),
        find_pixels: Vec::new(),
        find_focused: false,
        top_layer: window.top_layer(),
        list: None,
        list_dirty: false,
        list_pixels: Vec::new(),
        over_list: false,
        buttons: mako_ui::widgets::button::ButtonPhysics::default(),
        surfaces: Surfaces::default(),
        prefs_search: TextField::new("", 200),
        prefs_search_focused: false,
        about: prefs::About {
            sonari: env!("CARGO_PKG_VERSION").to_string(),
            engine: web::engine_version(),
            ..prefs::About::default()
        },
        https_tries: HashMap::new(),
        last_front: HashMap::new(),
        pending_folder: false,
        folder_chosen: Rc::new(Cell::new(None)),
        controls: controls::Controls::default(),
        installer: extensions::Installer::new(window.wake_handle()),
        engine_extensions: Vec::new(),
        elsewhere: Vec::new(),
        pending_install: None,
        store_begin: None,
        store_complete: Vec::new(),
        pending_pick: None,
        picked: Rc::new(Cell::new(None)),
        typed_next: std::collections::HashSet::new(),
        reload_spun: None,
        spin_epoch: Instant::now(),
        pill: menu_look::Pill::default(),
        pill_in: None,
        type_icons: crate::finder_fs::Win32FileIconProvider::new(),
        status: None,
        transitions: transitions::Transitions::default(),
        animate_next: false,
        hold: None,
        errors: HashMap::new(),
        page_menu: None,
        page_pointer: (0.0, 0.0),
        sheets: VecDeque::new(),
        sheet_geom: None,
        browsers: Vec::new(),
        importer: import::Importer::new(window.wake_handle()),
        pending_import_file: false,
        import_file_chosen: Rc::new(Cell::new(None)),
        wallpaper: crate::app_kit::wallpaper::WallpaperProbe::default(),
        start_backdrop: None,
        start_source: None,
        space: space::Space::new(space_dir, window.wake_handle()),
        space_picture: None,
        monitor: monitor::Monitor::new(window.wake_handle()),
        monitor_stats: None,
        frames_drawn: 0,
        frames_since: Instant::now(),
        frame_rate: 0.0,
        start_seen: None,
        downloads_search: TextField::new("", 200),
        downloads_search_focused: false,
        downloads_scroll: 0.0,
        download_page_hover: None,
        history_search: TextField::new("", 200),
        history_search_focused: false,
        history_scroll: 0.0,
        history_period: shell_core::sonari::history::Period::All,
        history_selected: std::collections::HashSet::new(),
        history_listing: history_page::Listing::default(),
        page_mods: WinModifiers::default(),
        favicons: favicons::Store::new((!private).then_some(favicons_dir)),
        file_icons: HashMap::new(),
        downloads_open: false,
        download_keys: HashMap::new(),
        download_hover: None,
        popover_panel: None,
        clock: Instant::now(),
    };

    for url in &pinned {
        let id = app.open_tab(&mut window, url, false);
        app.tabs.set_pinned(id, true);
    }
    let mut wanted: Vec<String> = urls
        .iter()
        .filter_map(|url| app.settings().resolve_input(url))
        .collect();
    if restore {
        wanted.extend(session);
    }
    if wanted.is_empty() {
        let url = app.settings().new_page_url(app.settings().new_windows, None);
        app.open_tab(&mut window, &url, true);
    } else {
        // In the order given: each after the last, then the first in front.
        let first = app.tabs.len();
        for url in &wanted {
            app.open_tab(&mut window, url, true);
        }
        app.tabs.select(first);
    }
    app.buttons.set_reduced_motion(app.appearance.reduce_motion);
    app.relayout();
    app.show_active(&mut window);
    app.after_switch(&mut window);

    app.wallpaper.load(window.window_rect(), window.wake_handle());
    app.find_browsers();
    app.sync_backdrop();
    app.sync_motion();
    extensions::clear_staging();
    app.web.extensions(web::ExtensionOp::List);
    // Memory Saver looks at the tabs in the back once a minute.
    let wake = window.wake_handle();
    let _ = std::thread::Builder::new()
        .name("sonari-memory-saver".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(60));
            wake.wake();
        });

    loop {
        let opening = !window.is_visible();
        if !opening {
            window.focus_and_restore();
        }
        app.active = opening || window.is_active();
        app.paint(&mut window);
        window.run_event_loop(&mut app);
        if app.closing || !window.has_glass_backdrop() || app.present_failures < PRESENT_ATTEMPTS {
            let kept = app.prefs.settings.downloads_kept;
            app.library.downloads.prune(kept, now_secs(), true);
            app.library_dirty = true;
            app.persist(&window);
            app.web.close_all();
            return Ok(());
        }
        // A lost compositor surface needs a new window, with its pages in a child window.
        app.web.close_all();
        app.top_layer = None;
        app.list = None;
        let rect = window.window_rect();
        drop(window);
        window = MakoAppWindow::create(&window_config(rect, app.host_dark, false, title))?;
        app.web = Web::start(
            window.hwnd(),
            None,
            window.wake_handle(),
            page_language(lang),
            claims,
            app.private,
            &app.prefs.settings,
        );
        let urls: Vec<(u64, String)> = app
            .tabs
            .all()
            .iter()
            .filter(|t| !is_own_page(&t.url))
            .map(|tab| (tab.id, tab.url.clone()))
            .collect();
        for (id, url) in urls {
            app.web.open(id, &url);
        }
        app.present_failures = 0;
        app.relayout();
        app.show_active(&mut window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: WinModifiers = WinModifiers {
        ctrl: false,
        shift: false,
        alt: false,
    };
    const CTRL: WinModifiers = WinModifiers {
        ctrl: true,
        shift: false,
        alt: false,
    };
    const CTRL_SHIFT: WinModifiers = WinModifiers {
        ctrl: true,
        shift: true,
        alt: false,
    };
    const ALT: WinModifiers = WinModifiers {
        ctrl: false,
        shift: false,
        alt: true,
    };

    #[test]
    fn safaris_keys_work_with_ctrl() {
        for (key, mods, command) in [
            (VK_L, CTRL, Command::FocusAddress),
            (VK_D, ALT, Command::FocusAddress),
            (VK_F6, NONE, Command::FocusAddress),
            (VK_T, CTRL, Command::NewTab),
            (VK_T, CTRL_SHIFT, Command::ReopenTab),
            (VK_N, CTRL, Command::NewWindow),
            (VK_N, CTRL_SHIFT, Command::NewPrivateWindow),
            (VK_W, CTRL, Command::CloseTab),
            (vk::TAB, CTRL, Command::NextTab),
            (vk::TAB, CTRL_SHIFT, Command::PreviousTab),
            (vk::OEM_CLOSE_BRACKET, CTRL_SHIFT, Command::NextTab),
            (b'1' as u16, CTRL, Command::Tab(0)),
            (b'9' as u16, CTRL, Command::LastTab),
            (VK_R, CTRL, Command::Reload),
            (VK_OEM_PERIOD, CTRL, Command::Stop),
            (vk::LEFT, ALT, Command::Back),
            (vk::OEM_OPEN_BRACKET, CTRL, Command::Back),
            (VK_H, CTRL_SHIFT, Command::Home),
            (vk::OEM_PLUS, CTRL, Command::ZoomIn),
            (b'0' as u16, CTRL, Command::ActualSize),
            (VK_OEM_COMMA, CTRL, Command::Settings),
            (VK_D, CTRL, Command::AddFavorite),
            (VK_D, CTRL_SHIFT, Command::AddReadingList),
            (VK_L, CTRL_SHIFT, Command::ToggleSidebar),
            (VK_B, CTRL_SHIFT, Command::ToggleFavoritesBar),
            (VK_OEM_2, CTRL, Command::ToggleStatusBar),
            (VK_OEM_5, CTRL_SHIFT, Command::Overview),
            (VK_Y, CTRL, Command::ShowHistory),
        ] {
            assert_eq!(command_for(key, mods), Some(command), "{key:#x} {mods:?}");
        }
    }

    #[test]
    fn typing_and_the_system_keys_stay_with_the_page_and_windows() {
        for (key, mods) in [
            (VK_L, NONE),
            (b'C' as u16, CTRL),
            (b'V' as u16, CTRL),
            (VK_F4, ALT),
            (vk::ESCAPE, NONE),
            (vk::LEFT, NONE),
            (vk::TAB, NONE),
            (VK_W, CTRL_SHIFT),
            // The engine zooms and prints a page itself.
            (vk::OEM_PLUS, CTRL),
            (VK_P, CTRL),
        ] {
            assert!(!claims(key, mods), "{key:#x} {mods:?}");
        }
        assert!(claims(VK_T, CTRL) && claims(VK_D, CTRL));
        // Find on Page is Sonari's own bar, not the engine's.
        assert!(claims(VK_F, CTRL) && claims(VK_G, CTRL) && claims(VK_G, CTRL_SHIFT));
    }

    #[test]
    fn the_loading_bar_creeps_then_finishes_and_goes_away() {
        let mut bar = Progress::default();
        assert!(!bar.step(0.016), "nothing to show, nothing to draw");
        bar.start();
        for _ in 0..600 {
            bar.step(1.0 / 60.0);
        }
        let crept = bar.shown().unwrap();
        assert!(crept > 0.5 && crept < 0.9, "it never gets there alone: {crept}");
        bar.finish();
        let mut frames = 0;
        while bar.step(1.0 / 60.0) {
            frames += 1;
            assert!(frames < 120, "it settles");
        }
        assert_eq!(bar.shown(), None, "and stops asking for frames");
    }

    #[test]
    fn damage_only_grows_until_it_is_drawn() {
        let mut damage = Damage::Clean;
        damage.mark(Damage::Chrome);
        assert_eq!(damage, Damage::Chrome);
        damage.mark(Damage::Redraw);
        assert_eq!(damage, Damage::Redraw);
        damage.mark(Damage::Full);
        damage.mark(Damage::Chrome);
        assert_eq!(damage, Damage::Full);
        assert_eq!(std::mem::take(&mut damage), Damage::Full);
        assert_eq!(damage, Damage::Clean);
    }

    #[test]
    fn a_window_returns_where_it_was_or_opens_centred() {
        let monitor = MonitorMetrics {
            work_area: ScreenRect::new(0, 0, 1920, 1040),
            ..MonitorMetrics::default()
        };
        let areas = [monitor.work_area];
        let kept = opening_rect(Some((100, 80, 1000, 700)), &areas, monitor);
        assert_eq!(kept, ScreenRect::new(100, 80, 1000, 700));
        let lost = opening_rect(Some((5000, 80, 1000, 700)), &areas, monitor);
        assert_eq!(lost.x + lost.width / 2, 960, "off every display: centred");
    }
}
