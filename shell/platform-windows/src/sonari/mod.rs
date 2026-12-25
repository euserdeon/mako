//! Sonari, Mako's web browser (`mako-sonari.exe`), in the Golden Gate window shared with
//! Settings, Calendar and Activity Monitor, made after Safari: Separate and Compact tab
//! layouts, the Smart Search field with its Top Hit, the Start Page, the sidebar (Bookmarks,
//! Reading List, History), the tab overview, Favorites, pinned tabs, private windows and
//! Safari's settings, pane by pane.
//!
//! - `layout.rs`: the chrome's geometry, in pixels.
//! - `scene.rs`: the chrome drawn on the CPU canvas.
//! - `pages.rs`: the Start Page, the tab overview and the sidebar.
//! - `private_page.rs` and `private_face.rs`: what a private window has in place of the Start
//!   Page, and the face on it.
//! - `start_buttons.rs`: the sidebar's button and the Tab Groups' beside it.
//! - `tab_groups.rs`, `group_side.rs` and `group_marks.rs`: the Tab Groups at work, in the
//!   sidebar, and their icons.
//! - `prefs.rs`: the settings page.
//! - `welcome.rs` and `welcome_ui.rs`: the welcome screen, drawn and at work.
//! - `language.rs`: the language Sonari speaks.
//! - `menus.rs`: the glass menus and what they do.
//! - `input.rs`: mouse, keyboard and the window's events.
//! - `picture.rs`: a picture looked up with Google Lens, or put on the desktop.
//! - `web.rs` and `image.rs`: the pages, on the WebView2 runtime Windows keeps up to date.

mod adder;
mod aloft;
mod app_bar;
mod app_icon;
mod app_identity;
mod app_keys;
mod app_notices;
mod app_prefs;
mod app_sheet;
mod autofill;
mod block_lists;
mod carry;
mod cloak;
mod cursor;
mod desk;
pub(crate) mod dialog;
mod dialogs;
mod engine_wait;
mod errors;
mod extension_buttons;
mod extensions;
#[cfg(test)]
mod fits;
mod find;
mod find_ui;
mod extensions_ui;
mod fade;
mod favicons;
mod favorites;
mod favorites_menu;
mod favorites_page;
mod glass;
mod glide;
pub(crate) mod glass_layer;
mod group_marks;
mod group_side;
mod guard;
mod history_page;
mod mako_look;
mod marks;
mod may_download;
mod media;
mod media_menu;
mod menu_look;
mod monitor;
mod offline;
mod on_ten;
mod download_work;
mod downloads_page;
mod downloads_view;
mod drops_view;
mod image;
mod key_icon;
mod language;
mod left;
mod import;
mod import_icons;
mod in_parts;
mod input;
mod inspector;
mod apps;
mod layout;
pub(crate) mod menu_marks;
mod menus;
mod middle;
mod moving;
mod news;
mod night;
mod opener;
mod page_looks;
mod page_rules;
mod page_style;
mod pages;
mod picture;
mod pane_marks;
mod popups;
mod prefs;
mod prefs_form;
mod prefs_list;
mod prefs_lists;
#[cfg(test)]
mod prefs_page_tests;
mod prefs_place;
mod prefs_places;
mod prefs_press;
mod prefs_sites;
mod prefs_translate;
mod prefs_window;
mod prefs_work;
mod profile_face;
pub(crate) mod profile_marks;
mod profile_picks;
mod profile_sheet;
mod profile_work;
mod privacy_panel;
mod private_face;
mod private_lock;
mod private_page;
mod privacy_sheet;
mod privacy_ui;
mod put_away;
pub(crate) mod reader_marks;
mod reader_ui;
mod responsive;
mod scene;
mod sheets;
mod site_data;
mod signin;
mod space;
mod start_backdrop;
mod start_buttons;
#[cfg(test)]
pub(crate) use image::decode_away as decode_picture;
mod start_slide;
mod soft_edges;
mod start_work;
mod site_panel;
mod site_ui;
mod status;
mod store;
mod suggestions;
mod tab_bar;
mod tab_card;
mod tab_compact;
mod tab_groups;
mod tab_weight;
mod tells;
mod together;
mod toolbar_marks;
#[cfg(test)]
mod toolbar_tests;
mod tooltip;
mod transitions;
mod translate_card;
mod translate_card_ui;
mod translate_packs;
mod translate_ui;
mod translator;
mod update;
mod update_ui;
mod web;
mod web_apps;
mod welcome;
mod welcome_ui;
mod widgets;
mod win_buttons;
mod work;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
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
    NewPage, OpensWith, PermissionKind, SonariSettings, TabLayout, site_key, zoom_step,
};
use shell_core::sonari::suggest::{SuggestionKind, completion, suggest};
use shell_core::sonari::{
    BLANK_URL, DOWNLOADS_URL, HISTORY_URL, OwnPage, START_URL, SETTINGS_URL, SonariPreferences, Tabs,
    display_address, editable_address, own_page,
    encode_query, is_own_page, is_typed_address,
};
use shell_core::{
    Appearance, DockConfig, IconBitmap, Language, MonitorMetrics, ScreenRect, SonariStrings,
    set_active_language,
};
use shell_ports::{FontSourcePort, PortError};
use shell_ui::{AnchorPlacement, RectF};
use windows::Win32::Foundation::HWND;

use crate::app_window::{
    AppWindowConfig, MakoAppWindow, WinModifiers, vk, windows_apps_use_dark_theme,
};
use crate::dpi::{all_monitors_metrics, pointer_monitor_metrics};
use crate::finder_fonts::Win32FontSource;
use crate::pointer_rest::PointerRest;
use crate::settings::dock_config_path;
use crate::system_ui_language;

use self::layout::{Hit, Layout, LayoutInput};
use self::menus::{Action, PendingMenu};
use self::pages::{
    Entry, OverviewGeom, PageHit, SideLine, SideRow, SidebarGeom, SidebarList, Sign, StartLayer, overview_geometry,
    sidebar_geometry,
};
use self::toolbar_marks::Icon;
use self::widgets::{StartData, StartGeom};
use mako_ui::cupertino as cup;
use shell_core::i18n::{counted, fill};
use shell_core::sonari::is_dark_color;
use shell_core::sonari::profiles::FIRST;
use self::prefs::{Pane, PrefHit};
use self::prefs_form::PrefsGeom;
use self::profile_work::own_file;
use self::scene::{Scene, View};
use self::downloads_view::DownloadHit;
use self::glass_layer::{GlassLayer, Rank};
use self::suggestions::{Fetcher, Line, ListGeom};
use self::guard::Blocked;
use shell_core::sonari::downloads::DownloadState;
use self::web::{Note, Web};

const DEFAULT_SIZE: (f32, f32) = (1240.0, 840.0);
const MIN_SIZE: (i32, i32) = (560, 380);
/// The least of an app's: a player or a chat is well in a corner.
const APP_MIN: (i32, i32) = (360, 260);
const PRESENT_ATTEMPTS: u8 = 3;
/// Characters the address field takes.
const ADDRESS_MOST: usize = 8192;
/// The argument that makes a window private.
const PRIVATE_ARG: &str = "--private";
/// How long a notice stays in the address field.
const NOTICE_FOR: Duration = Duration::from_millis(2600);
/// How often the library is written while pages load.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// A tab nobody has looked at for days closes only once nothing went on in it for this long either.
const OLD_RESTS: Duration = Duration::from_secs(5 * 60);

/// `%APPDATA%\MakoShell\sonari.json`: the window, the settings, pinned tabs and the session.
pub fn default_sonari_prefs_path() -> PathBuf {
    data_dir().join("sonari.json")
}

/// How many times a file another program holds is tried again, and how long apart.
const READ_AGAIN: u32 = 10;
const READ_APART: Duration = Duration::from_millis(50);

thread_local! {
    /// Files that are there but were neither read nor copied: the next save moves them aside first.
    static UNREAD: RefCell<HashSet<PathBuf>> = RefCell::default();
}

/// The name a file that could not be read is kept under, beside the new one. It says when the file
/// was last written: no visit in it is later.
fn kept_name(path: &Path) -> PathBuf {
    let written = file_stamp(path).and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    path.with_extension(format!("unreadable-{}.json", written.map_or_else(now_secs, |at| at.as_secs() as i64)))
}

/// Deletes the copies kept of the file at `path`, those last written before `since` aside.
fn forget_kept(path: &Path, since: Option<i64>) {
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem().and_then(|stem| stem.to_str())) else {
        return;
    };
    for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = file.file_name();
        let written = name
            .to_str()
            .and_then(|name| name.strip_prefix(stem)?.strip_prefix(".unreadable-")?.strip_suffix(".json")?.parse::<i64>().ok());
        if written.is_some_and(|at| since.is_none_or(|since| at >= since)) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// What `parse` makes of the file at `path`. One that is there and says nothing to it is kept beside
/// it under another name: what is saved next would take its place, and the favorites with it.
fn read_or_keep<T>(path: &Path, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    let mut again = 0;
    let raw = loop {
        match std::fs::read(path) {
            Ok(raw) => break raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            // An antivirus or a backup has it, mostly for a moment.
            Err(_) if again < READ_AGAIN => {
                again += 1;
                std::thread::sleep(READ_APART);
            }
            Err(_) => {
                UNREAD.with_borrow_mut(|unread| unread.insert(path.to_path_buf()));
                return None;
            }
        }
    };
    let read = std::str::from_utf8(&raw).ok().and_then(parse);
    if read.is_none() && !raw.is_empty() && std::fs::write(kept_name(path), &raw).is_err() {
        UNREAD.with_borrow_mut(|unread| unread.insert(path.to_path_buf()));
    }
    read
}

/// `%APPDATA%\MakoShell\sonari-library.json`: Favorites, the Reading List and History of the first
/// profile.
fn default_library_path() -> PathBuf {
    own_file(FIRST, profile_work::LIBRARY)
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
        import::Browser::OperaGx => t.browser_opera_gx,
        import::Browser::Firefox => t.browser_firefox,
    }
}

/// When `path` was last written.
fn file_stamp(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn write_atomically(path: &Path, text: &str) {
    if UNREAD.with_borrow(|unread| unread.contains(path)) {
        // Still held, it stays, and nothing is written over it.
        if path.exists() && std::fs::rename(path, kept_name(path)).is_err() {
            return;
        }
        UNREAD.with_borrow_mut(|unread| unread.remove(path));
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Whether Sonari is dark with its own theme `choice`, `device` being Mako's.
fn chosen_dark(choice: shell_core::sonari::settings::ThemeChoice, device: bool) -> bool {
    use shell_core::sonari::settings::ThemeChoice;
    match choice {
        ThemeChoice::Device => device,
        ThemeChoice::Light => false,
        ThemeChoice::Dark => true,
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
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
    night::dressed(ThemeTokens::from_appearance(&look, dark))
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

fn opening_rect(
    stored: Option<(i32, i32, i32, i32)>,
    work_areas: &[ScreenRect],
    monitor: MonitorMetrics,
    least: (i32, i32),
) -> ScreenRect {
    if let Some((x, y, width, height)) = stored {
        let reachable = work_areas.iter().any(|area| {
            let across = (x + width).min(area.x + area.width) - x.max(area.x);
            let down = (y + 48).min(area.y + area.height) - y.max(area.y);
            across >= 160 && down >= 24
        });
        if reachable && width >= least.0 && height >= least.1 {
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

/// The least of the settings' window, whose size is its own to choose.
const PREFS_MIN: (i32, i32) = (320, 160);

fn window_config(rect: ScreenRect, dark: bool, glass: bool, title: &str, settings: bool, least: (i32, i32)) -> AppWindowConfig {
    AppWindowConfig {
        class_name: "MakoSonariWindow".to_string(),
        title: title.to_string(),
        initial_rect: rect,
        min_size: least,
        dark_mode: dark,
        enable_glass_backdrop: glass,
        golden_gate_frame: true,
        accept_drops: true,
        auto_capture_on_lbutton: false,
        capabilities: capabilities(settings),
    }
}

/// What the window can be asked for: the settings' is only closed.
fn capabilities(settings: bool) -> WindowCapabilities {
    if settings { WindowCapabilities::DIALOG } else { WindowCapabilities::STANDARD }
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
    /// An empty Tab Group, and the one in front deleted, or the one after or before it shown.
    NewGroup,
    DeleteGroup,
    NextGroup,
    PreviousGroup,
    NextTab,
    PreviousTab,
    /// The tab at this place (Ctrl+1 is the first).
    Tab(usize),
    LastTab,
    Reload,
    /// With nothing of what was kept of the page.
    ReloadAnew,
    /// Shows the page in the Reader, or goes back to it.
    Reader,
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
    /// The Favorites page (Chrome's Ctrl+Shift+O).
    ShowFavorites,
    ToggleStatusBar,
    Overview,
    WebInspector,
    /// The Web Inspector's Console, its list of what the page has, and the element to be clicked.
    Console,
    PageResources,
    PickElement,
    /// A recording of its Timelines, begun or ended.
    RecordTimeline,
    PageSource,
    /// The page as on another screen, or as on this one again.
    Responsive,
    ShowDownloads,
    Find,
    FindNext,
    FindPrevious,
}

const VK_B: u16 = b'B' as u16;
const VK_C: u16 = b'C' as u16;
const VK_D: u16 = b'D' as u16;
const VK_F: u16 = b'F' as u16;
const VK_G: u16 = b'G' as u16;
const VK_H: u16 = b'H' as u16;
const VK_I: u16 = b'I' as u16;
const VK_J: u16 = b'J' as u16;
const VK_L: u16 = b'L' as u16;
const VK_M: u16 = b'M' as u16;
const VK_N: u16 = b'N' as u16;
const VK_O: u16 = b'O' as u16;
const VK_P: u16 = b'P' as u16;
const VK_R: u16 = b'R' as u16;
const VK_S: u16 = b'S' as u16;
const VK_T: u16 = b'T' as u16;
const VK_U: u16 = b'U' as u16;
const VK_W: u16 = b'W' as u16;
const VK_X: u16 = b'X' as u16;
const VK_Y: u16 = b'Y' as u16;
const VK_Z: u16 = b'Z' as u16;
const VK_F4: u16 = 0x73;
const VK_F6: u16 = 0x75;
const VK_F12: u16 = 0x7B;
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
        // Chrome's own on Windows, Safari's being Command and Control's.
        VK_N if alt && shift => Command::NewGroup,
        VK_W if alt && shift => Command::DeleteGroup,
        VK_X if alt && shift => Command::NextGroup,
        VK_Z if alt && shift => Command::PreviousGroup,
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
        vk::F5 if mods.ctrl != shift && !mods.alt => Command::ReloadAnew,
        vk::F5 if !mods.alt => Command::Reload,
        VK_R if ctrl && !shift => Command::Reload,
        VK_R if ctrl && shift => Command::Reader,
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
        VK_O if ctrl && shift => Command::ShowFavorites,
        VK_OEM_2 if ctrl => Command::ToggleStatusBar,
        VK_OEM_5 if ctrl && shift => Command::Overview,
        // As the browsers of Windows have them: Safari's are Command and Option's, and Ctrl with Alt
        // types letters on many keyboards.
        VK_I if ctrl && shift => Command::WebInspector,
        VK_F12 if !mods.ctrl && !mods.alt && !shift => Command::WebInspector,
        VK_J if ctrl && shift => Command::Console,
        VK_C if ctrl && shift => Command::PickElement,
        VK_M if ctrl && shift => Command::Responsive,
        VK_U if ctrl && !shift => Command::PageSource,
        VK_J if ctrl => Command::ShowDownloads,
        _ => return None,
    })
}

/// The keys Sonari keeps while a page has the keyboard. Zoom, print, stop and the page's source
/// stay the page's own: the engine does them the same way. So does the Reader's, with which it
/// loads the page anew, where there is nothing to read ([`reader_ui::claims`]). F11 takes a page out of full screen,
/// which the engine leaves to the app.
///
/// With no Tab Group the keys about one are the page's too, and so are the Web Inspector's until it
/// is turned on in the settings.
fn claims(key: u16, mods: WinModifiers) -> bool {
    let command = command_for(key, mods);
    if matches!(command, Some(Command::WebInspector | Command::Console | Command::PickElement | Command::Responsive)) {
        return inspector::is_on();
    }
    if matches!(command, Some(Command::DeleteGroup | Command::NextGroup | Command::PreviousGroup)) {
        return tab_groups::any();
    }
    leaves_full_screen(key, mods) || !matches!(
        command,
        None | Some(
            Command::ZoomIn
                | Command::ZoomOut
                | Command::ActualSize
                | Command::Print
                | Command::Reader
                | Command::Stop
                | Command::PageSource
        )
    )
}

/// The keys Sonari keeps while the Web Inspector has the keyboard: those about tabs and windows. The
/// others are the inspector's own, even where Sonari has one alike, and so is what goes from one of its
/// tabs to the next.
fn inspector_claims(key: u16, mods: WinModifiers) -> bool {
    match command_for(key, mods) {
        Some(Command::NextTab | Command::PreviousTab) => matches!(key, vk::PAGE_DOWN | vk::PAGE_UP),
        Some(
            Command::NewTab
            | Command::NewWindow
            | Command::NewPrivateWindow
            | Command::CloseTab
            | Command::ReopenTab
            | Command::Tab(_)
            | Command::LastTab
            | Command::WebInspector
            | Command::Responsive,
        ) => true,
        _ => false,
    }
}

/// F11, alone: what takes a page out of full screen besides Esc and its own button.
fn leaves_full_screen(key: u16, mods: WinModifiers) -> bool {
    key == vk::F11 && !mods.ctrl && !mods.alt && !mods.shift
}

/// The tab whose page fills the display once `id` says it went in (`on`) or out of full screen,
/// with `now` the one that does and `front` the tab in front. Only the page in front goes in;
/// only the one that went in takes the window out again.
fn full_screen_after(now: Option<u64>, front: Option<u64>, id: u64, on: bool) -> Option<u64> {
    match now {
        _ if on && front == Some(id) => Some(id),
        Some(page) if !on && page == id => None,
        _ => now,
    }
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
    /// Only what the Start Page's widgets show changed, or the face of a private window's page.
    Widgets,
    /// The whole window, whose parts moved as a bar slides; what they show is the same.
    Slide,
    /// The whole window, with Sonari's own surfaces as they were laid out (a hover changed).
    Redraw,
    /// The whole window, laid out again.
    Full,
}

impl Damage {
    fn mark(&mut self, next: Self) {
        *self = match (*self, next) {
            (Self::Full, _) | (_, Self::Full) => Self::Full,
            // What moved is laid out again, and what it shows changed too.
            (Self::Slide, Self::Redraw) | (Self::Redraw, Self::Slide) => Self::Full,
            (Self::Slide, _) | (_, Self::Slide) => Self::Slide,
            (Self::Redraw, _) | (_, Self::Redraw) => Self::Redraw,
            // Two places apart: the whole window.
            (Self::Chrome, Self::Widgets) | (Self::Widgets, Self::Chrome) => Self::Redraw,
            (Self::Chrome, _) | (_, Self::Chrome) => Self::Chrome,
            (Self::Widgets, _) | (_, Self::Widgets) => Self::Widgets,
            _ => Self::Clean,
        };
    }
}

/// How far the engine's page in front is from giving its place to one of Sonari's own. Hidden
/// before that one is on screen, the window would be seen empty meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leaving {
    No,
    /// What replaces it is not drawn yet.
    Asked,
    /// Out of the window's picture, which is on its way to the screen: the engine still shows it.
    Covered,
}

/// What the area under the chrome shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    Web,
    Start,
    /// What a private window has in place of the Start Page.
    Private,
    Settings,
    Downloads,
    History,
    Favorites,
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
    favorites: Option<favorites_page::PageGeom>,
    start: Option<(StartData, StartGeom)>,
    private: Option<private_page::Geom>,
    overview: Option<OverviewGeom>,
    sidebar: Option<(SidebarGeom, Vec<SideLine>)>,
    prefs: Option<(Rc<prefs_lists::Page>, PrefsGeom)>,
    error: Option<errors::ErrorGeom>,
    ready: bool,
}

/// A tab held by the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TabDrag {
    index: usize,
    /// The place it was taken from.
    home: usize,
    start_x: f32,
    dx: f32,
    moved: bool,
    /// Where the pointer took it, from its left edge; where the pointer is now (its height too).
    grab: f32,
    x: f32,
    start_y: f32,
    y: f32,
}

impl TabDrag {
    fn new(index: usize, x: f32, y: f32, tab_x: f32) -> Self {
        Self {
            index,
            home: index,
            start_x: x,
            dx: 0.0,
            moved: false,
            grab: x - tab_x,
            x,
            start_y: y,
            y,
        }
    }
}

/// Whether Escape is down, or was pressed since this was last asked.
fn escape_pressed() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
    // SAFETY: Reads the keyboard.
    unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) != 0 }
}

/// The slot a held tab drawn from `left` to `right` takes in the row: it passes another tab, as
/// on the Mac, when its leading edge goes past that tab's middle (by a little, so it does not swing
/// back and forth there).
fn drag_slot(rest: &[RectF], held: usize, left: f32, right: f32) -> usize {
    let margin = (right - left) * 0.08;
    let ahead = rest.iter().enumerate().filter(|&(n, r)| n > held && right > r.center_x() + margin).count();
    let behind = rest.iter().enumerate().filter(|&(n, r)| n < held && left < r.center_x() - margin).count();
    held + ahead - behind
}

/// The most favorites measured for the bar.
const MOST_IN_BAR: usize = 150;
/// How long the reload arrow takes to turn once, in seconds.
const RELOAD_TURN: f32 = 0.55;

/// The popovers that have a pill under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PillOwner {
    Downloads,
    Favorites,
}

struct SonariApp {
    /// What it has together with the other windows of this Sonari.
    shared: Rc<together::Shared>,
    /// The Tab Groups, as this window shows them.
    groups: tab_groups::State,
    /// Ends with the window, and with it the thread that wakes it.
    _alive: std::sync::Arc<()>,
    /// Mako's own look as it changes.
    look: mako_look::MakoLook,
    prefs_path: PathBuf,
    prefs: SonariPreferences,
    /// The settings as every window has them, and the pinned tabs this one last wrote.
    settings_known: SonariSettings,
    pins_known: Vec<String>,
    /// Its tabs went to another window: it closes with nothing of its own to come back to.
    moved_out: bool,
    /// A page said how big this window is: the next ones are not to be as big.
    passing: bool,
    /// The profile its pages are of; empty for the first, and for a private window.
    profile: String,
    /// The Tab Groups of that profile.
    group_list: Rc<tab_groups::Store>,
    /// The first profile's Favorites, shown here in the place of its own.
    borrowed: Option<profile_work::Borrowed>,
    library_path: PathBuf,
    library: Library,
    library_dirty: bool,
    last_save: Instant,
    /// When the library file was last read or written by this window.
    library_seen: Option<SystemTime>,
    last_favorite: Instant,
    /// A favorite with the button down on it, dragged once it moves.
    fav_held: Option<favorites::Held>,
    /// What is dragged into the window, and out of it.
    carry: carry::Carry,
    /// The Favorites popover, and where its parts are.
    fav_menu: Option<favorites_menu::FavMenu>,
    fav_menu_geom: Option<favorites_menu::Geom>,
    fav_page: favorites_page::FavPage,
    /// What was last deleted from the Favorites, to bring it back.
    fav_removed: Option<shell_core::sonari::library::Removed>,
    /// The folders open in the sidebar's list.
    fav_open: std::collections::HashSet<u64>,
    /// When the star began its pop (a favorite was added by the keyboard).
    star_at: Option<Instant>,
    /// The file the Favorites go to, asked for and chosen.
    pending_export: bool,
    export_chosen: dialogs::Reply<Option<String>>,
    /// The sites whose kept icons were looked for on disk.
    icons_sought: std::collections::HashSet<String>,
    appearance: Appearance,
    lang: Language,
    os_dark: bool,
    host_dark: bool,
    /// Whether it was the darker look, as last put on.
    host_deeper: bool,
    active: bool,
    minimized: bool,
    maximized: bool,
    closing: bool,
    present_failures: u8,
    /// The window's `renewals` that what is drawn on the layers over it is of.
    renewals: u32,
    width: u32,
    height: u32,
    scale: f32,
    frame: Vec<u32>,
    damage: Damage,
    scene: Scene,
    layout: Layout,
    tabs: Tabs,
    /// Which of the windows this Sonari opened it is.
    number: u64,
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
    /// The tab whose page fills the display (a video in full screen), the window with it.
    full_screen: Option<u64>,
    last_tick: Option<Instant>,
    glide: glide::Glide,
    icons: HashMap<u64, IconBitmap>,
    site_icons: HashMap<String, IconBitmap>,
    /// Counts the icons put there.
    icons_seen: u64,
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
    /// The Start Page being arranged, the widgets copied from it, and the one a file is asked for.
    editing: Option<widgets::editing::Editing>,
    copied_widgets: Vec<shell_core::sonari::start::Widget>,
    picking: Option<shell_core::sonari::start::WidgetId>,
    /// What is being written on a widget of it.
    writing: Option<widgets::writing::Writing>,
    /// This window is of an app made of a site, and what it knows of it.
    web_app: Option<Box<web_apps::Here>>,
    /// This window is the settings', and what it has for that.
    prefs_window: Option<prefs_window::PrefsWindow>,
    prefs_scroll: f32,
    prefs_side_scroll: f32,
    /// Where the settings are, and what is being done in their lists.
    prefs_nav: prefs_work::PrefsNav,
    /// The setting being written, and its field.
    pref_field: Option<(prefs::Key, TextField)>,
    drag: Option<TabDrag>,
    /// The other window the held tab is over, and the place it would take there.
    over: Option<(HWND, Option<usize>)>,
    /// The held tab out of the window.
    aloft: Option<aloft::Aloft>,
    pending_menu: Option<PendingMenu>,
    chosen: Rc<Cell<Option<Option<Action>>>>,
    /// Whether the window is left, or gave the front to its menu.
    front: put_away::Front,
    notice: Option<(&'static str, Instant)>,
    favorite_widths: Vec<f32>,
    /// The suggestions under the Smart Search field, and what draws them above the page.
    fetcher: Fetcher,
    engine_lines: Vec<String>,
    lines: Vec<Line>,
    selected: Option<usize>,
    /// The mouse chose the line that is.
    pointed: bool,
    /// Whether the mouse has a say in the lists the keyboard chooses from too.
    pointer_rest: PointerRest,
    top_layer: Option<GlassLayer>,
    /// The balloon of the settings, over it.
    picks: profile_picks::Picks,
    /// AutoFill's list under a page's field, and the question after a password was sent.
    forms: autofill::Forms,
    /// Sign-in with an account a site's identity provider knows (FedCM), drawn by Sonari.
    identity: signin::Identity,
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
    /// When each tab last came to the front.
    last_front: HashMap<u64, Instant>,
    /// Since when the tabs in the back rest (Memory Saver puts them to sleep).
    rest: work::Rest,
    /// The tab that was in front when one last came there, and when old ones were last looked for.
    looked_at: Option<u64>,
    lock: private_lock::Lock,
    /// The Top Hit that rests, to be loaded before it is chosen, and since when.
    top_rests: Option<(String, Instant)>,
    old_looked: Option<Instant>,
    /// The tabs as drops, as the layout last placed them (Drops).
    drop_list: Vec<shell_core::sonari::drops::Drop>,
    /// The drops' swell: how far up it is (0 to 1, on a spring) and where the pointer is.
    drop_lens: tidal_glass::math::Spring1D,
    drop_lens_x: f32,

    /// The program of the app a site wants to open, by the link asking.
    app_icon: Option<(String, String)>,
    /// The key over the question about a password, at the size last drawn.
    key_icon: Option<IconBitmap>,
    /// Where the tabs rest (before gliding there), for where a held tab goes.
    tab_rest: Vec<RectF>,
    /// What moves on Separate's tab bar.
    bar: tab_bar::TabBar,

    /// A tab pulled off the row floats over the page in its own layer.
    ghost_layer: Option<GlassLayer>,
    /// What is round an extension's popup.
    popup_layer: Option<GlassLayer>,
    ghost_pixels: Vec<u32>,
    ghost_shown: bool,
    /// The card of the drop under the pointer, its own layer above the page, where it is, and
    /// whether it must be drawn again.
    card: Option<drops_view::Card>,
    card_layer: Option<GlassLayer>,
    card_geom: Option<drops_view::CardGeom>,
    card_pixels: Vec<u32>,
    card_dirty: bool,
    /// The tab whose page was in front last (its picture is taken as it goes to the back).
    last_shown: Option<u64>,
    /// Tabs with no page in the engine: restored and not looked at yet, or put to sleep by
    /// Memory Saver. Each gets its page again when it comes to the front.
    asleep: std::collections::HashSet<u64>,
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
    picked: dialogs::Reply<Picked>,
    /// The extensions' buttons in the toolbar, and their icons in the settings.
    ext_buttons: extension_buttons::ExtButtons,
    ext_icons: HashMap<String, IconBitmap>,
    /// An extension was changed here: once the engine tells them, the other windows ask too.
    extensions_changed: bool,
    /// The site panel, where its parts are, and what each tab's page asked for.
    site_panel: Option<site_panel::SitePanel>,
    site_geom: Option<site_panel::Geom>,
    /// The Privacy Report: what it counted, its popover and its sheet.
    privacy: privacy_ui::Privacy,
    reader: reader_ui::Reader,
    translation: translate_ui::Translation,
    /// The "+" in the address field.
    adder: adder::Adder,
    welcome: welcome_ui::Welcome,
    asked: HashMap<u64, Vec<shell_core::sonari::settings::PermissionKind>>,
    /// What each page was told this time, when it is not remembered (a private window).
    told: HashMap<u64, Vec<(shell_core::sonari::settings::PermissionKind, shell_core::sonari::settings::Permission)>>,
    /// Find on Page: its search, where its parts are, and the layer it is drawn in.
    find: Option<find::FindBar>,
    find_geom: Option<find::Geom>,
    find_layer: Option<GlassLayer>,
    find_pixels: Vec<u32>,
    /// The keyboard is in the search field.
    find_focused: bool,
    responsive: responsive::Responsive,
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
    /// Meanwhile this thread goes before a page's own: one at work takes every processor, and a
    /// frame of the slide would wait for its turn.
    ahead: Option<crate::glass_menu::ThreadPriorityGuard>,
    /// The tabs whose page failed to load, and why, until another page comes there.
    errors: HashMap<u64, errors::Failed>,
    /// The tabs that show a copy of an article in the place of its page.
    copies_shown: HashMap<u64, offline::Shown>,
    /// The Reading List or what is kept of it changed: the copies follow.
    articles_due: bool,
    /// The page's context menu on screen, waiting for its choice.
    page_menu: Option<u64>,
    /// What the pages were asked about their films, for a menu that waits.
    asked_media: media_menu::Asked,
    /// The page whose `<select>` list is open in Sonari's menu.
    select_menu: Option<u64>,
    /// What the Web Inspectors asked of the window.
    inspector: inspector::app::Asked,
    /// Where the mouse last was over the page, for its context menu.
    page_pointer: (f32, f32),
    /// Questions pages are asking, the oldest first.
    sheets: VecDeque<dialog::Sheet>,
    /// Where the parts of the sheet on screen are.
    sheet_geom: Option<dialog::Geom>,
    pending_folder: bool,
    folder_chosen: dialogs::Reply<Option<String>>,
    /// The other browsers found on this PC, in the order Settings lists them.
    browsers: Vec<import::Found>,
    importer: import::Importer,
    /// The file to ask for, and the one chosen.
    pending_import: Option<import::File>,
    import_chosen: dialogs::Reply<Option<(import::File, String)>>,
    /// The desktop wallpaper, and the Start Page's background made from it.
    wallpaper: crate::app_kit::wallpaper::WallpaperProbe,
    start_backdrop: Option<(start_backdrop::BackdropKey, start_backdrop::Backdrop)>,
    backdrops: start_backdrop::Maker,
    /// The one asked for and not there yet.
    start_wanted: Option<start_backdrop::BackdropKey>,
    /// What the widgets show besides the page's own data, and whether some of it changed.
    live: widgets::live::Live,
    widgets_due: bool,
    /// The Start Page's pages were changed here since they were last written, and what the
    /// preferences' file was then, with its pages: another window of Sonari's writes it too.
    pages_dirty: bool,
    pages_seen: shell_core::sonari::start::StartPages,
    /// What was done to the pages, to be undone.
    page_steps: shell_core::sonari::start::layout::Steps<shell_core::sonari::start::StartPages>,
    prefs_seen: Option<SystemTime>,
    /// Counts the backgrounds put in place.
    start_pictures: u64,
    /// What is behind each of its widgets, for the words on it.
    start_inks: HashMap<shell_core::sonari::start::WidgetId, widgets::draw::Under>,
    /// The Start Page's middle as last drawn, only moved and lit until what it shows changes.
    start_shot: Option<start_slide::StartShot>,
    /// What it shows may have changed while another page is in front: it is looked at when all is
    /// still.
    start_due: bool,
    /// The face on a private window's page.
    private_page: private_page::Host,
    /// The page in front giving its place to one of Sonari's own.
    leaving: Leaving,
    /// The keyboard comes to the window once that is done (taking it from the engine can take
    /// longer than a frame has).
    keyboard_due: bool,
    /// NASA's picture of the day, and the one kept.
    space: space::Space,
    space_picture: Option<space::Picture>,
    /// What Sonari takes of the computer, while the Start Page shows it.
    monitor: monitor::Monitor,
    monitor_stats: Option<monitor::Stats>,
    /// What the tabs take of the memory, for the card under one.
    weights: tab_weight::Weights,
    /// Frames presented since the last measure, since when, and so how many a second.
    frames_drawn: u32,
    frames_since: Instant,
    frame_rate: f32,
    /// What the Start Page's picture was made from: its background, its picture, soft or not.
    start_seen: Option<(shell_core::sonari::settings::StartBackground, String, bool)>,
    /// The Downloads page's search and scroll.
    downloads_search: TextField,
    downloads_search_focused: bool,
    downloads_scroll: f32,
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
    file_icons: opener::FileIcons,
    /// The Downloads popover, and which engine download each line is.
    downloads_open: bool,
    /// The pages nobody sees that ask for a file again, and its number in the list.
    retries: HashMap<u64, u64>,
    /// Where the files go whose sites stopped giving them in parts and were asked anew for once.
    fresh_tried: HashSet<String>,
    /// The window closes though files are still coming.
    leaves_anyway: bool,
    /// Who sent a tab to an address it has not shown yet.
    senders: HashMap<u64, may_download::Sender>,
    /// What the page's menu on screen saves, by the engine's number for the command.
    savable: Vec<(i32, String)>,
    /// The file chosen to be saved from a page, by its tab: it is not asked about.
    saving: Option<(u64, String)>,
    /// The tabs a page opened for a file alone.
    empty_tabs: HashSet<u64>,
    /// The sites let download in this private window, which leaves nothing said of them.
    private_downloads: HashSet<String>,
    /// The site whose files were refused last, and when.
    refused: Option<(String, Instant)>,
    /// Sonari's own program, for its icon on what it asks.
    own_icon: Option<String>,
    /// Up to where this window knows of newer versions ([`update::Updater::look`]).
    update_seen: u64,
    download_keys: HashMap<u64, u64>,
    download_hover: Option<DownloadHit>,
    /// The popover shown above the page (the suggestions or Downloads), for the mouse.
    popover_panel: Option<RectF>,
    tips: tooltip::Tooltips,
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
        self.private || chosen_dark(self.prefs.settings.theme, self.appearance.interface.dark(self.os_dark))
    }

    fn surface(&self) -> Surface {
        if self.is_settings() {
            return Surface::Settings;
        }
        if self.is_locked() {
            return Surface::Private;
        }
        if self.overview {
            return Surface::Overview;
        }
        match self.tabs.active().and_then(|t| own_page(&t.url)) {
            Some(OwnPage::NewTab) if self.private => Surface::Private,
            Some(OwnPage::NewTab) => Surface::Start,
            // A tab kept from when the settings had one: a Start Page as soon as it is shown.
            Some(OwnPage::Settings(_)) if self.private => Surface::Private,
            Some(OwnPage::Settings(_)) => Surface::Start,
            Some(OwnPage::Downloads) => Surface::Downloads,
            Some(OwnPage::History) => Surface::History,
            Some(OwnPage::Favorites(_)) => Surface::Favorites,
            None if self.tabs.active_id().is_some_and(|id| self.errors.contains_key(&id)) => Surface::Error,
            None => Surface::Web,
        }
    }

    /// The failure of the page in front.
    fn front_error(&self) -> Option<&errors::Failed> {
        self.errors.get(&self.tabs.active_id()?).filter(|_| self.surface() == Surface::Error)
    }

    /// What stands over the engine's page in tab `id` is `failed`, or nothing.
    fn set_failed(&mut self, id: u64, failed: Option<errors::Failed>) {
        let changed = match failed {
            Some(failed) => self.errors.insert(id, failed.clone()) != Some(failed),
            None => self.errors.remove(&id).is_some(),
        };
        if changed && self.tabs.active_id() == Some(id) {
            self.sync_front();
            self.damage.mark(Damage::Full);
        }
    }

    /// The address of tab `id`, when what it shows is the engine's and not a page of Sonari's own.
    fn engine_url(&self, id: u64) -> Option<String> {
        self.tabs.get(id).map(|tab| tab.url.clone()).filter(|url| !is_own_page(url))
    }

    /// A load ended in tab `id`: the page, or why it did not come.
    fn load_ended(&mut self, id: u64, ok: bool, status: i32, http: i32) {
        let Some(url) = self.engine_url(id) else {
            return self.set_failed(id, None);
        };
        let covered = self.errors.get(&id).is_some_and(|failed| !failed.told);
        match errors::Ended::of(ok, status, http, &url, covered) {
            errors::Ended::Shown => self.set_failed(id, None),
            errors::Ended::Failed(why) => {
                self.set_failed(id, Some(errors::Failed::of(&url, Some(why))));
                self.web.clear_failed(id);
            }
            errors::Ended::AsItWas => {}
        }
    }

    /// What one of Sonari's own pages is called, for its tab.
    fn own_title(&self, url: &str) -> Option<String> {
        let t = self.strings();
        match own_page(url)? {
            OwnPage::NewTab => None,
            OwnPage::Settings(_) => Some(t.page_settings.to_string()),
            OwnPage::Downloads => Some(t.downloads_title.to_string()),
            OwnPage::History => Some(t.history_title.to_string()),
            OwnPage::Favorites(folder) => {
                let folder = folder.and_then(|id| id.parse().ok()).and_then(|id| self.library.favorite(id));
                Some(folder.map_or_else(|| t.page_favorites.to_string(), |b| b.label()))
            }
        }
    }

    /// Gives tab `id` the name of the own page it shows. The page it showed before, when that was
    /// one of Sonari's own, leaves none behind.
    fn name_own_page(&mut self, id: u64, before: Option<&str>) {
        let Some(url) = self.tabs.get(id).map(|t| t.url.clone()) else {
            return;
        };
        let title = self.own_title(&url);
        if (title.is_some() || is_own_page(&url) || before.is_some_and(is_own_page))
            && let Some(tab) = self.tabs.get_mut(id)
        {
            tab.title = title.unwrap_or_default();
        }
    }

    fn relayout(&mut self) {
        self.measure_start_name();
        self.drop_list = shell_core::sonari::drops::drops(self.tabs.all());
        let size = (Typography::FOOTNOTE * self.scale).round();
        // More than any bar holds: the rest are under its "»" whatever their widths are.
        let shown: Vec<(String, bool)> = self.library.favorites.iter().take(MOST_IN_BAR).map(|b| (b.label(), b.is_folder())).collect();
        self.favorite_widths = shown
            .iter()
            .map(|(title, folder)| {
                let mark = if *folder { 24.0 } else { 18.0 };
                self.scene.text.measure_width(title, FontFace::Regular, size) + mark * self.scale
            })
            .collect();
        let animate = std::mem::take(&mut self.animate_next) && !self.reduced_motion() && self.layout.scale > 0.0;
        let before = self.layout.page;
        let target = self.layout_input(None).settled();
        self.transitions.aim(target, animate);
        let end = self.computed(None).page;
        self.lay_out(animate);
        self.hold = self.transitions.moving().then(|| {
            let (w, h) = self.hold.unwrap_or((0, 0));
            (
                w.max(before.width as i32).max(end.width as i32),
                h.max(before.height as i32).max(end.height as i32),
            )
        });
        if self.hold.is_some() {
            self.ahead.get_or_insert_with(crate::glass_menu::ThreadPriorityGuard::boost_above_normal);
        }
        self.place_page();
        self.sync_front();
        self.damage.mark(Damage::Full);
        self.list_dirty = true;
    }

    fn layout_input(&self, slide: Option<transitions::Slide>) -> LayoutInput<'_> {
        let settings = &self.prefs.settings;
        let app = self.is_app();
        // While the bar slides away it still shows its favorites.
        let bar = !app && (settings.favorites_bar || slide.is_some_and(|s| s.favorites > 0.0));
        LayoutInput {
            width: self.width,
            height: self.height,
            scale: self.scale,
            mode: if settings.tab_layout == TabLayout::Vertical && !self.tabs_aside() { TabLayout::Separate } else { settings.tab_layout },
            tabs: self.tabs.len(),
            pinned: self.tabs.pinned_count(),
            active: self.tabs.active_index(),
            favorites: bar.then_some(self.favorite_widths.as_slice()),
            sidebar: settings.sidebar && !app,
            full_screen: self.full_screen.is_some() || self.is_bare(),
            close_right: settings.close_at_end,
            downloads: !self.library.downloads.is_empty(),
            extensions: self.ext_buttons.count(),
            home: settings.show_home_button,
            favorites_button: settings.favorites_button,
            privacy_button: settings.privacy_button,
            buttons: settings.window_buttons,
            slide,
            drops: if settings.tab_layout == TabLayout::Drops { &self.drop_list } else { &[] },
        }
    }

    /// Whether the sidebar has the tabs in Vertical: it is open, and so are the lines of the set in
    /// front. Elsewhere they are in their row: they are never out of sight.
    fn tabs_aside(&self) -> bool {
        self.prefs.settings.tab_layout == TabLayout::Vertical && self.prefs.settings.sidebar && self.groups.open.contains(&self.tabs.group())
    }

    /// Where everything is, for this kind of window.
    fn computed(&self, slide: Option<transitions::Slide>) -> Layout {
        match &self.web_app {
            Some(here) => Layout::of_app(self.layout_input(None), here.app.hides_bar),
            None => Layout::compute_with(self.layout_input(slide), self.beside()),
        }
    }

    /// Lays the chrome out where the sliding parts are now, the tabs gliding there.
    fn lay_out(&mut self, animate: bool) {
        self.drop_list = shell_core::sonari::drops::drops(self.tabs.all());
        let slide = self.transitions.slide();
        let mut layout = self.computed(Some(slide));
        self.tab_rest = layout.tabs.clone();
        let ids: Vec<u64> = self.tabs.all().iter().map(|t| t.id).collect();
        self.transitions.keep_tabs(&ids);
        if let Some(strip) = layout.tab_strip
            && layout.mode == TabLayout::Drops
        {
            // Each drop glides by the tab it stands for: a drop that comes to the front swells
            // into the pill where it was.
            let mut drops = std::mem::take(&mut layout.drops);
            for d in &mut drops {
                if let Some(&id) = ids.get(d.tab) {
                    let (x, width) = self.transitions.tab(id, d.rect.x - strip.x, d.rect.width, animate);
                    d.rect.x = strip.x + x;
                    d.rect.width = width;
                }
                for &t in &self.drop_list[d.index].tabs {
                    if let Some(rect) = layout.tabs.get_mut(t) {
                        *rect = d.rect;
                    }
                }
            }
            layout.drops = drops;
        }
        if layout.app.is_some() {
            self.bar.cards.hide();
        } else if layout.mode != TabLayout::Drops {
            self.lay_bar(&mut layout, &ids, animate);
        } else {
            self.bar.cards.hide();
        }
        if self.is_settings() {
            layout.lights = self.prefs_lights();
        } else if self.is_locked() {
            // Where they always are.
            layout.lights = Layout::compute_with(LayoutInput { full_screen: false, ..self.layout_input(None) }, self.beside()).lights;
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
        self.web.set_bounds(bounds, self.scale, !self.minimized && !self.is_unseen(), self.hold.is_some());
        self.forms.dirty = true;
        self.identity.dirty = true;
    }

    fn reduced_motion(&self) -> bool {
        self.appearance.reduce_motion || self.prefs.settings.reduce_motion || crate::app_kit::input::system_prefers_reduced_motion()
    }

    /// A page fills the display only while it is in front: another tab, one closed, or one of
    /// Sonari's own pages coming forward takes it out of full screen, and the window back.
    pub(super) fn keep_full_screen(&mut self, window: &mut MakoAppWindow) {
        let Some(id) = self.full_screen else {
            return;
        };
        let front = (self.surface() == Surface::Web)
            .then(|| self.tabs.active_id())
            .flatten();
        if front != Some(id) {
            self.full_screen = None;
            self.web.exit_full_screen(id);
            window.set_full_screen(false);
            self.relayout();
        }
    }

    /// The engine's page in front when the tab in front shows one, else none.
    fn sync_front(&mut self) {
        let front = (self.surface() == Surface::Web)
            .then(|| self.tabs.active_id())
            .flatten();
        if let Some(id) = front {
            self.wake_tab(id);
        }
        // The page going to the back leaves its picture, for its drop's card.
        if self.last_shown != front {
            if let Some(gone) = self.last_shown {
                self.card_picture(gone);
            }
            self.last_shown = front;
        }
        // One of Sonari's own pages is drawn first: `leave_page` takes the engine's away after it.
        if front.is_some() || !self.web.shows_page() {
            self.leaving = Leaving::No;
            self.keyboard_due = false;
            self.web.bring_to_front(front);
        } else if self.leaving == Leaving::No {
            self.leaving = Leaving::Asked;
        }
        // AutoFill's and sign-in's panels belong to the page in front.
        self.forms.dirty = true;
        self.identity.dirty = true;
        self.refresh_offers();
    }

    /// A page wants to open an app with the link `uri`: Sonari asks in its own sheet (the app's
    /// icon and name as Windows has them), or opens it at once for a site let do so.
    fn open_app_asked(&mut self, window: &mut MakoAppWindow, tab: u64, uri: String, origin: String) {
        let Some(scheme) = apps::scheme_of(&uri) else {
            return;
        };
        let site = if origin.is_empty() || origin.eq_ignore_ascii_case("null") {
            self.tabs.get(tab).map(|t| t.url.clone()).unwrap_or_default()
        } else {
            origin
        };
        if !self.private && self.settings().opens_app(&site, &scheme) {
            opener::open(&uri);
            return;
        }
        // A site asking again while it is asked already: one question.
        if self.sheets.iter().any(|s| s.ask.tab == tab && s.ask.url == uri) {
            return;
        }
        let app = apps::name(&scheme).unwrap_or_else(|| scheme.clone());
        let side = (48.0 * self.scale).round() as u32;
        self.app_icon = apps::program(&scheme).map(|exe| (uri.clone(), exe.to_string_lossy().into_owned()));
        self.file_icons.ask(self.app_icon.iter().map(|(_, exe)| exe.clone()), side);
        let shown = site_key(&site).unwrap_or_else(|| site.clone());
        self.ask(
            window,
            dialog::Ask {
                request: 0,
                tab,
                url: uri,
                origin: shown,
                kind: dialog::AskKind::OpenApp { app, site },
                message: String::new(),
            },
        );
    }

    /// Loads tab `id` again; a tab whose page is gone (asleep, or lost with its process) gets a
    /// new one at its address, so Reload always brings a page back.
    pub(super) fn reload_tab(&mut self, id: u64) {
        if self.ask_page_again(id) {
            return;
        }
        if self.web.has_page(id) {
            self.web.reload(id);
            return;
        }
        self.asleep.insert(id);
        self.wake_tab(id);
    }

    /// The engine's own process ended: a new one starts, the tab in front loads in it, and the
    /// others when they are looked at.
    fn engine_lost(&mut self) {
        self.reader.engine_lost();
        self.translation.engine_lost();
        self.tips.lose_engine();
        self.web.engine_lost();
        self.files_lost();
        self.all_asleep();
        self.sync_front();
        self.damage.mark(Damage::Full);
    }

    /// The swell of the drops follows the pointer while it is over the island (`None`: it left).
    fn lens_at(&mut self, at: Option<(f32, f32)>) {
        if self.layout.mode != TabLayout::Drops {
            return;
        }
        let s = self.scale;
        let over = at.filter(|&(x, y)| {
            self.drag.is_none_or(|d| !d.moved)
                && self.layout.island.is_some_and(|r| mako_ui::geom::inflate(r, 4.0 * s).contains(x, y))
        });
        let target = if over.is_some() && !self.reduced_motion() { 1.0 } else { 0.0 };
        let moved = over.is_some_and(|(x, _)| (x - self.drop_lens_x).abs() > 0.25);
        if let Some((x, _)) = over {
            self.drop_lens_x = x;
        }
        if (self.drop_lens.target - target).abs() > f32::EPSILON || (moved && self.drop_lens.value > 0.001) {
            self.drop_lens.set_target(target);
            self.mark_chrome();
        }
    }

    /// The tabs of the drop that tab `id` stands for, in order.
    fn card_tabs(&self, id: u64) -> Vec<u64> {
        let Some(n) = self.tabs.index_of(id) else {
            return Vec::new();
        };
        self.drop_list
            .iter()
            .find(|d| d.holds(n))
            .map(|d| d.tabs.iter().filter_map(|&k| self.tabs.all().get(k).map(|t| t.id)).collect())
            .unwrap_or_default()
    }

    /// The pointer moved, `hit` under it: the card follows. On a drop it waits (or, open, moves
    /// to that drop at once); on the open card its row lights; between the drop and its card it
    /// stays; anywhere else it goes.
    fn card_hover(&mut self, x: f32, y: f32, hit: Option<Hit>) {
        if self.on_bar() {
            self.bar_hover(x, y, hit);
            return;
        }
        // A row held (being taken out of its stack) keeps the card until it is let go.
        if self.layout.mode != TabLayout::Drops || self.drag.is_some() || self.card.is_some_and(|c| c.pressed.is_some()) {
            return;
        }
        if let (Some(card), Some(geom)) = (self.card.as_mut(), self.card_geom.as_ref())
            && card.open
            && geom.panel.contains(x, y)
        {
            let row = geom.rows.iter().position(|r| r.contains(x, y));
            if row != card.hover {
                card.hover = row;
                self.card_dirty = true;
            }
            return;
        }
        let over = match hit {
            Some(Hit::Tab(n)) => self.layout.drop_for(n).filter(|d| !d.pill).and_then(|_| self.tabs.all().get(n)).map(|t| t.id),
            _ => None,
        };
        match (over, self.card.as_mut()) {
            (Some(id), Some(card)) if card.tab == id => {}
            (Some(id), Some(card)) if card.open => {
                card.tab = id;
                card.hover = None;
                self.card_dirty = true;
                self.card_picture(id);
            }
            (Some(id), _) => self.card = Some(drops_view::Card::new(id)),
            (None, Some(card)) if card.open => {
                // On the way down from the drop to its card.
                let keep = self.card_geom.as_ref().is_some_and(|g| {
                    let top = self.layout.island.map_or(g.panel.y, |i| i.y);
                    RectF::new(g.panel.x, top, g.panel.width, g.panel.bottom() - top).contains(x, y)
                });
                if !keep {
                    self.close_card();
                }
            }
            (None, Some(_)) => self.close_card(),
            (None, None) => {}
        }
    }

    pub(super) fn close_card(&mut self) {
        self.bar.cards.hide();
        if self.card.take().is_some() {
            self.card_dirty = true;
        }
    }

    /// Asks for a fresh picture of tab `id`'s page, when it has one in the engine, and for what the
    /// tabs take.
    fn card_picture(&mut self, id: u64) {
        self.weigh_tabs(true);
        if self.web.has_made_page(id) && self.tabs.get(id).is_some_and(|t| !is_own_page(&t.url)) {
            self.web.capture(id);
        }
    }

    /// Draws the card into its layer, or hides it.
    fn show_card(&mut self) {
        if !std::mem::take(&mut self.card_dirty) {
            return;
        }
        let card = self.card.filter(|c| c.open && c.still_there(&self.tabs));
        let geom = card.and_then(|card| {
            let n = self.tabs.index_of(card.tab)?;
            let drop = self.layout.drop_for(n)?.rect;
            let ids = self.card_tabs(card.tab);
            let picture = ids.len() == 1 && self.previews.contains_key(&card.tab);
            let below = self.layout.tab_strip.map_or(drop.bottom(), |r| r.bottom());
            Some((drops_view::card_geometry(drop, below, self.layout.width, self.scale, ids.len().max(1), picture), ids, card))
        });
        let Some((geom, ids, card)) = geom else {
            self.card_geom = None;
            if let Some(layer) = self.card_layer.as_mut() {
                layer.hide();
            }
            return;
        };
        let (w, h) = (geom.canvas.width.max(1.0) as usize, geom.canvas.height.max(1.0) as usize);
        self.card_pixels.resize(w * h, 0);
        let dark = self.dark();
        let palette = self.tokens_on(self.card_layer.as_ref());
        let tabs: Vec<&shell_core::sonari::Tab> = ids.iter().filter_map(|id| self.tabs.get(*id)).collect();
        let weights: Vec<Option<String>> = ids.iter().map(|&id| self.weights.said(id, sonari_strings_in(self.lang))).collect();
        self.scene.draw_card(
            &mut self.card_pixels,
            &geom,
            &tabs,
            &self.previews,
            &self.icons,
            &self.asleep,
            &weights,
            card.hover,
            sonari_strings_in(self.lang),
            &palette,
            dark,
            self.scale,
        );
        let glass = glass::panel_glass(geom.panel, geom.canvas, menu_look::radii(self.scale).0);
        if let Some(layer) = self.card_layer.as_mut() {
            let _ = layer.show_panel(geom.canvas.x as i32, geom.canvas.y as i32, w as u32, h as u32, &self.card_pixels, Some(glass));
        }
        self.card_geom = Some(geom);
    }

    /// A press on the open card: kept for its release. True when it was on it.
    pub(super) fn card_press(&mut self, x: f32, y: f32) -> bool {
        let on = self.card.is_some_and(|c| c.open) && self.card_geom.as_ref().is_some_and(|g| g.panel.contains(x, y));
        if !on {
            self.close_card();
            return false;
        }
        let row = self.card_geom.as_ref().and_then(|g| g.rows.iter().position(|r| r.contains(x, y))).unwrap_or(0);
        if let Some(card) = self.card.as_mut() {
            card.pressed = Some(row);
        }
        true
    }

    /// The release of a press on the card: on it, its tab (or the row's) comes forward; a row
    /// let go away from the card leaves its stack.
    pub(super) fn card_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some((card, row)) = self.card.and_then(|c| c.pressed.map(|r| (c, r))) else {
            return false;
        };
        if let Some(c) = self.card.as_mut() {
            c.pressed = None;
        }
        let ids = self.card_tabs(card.tab);
        let Some(&id) = ids.get(row) else {
            return true;
        };
        let inside = self.card_geom.as_ref().is_some_and(|g| g.panel.contains(x, y));
        self.close_card();
        if inside {
            if let Some(n) = self.tabs.index_of(id) {
                self.animate_next = true;
                self.select_tab(window, n);
            }
        } else if ids.len() > 1 {
            self.tabs.take_out(id);
            self.animate_next = true;
            self.relayout();
            self.persist(window);
        }
        true
    }

    /// The drop being dragged now: its index, how far it is from its place, where it would land.
    fn drop_drag(&self) -> Option<(usize, f32, Option<layout::DropTarget>)> {
        let drag = self.drag.filter(|d| d.moved && self.layout.mode == TabLayout::Drops)?;
        let index = self.layout.drop_for(drag.index)?.index;
        Some((index, drag.dx, self.layout.drop_target(drag.start_x + drag.dx, index)))
    }

    /// Whether tab `id` is in a stack of the drops shown now.
    fn stacked(&self, id: u64) -> bool {
        self.layout.mode == TabLayout::Drops
            && self.tabs.index_of(id).is_some_and(|n| self.drop_list.iter().any(|d| d.holds(n) && d.is_stack()))
    }

    /// What there is around tab `id`, for its menu.
    fn around_tab(&self, id: u64) -> menus::Around {
        let (others, right) = self.set_mates(id);
        // From a group it always can: the group stays, with a Start Page.
        let grouped = self.tabs.group_of(id).flatten().is_some();
        menus::Around {
            others: !others.is_empty(),
            right: !right.is_empty(),
            stacked: self.stacked(id),
            can_leave: grouped || self.is_behind(id) || self.tabs.len() > 1,
            can_merge: self.shared.several(&self.kin()),
            places: self.places_for(id),
            film: None,
        }
    }

    /// The ids of the tabs in drop `index`.
    fn drop_ids(&self, index: usize) -> Vec<u64> {
        self.drop_list
            .get(index)
            .map(|d| d.tabs.iter().filter_map(|&n| self.tabs.all().get(n).map(|t| t.id)).collect())
            .unwrap_or_default()
    }

    /// A drop let go at `x`: it stacks with the drop under it, or goes where it was put.
    fn land_drop(&mut self, window: &mut MakoAppWindow, tab: usize, x: f32) {
        let Some(index) = self.layout.drop_for(tab).map(|d| d.index) else {
            return;
        };
        let moving = self.drop_ids(index);
        match self.layout.drop_target(x, index) {
            Some(layout::DropTarget::Onto(k)) => {
                let target = self.drop_ids(k);
                self.tabs.stack_onto(&moving, &target);
            }
            Some(layout::DropTarget::Before(k)) => {
                let before = self.drop_ids(k).first().copied();
                self.tabs.move_before(&moving, before);
            }
            None => return,
        }
        self.animate_next = true;
        self.relayout();
        self.persist(window);
    }

    /// A click on a drop: a stack brings back the tab of it seen last; any other, its tab.
    fn select_drop(&mut self, window: &mut MakoAppWindow, tab: usize) {
        let pick = self
            .layout
            .drop_for(tab)
            .filter(|d| !d.pill && d.count > 1)
            .and_then(|d| self.drop_list.get(d.index))
            .and_then(|d| {
                // The one seen last; none seen yet, the first.
                let seen = |n: usize| self.tabs.all().get(n).and_then(|t| self.last_front.get(&t.id)).copied();
                d.tabs.iter().copied().fold(None, |best: Option<usize>, n| match best {
                    Some(b) if seen(n) <= seen(b) => Some(b),
                    _ => Some(n),
                })
            })
            .unwrap_or(tab);
        self.animate_next = true;
        self.select_tab(window, pick);
    }

    /// No tab has a page any longer: each gets one again when it is looked at.
    fn all_asleep(&mut self) {
        let pages: Vec<u64> = self.tabs.everything().filter(|t| !is_own_page(&t.url)).map(|t| t.id).collect();
        self.asleep.extend(pages);
    }

    /// A tab asleep gets its page again, at its address.
    fn wake_tab(&mut self, id: u64) {
        if self.asleep.remove(&id)
            && let Some(url) = self.tabs.get(id).map(|t| t.url.clone())
            && !is_own_page(&url)
        {
            self.web.open(id, &url);
        }
    }

    /// Opens a tab that loads only when it is first looked at (a tab of the last session).
    fn open_tab_asleep(&mut self, url: &str) -> u64 {
        let id = self.tabs.open(url, false);
        self.sleeps(id);
        id
    }

    /// What the Start Page's widgets show may have changed.
    fn mark_widgets(&mut self) {
        self.widgets_due = true;
        self.damage.mark(Damage::Widgets);
    }

    fn mark_chrome(&mut self) {
        self.damage.mark(Damage::Chrome);
    }

    fn persist(&mut self, window: &MakoAppWindow) {
        if self.is_settings() {
            return self.persist_prefs(window);
        }
        if self.is_app() {
            return self.persist_app(window);
        }
        if self.private {
            return;
        }
        if self.moved_out && self.tabs.is_empty() {
            self.save_library();
            return;
        }
        // In full screen it is where the window goes back to, not the display.
        if let Some(r) = window.placed_rect().filter(|r| !self.passing && r.width >= MIN_SIZE.0 && r.height >= MIN_SIZE.1) {
            self.prefs.window_rect = Some((r.x, r.y, r.width, r.height));
        }
        let kept = |url: &str| !url.is_empty() && !url.eq_ignore_ascii_case(BLANK_URL);
        // The groups' tabs are in the groups' own file.
        let pins: Vec<String> = self
            .tabs
            .own()
            .iter()
            .filter(|t| t.pinned && kept(&t.url))
            .map(|t| t.url.clone())
            .collect();
        // Those of the window that changed them last, not of the one that writes last.
        let pinned = pins != self.pins_known;
        if pinned {
            let kept = pins_after(self.prefs.pins(&self.profile), &self.pins_known, &pins);
            self.prefs.set_pins(&self.profile, kept);
            self.pins_known = pins;
        }
        if pinned || self.settings_known != self.prefs.settings {
            self.settings_known = self.prefs.settings.clone();
            self.shared.order(together::Order::Follow {
                from: window.hwnd(),
                settings: Box::new(self.prefs.settings.clone()),
                pins: (self.prefs.pinned.clone(), self.prefs.other_pins.clone()),
            });
        }
        self.prefs.session_group = self.tabs.group();
        self.prefs.session = self
            .tabs
            .own()
            .iter()
            .filter(|t| !t.pinned && kept(&t.url))
            .map(|t| t.url.clone())
            .collect();
        self.prefs.session_stacks = self
            .tabs
            .own()
            .iter()
            .filter(|t| !t.pinned && kept(&t.url))
            .map(|t| t.stack)
            .collect();
        self.sync_pages();
        self.prefs.settings_spot = self.shared.settings_spot.get();
        if let Some(json) = self.prefs.to_json_pretty() {
            write_atomically(&self.prefs_path, &json);
        }
        self.prefs_seen = file_stamp(&self.prefs_path);
        self.pages_seen.clone_from(&self.prefs.settings.start_pages);
        self.pages_dirty = false;
        self.save_library();
    }

    /// Writes the history this window visited, after taking in what another window wrote.
    fn save_library(&mut self) {
        self.save_privacy();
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

    /// Clearing the history, all of it or from `since` on, takes the copies of files that could not
    /// be read too: the visits and the tabs of then are still in them.
    fn forget_copies(&self, since: Option<i64>) {
        // A private window leaves the history on disk as it is.
        if self.private {
            return;
        }
        forget_kept(&self.library_path, since);
        forget_kept(&self.prefs_path, since);
    }

    fn write_library(&mut self) {
        if self.private {
            return;
        }
        let json = match &mut self.borrowed {
            Some(borrowed) => {
                borrowed.write(&self.library);
                borrowed.as_own(&mut self.library, |library| library.to_json())
            }
            None => self.library.to_json(),
        };
        if let Some(json) = json {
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
            self.importer.start_browser(found, self.strings().fav_other, self.favicons.dir());
            self.damage.mark(Damage::Full);
        }
    }

    /// Asks for a file another browser exported, unless nothing can be brought over now.
    fn ask_import(&mut self, file: import::File) {
        if self.private {
            self.say_import(file, self.strings().welcome_import_private.to_string());
        } else if !self.importer.busy {
            self.pending_import = Some(file);
        }
    }

    fn import_file(&mut self, file: import::File, path: &str) {
        if self.private || self.importer.busy {
            return;
        }
        self.say_import(file, self.strings().import_busy.to_string());
        if file == import::File::Bookmarks && self.surface() == Surface::Favorites {
            self.fav_page.status = Some(self.about.import_status.clone());
        }
        self.importer.start_file(file, PathBuf::from(path));
    }

    /// Says how bringing `file` over goes, wherever it can be asked for.
    fn say_import(&mut self, file: import::File, status: String) {
        if file == import::File::Passwords {
            self.about.passwords_status.clone_from(&status);
        }
        self.about.import_status = status;
        self.damage.mark(Damage::Full);
    }

    /// An import finished: what it read joins the library, and Settings says how it went.
    fn imported(&mut self, outcome: import::Outcome) {
        self.welcome.came(&outcome);
        let t = self.strings();
        let passwords = |said: &mut Self, status: String| said.say_import(import::File::Passwords, status);
        self.about.import_status = match outcome {
            import::Outcome::Logins(import::Logins(logins)) => {
                self.forms.refresh();
                let new = self.forms.store.import_logins(logins);
                if new > 0 {
                    self.forms.save();
                }
                self.forms.dirty = true;
                return passwords(self, match new {
                    0 => t.import_passwords_none.to_string(),
                    _ => fill(t.import_passwords_done, &[&counted(new, t.list_passwords_one, t.list_passwords)]),
                });
            }
            import::Outcome::NoLogins => return passwords(self, t.import_passwords_failed.to_string()),
            import::Outcome::Read {
                from,
                imported,
                history_locked,
                tabs,
            } => {
                self.sync_library();
                let taken = self.library.import(imported);
                self.look_again_for_icons();
                self.touch_library();
                self.relayout();
                let favorites = counted(taken.favorites, t.import_favorites_one, t.import_favorites);
                let pages = counted(taken.history, t.import_pages_one, t.import_pages);
                let mut status = match from {
                    Some(browser) => fill(t.import_done, &[&browser_name(t, browser), &favorites, &pages]),
                    None => fill(t.import_file_done, &[&favorites]),
                };
                if let Some(browser) = from.filter(|_| history_locked) {
                    status.push(' ');
                    status.push_str(&fill(t.import_locked, &[&browser_name(t, browser)]));
                }
                if let Some(browser) = from {
                    let name = browser_name(t, browser);
                    let said = match tabs {
                        Some(tabs) if !tabs.is_empty() => {
                            let count = tabs.len();
                            let group = self.bring_open_tabs(name, tabs);
                            self.welcome.tabs = Some(group);
                            self.about.imported_tabs = Some((group, name.to_string()));
                            Some(fill(t.import_tabs, &[&count, &name]))
                        }
                        // Closed for its history, it lets go of its tabs too.
                        None if !history_locked => Some(fill(t.import_tabs_locked, &[&name])),
                        _ => None,
                    };
                    if let Some(said) = said {
                        status.push(' ');
                        status.push_str(&said);
                    }
                }
                status
            }
            import::Outcome::Failed(Some(browser)) => fill(t.import_failed, &[&browser_name(t, browser)]),
            import::Outcome::Failed(None) => t.import_file_failed.to_string(),
        };
        if self.fav_page.status.is_some() {
            self.fav_page.status = Some(self.about.import_status.clone());
        }
        self.damage.mark(Damage::Full);
    }

    /// Every window is a process of its own: when another one wrote the library since this one
    /// last read it, this one takes its Favorites and Reading List, keeping both histories. A
    /// private window reads them too; it never writes what it visits.
    fn sync_library(&mut self) {
        self.sync_privacy();
        if self.borrowed.as_mut().is_some_and(|borrowed| borrowed.sync(&mut self.library)) {
            self.relayout();
        }
        let stamp = file_stamp(&self.library_path);
        if stamp.is_none() || stamp == self.library_seen {
            return;
        }
        if let Some(disk) = std::fs::read_to_string(&self.library_path)
            .ok()
            .and_then(|text| Library::from_json(&text))
        {
            match &mut self.borrowed {
                Some(borrowed) => borrowed.as_own(&mut self.library, |library| library.take_shared(disk)),
                None => self.library.take_shared(disk),
            }
            self.look_again_for_icons();
            self.relayout();
        }
        self.library_seen = stamp;
    }

    /// Takes in what another window did to the Start Page's pages since they were last read, what
    /// was done here staying. Whether there was anything.
    fn sync_pages(&mut self) -> bool {
        let stamp = file_stamp(&self.prefs_path);
        if stamp.is_none() || stamp == self.prefs_seen {
            return false;
        }
        let Some(disk) = std::fs::read_to_string(&self.prefs_path).ok().and_then(|text| SonariPreferences::from_json(&text)) else {
            return false;
        };
        self.prefs_seen = stamp;
        let theirs = disk.settings.start_pages;
        let base = std::mem::replace(&mut self.pages_seen, theirs.clone());
        if theirs == base {
            return false;
        }
        if self.arrange_holds() {
            self.arrange_lost();
        }
        self.each_pages(|pages| pages.take_in(&base, &theirs));
        self.pages_came();
        true
    }

    fn sync_title(&self, window: &MakoAppWindow) {
        // The settings' says the section, and changes with it.
        if self.is_settings() {
            return;
        }
        if self.is_locked() {
            return window.set_title(window_title(self.lang, true));
        }
        if let Some(title) = self.app_title() {
            return window.set_title(&title);
        }
        let strings = self.strings();
        let title = self
            .tabs
            .active()
            .map(|tab| tab.label(strings.page_start).into_owned())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| strings.app_title.to_string());
        // The group's name takes the profile's place, as in the toolbar.
        let of = self.tabs.group().map(|id| self.group_name(id)).or_else(|| self.profile_told());
        let title = match of {
            Some(name) => format!("{name} — {title}"),
            None if self.private => format!("{title}, {}", strings.private_browsing),
            None => title,
        };
        window.set_title(&title);
    }

    /// Tab `id` is looked at from now on, and the one that was until now.
    fn mark_seen(&mut self, id: u64) {
        let now = now_secs();
        for id in self.looked_at.replace(id).into_iter().chain([id]) {
            if let Some(tab) = self.tabs.get_mut(id) {
                tab.seen = now;
            }
        }
    }

    /// Brings the tab in front's page forward and has the chrome follow it.
    fn show_active(&mut self, window: &mut MakoAppWindow) {
        if let Some(id) = self.tabs.active_id() {
            self.last_front.insert(id, Instant::now());
            self.mark_seen(id);
            self.settle_settings_tab(window, id);
        }
        self.close_favorites_menu();
        self.close_privacy();
        self.drop_nothing();
        self.sync_pane_from_url();
        if self.surface() == Surface::Downloads {
            self.look_for_downloads();
        }
        self.sync_front();
        match self.tabs.active() {
            Some(tab) if tab.loading => {
                self.progress.start();
                self.progress.value = 0.3;
            }
            _ => self.progress.hide(),
        }
        if let Some(tab) = self.tabs.active().filter(|_| self.tabs_aside()) {
            self.reveal_line(pages::SideRow::Tab { id: tab.id, pinned: tab.pinned, sound: None });
        }
        self.start_scroll = 0.0;
        self.pref_field = None;
        self.prefs_nav.leave_fields();
        self.sync_title(window);
        self.damage.mark(Damage::Full);
        self.list_dirty = true;
        self.take_sheet_focus(window);
    }

    fn open_tab(&mut self, window: &mut MakoAppWindow, url: &str, activate: bool) -> u64 {
        let url = match self.opens_elsewhere(window, url) || self.app_sends_away(url) {
            false => url,
            true => match self.tabs.active_id() {
                Some(id) => return id,
                None => START_URL,
            },
        };
        self.animate_next = true;
        let id = self.tabs.open(url, activate);
        self.name_own_page(id, None);
        if !is_own_page(url) {
            self.senders.insert(id, may_download::Sender::Person(url.to_string()));
            self.web.open(id, url);
        }
        self.relayout();
        if activate {
            self.show_active(window);
        }
        id
    }

    /// Links opened in another program: each in a tab, the first of them in front.
    fn show_links(&mut self, window: &mut MakoAppWindow, urls: &[String]) {
        let wanted: Vec<String> = urls.iter().filter_map(|url| self.settings().resolve_input(url)).collect();
        self.overview = false;
        let Some((first, others)) = wanted.split_first() else {
            return;
        };
        self.open_tab(window, first, true);
        for url in others {
            self.open_tab(window, url, false);
        }
        self.after_switch(window);
    }

    fn new_tab(&mut self, window: &mut MakoAppWindow) {
        self.overview = false;
        let current = self.tabs.active().map(|t| t.url.clone());
        let url = self
            .settings()
            .new_page_url(self.opens_with(true), current.as_deref());
        self.open_tab(window, &url, true);
        self.after_switch(window);
    }

    fn close_tab(&mut self, window: &mut MakoAppWindow, id: u64) {
        if self.is_app() {
            if !self.stays_for_files(window) {
                self.leave(window);
            }
            return;
        }
        if self.takes_window(id) && self.stays_for_files(window) {
            return;
        }
        if self.last_of_its_set(window, id) {
            return;
        }
        if self.is_behind(id) {
            self.close_behind(vec![id]);
            self.persist(window);
            return;
        }
        if self.takes_window(id) {
            // Its picture is over it before the page goes.
            crate::win_anim::opening::request_close_cover(window.hwnd());
        }
        self.forget_tab(id);
        if !self.tabs.close(id) {
            return;
        }
        if self.tabs.is_empty() {
            // The last tab takes the window with it, as in Safari.
            self.leave(window);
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
        let (behind, ids): (Vec<u64>, Vec<u64>) = ids.into_iter().partition(|&id| self.is_behind(id));
        if !behind.is_empty() {
            self.close_behind(behind);
        }
        if ids.is_empty() {
            self.persist(window);
            return;
        }
        for id in ids {
            self.forget_tab(id);
            self.tabs.close(id);
        }
        self.animate_next = true;
        self.relayout();
        self.show_active(window);
    }

    fn select_tab(&mut self, window: &mut MakoAppWindow, index: usize) {
        self.close_card();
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
        self.commit_side(window);
        self.end_naming(true);
        self.side_leaves_keyboard();
        self.searches_leave_keyboard();
        let url = self.tabs.active().map_or("", |tab| tab.url.as_str());
        let engine = self.settings().search_engine;
        // A results page shows what was searched for, as Safari does.
        let text = engine
            .words_of(url)
            .unwrap_or_else(|| editable_address(url));
        self.field = TextField::new(&text, ADDRESS_MOST);
        self.select_address();
        self.field_focused = true;
        self.completion = None;
        if self.overview {
            self.overview = false;
            self.sync_front();
            self.damage.mark(Damage::Full);
        }
        self.take_keyboard(window);
        self.mark_chrome();
        self.offer_start();
    }

    /// With the page's own address still in the field, or nothing, the list has what the Start Page
    /// would: Favorites, and what is visited the most. On the Start Page they are there already.
    fn offer_start(&mut self) {
        if !self.settings().show_favorites_in_search || !self.field_focused || self.surface() != Surface::Web {
            return;
        }
        let shown = self.library.favorites_in(self.start_folder()).unwrap_or_default();
        self.lines = suggestions::at_rest(shown, &self.library, !self.private);
        self.seek_line_icons();
        self.selected = None;
        self.rest_pointer();
        self.list_dirty = true;
    }

    /// The keyboard comes to the window: now, or when what replaces the page in front is there.
    fn take_keyboard(&mut self, window: &MakoAppWindow) {
        if self.leaving == Leaving::No {
            window.take_keyboard_focus();
        } else {
            self.keyboard_due = true;
        }
    }

    fn blur_address(&mut self) {
        if self.field_focused {
            self.field_focused = false;
            self.completion = None;
            self.top_rests = None;
            self.web.drop_early(None);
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
        self.follow_top();
        let words = self.field.text().to_string();
        // An engine of the user's own has no suggestions to ask.
        if self.settings().engine_suggestions && !self.searches_with_own() && !is_typed_address(&words) {
            self.fetcher.ask(self.engine_here(), &words);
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
                is_typed_address(&typed),
                self.settings().sonari_suggestions,
                &self.engine_lines,
            )
        } else {
            Vec::new()
        };
        self.offer_quick(&typed);
        self.seek_line_icons();
        self.selected = None;
        self.rest_pointer();
        self.list_dirty = true;
        if typed.trim().is_empty() {
            self.offer_start();
        }
    }

    /// The engine this window searches with, when it is not one of the user's own.
    fn engine_here(&self) -> shell_core::sonari::settings::SearchEngine {
        let set = self.settings();
        set.private_engine.filter(|_| self.private).unwrap_or(set.search_engine)
    }

    fn searches_with_own(&self) -> bool {
        self.settings().chosen_custom().is_some() && !(self.private && self.settings().private_engine.is_some())
    }

    /// Where this window looks for `words`: a private one may have an engine of its own.
    fn search_for(&self, words: &str) -> String {
        if self.private { self.settings().private_search_url(words) } else { self.settings().search_url(words) }
    }

    /// `wikipedia sun`: the list offers to look for the sun there, under the search it is else.
    fn offer_quick(&mut self, typed: &str) {
        let Some(url) = self.settings().quick_url(typed).filter(|_| !self.lines.is_empty()) else {
            return;
        };
        let (site, words) = (site_key(&url).unwrap_or_default(), typed.trim().split_once(char::is_whitespace).map_or("", |(_, words)| words.trim()));
        let title = fill(self.strings().quick_line, &[&site, &words]);
        let at = self.lines.iter().rposition(|line| line.group == suggestions::Group::Typed).map_or(0, |n| n + 1);
        self.lines.insert(at, suggestions::Line { group: suggestions::Group::Typed, kind: SuggestionKind::Address, title, target: url });
    }

    /// A page's own search was used: that site is searched from the address field from now on.
    fn learn_quick(&mut self, window: &mut MakoAppWindow, source: &str, address: &str) {
        let Some(site) = site_key(source).filter(|site| site_key(address).as_ref() == Some(site)) else {
            return;
        };
        let known = shell_core::sonari::settings::QuickSite { site, address: address.to_string() };
        if !self.private && self.prefs.settings.quick_search && self.prefs.settings.learn_quick(known) {
            self.persist(window);
        }
    }

    /// Closes the tabs nobody has looked at for as long as the settings say.
    fn close_old_tabs(&mut self, window: &mut MakoAppWindow) {
        let Some(after) = self.prefs.settings.close_tabs.after().filter(|_| !self.is_settings() && !self.closing) else {
            return;
        };
        if self.old_looked.is_some_and(|at| at.elapsed() < Duration::from_secs(50)) {
            return;
        }
        self.old_looked = Some(Instant::now());
        let mut old = self.tabs.unseen_since(now_secs() - after);
        old.retain(|&id| !self.web.waits_for_answer(id) && !self.web.film_out(id) && !self.sheets.iter().any(|sheet| sheet.ask.tab == id));
        // One with a page may be at work there: it is asked first, and closes the next time round.
        let now = Instant::now();
        old.retain(|&id| self.asleep.contains(&id) || self.may_go(id, now, Some(OLD_RESTS)));
        if !old.is_empty() {
            self.close_many(window, old);
        }
    }

    /// Where line `n` of the list goes: its page, or its search.
    fn line_url(&self, n: usize) -> Option<String> {
        let line = self.lines.get(n)?;
        let url = match line.kind {
            SuggestionKind::Search => self.search_for(&line.target),
            SuggestionKind::Address => self.settings().resolve_typed(&line.target).unwrap_or_default(),
            _ => line.target.clone(),
        };
        (!url.is_empty()).then_some(url)
    }

    /// Opens line `n` of the list: its page, or its search.
    fn open_line(&mut self, window: &mut MakoAppWindow, n: usize, new_tab: bool) {
        let (Some(line), Some(url)) = (self.lines.get(n).cloned(), self.line_url(n)) else {
            return;
        };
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
        let welcome = self.show_welcome();
        if self.show_privacy() || self.show_sheet() {
            return;
        }
        if welcome {
            self.under_welcome();
            return;
        }
        if self.show_site_panel() || self.show_translate_card() || self.show_favorites_menu() {
            return;
        }
        if self.top_layer.is_none() {
            return;
        }
        if self.downloads_open
            && let Some(button) = self.layout.downloads.filter(|_| self.layout.has_chrome())
        {
            let items = &self.library.downloads.items;
            let geom = downloads_view::geometry(button, self.layout.width, self.scale, items);
            let (w, h) = (geom.canvas.width.max(1.0) as usize, geom.canvas.height.max(1.0) as usize);
            self.list_pixels.resize(w * h, 0);
            let palette = self.tokens_on(self.top_layer.as_ref());
            let dark = self.dark();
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
            self.download_hover = self.download_hover.and_then(|hit| geom.still(hit));
            let hover = match self.download_hover {
                Some(DownloadHit::Item(id, _)) => geom.rows.iter().find(|(n, ..)| *n == id).map(|(_, row, _)| *row),
                Some(DownloadHit::ShowAll) => Some(geom.foot),
                _ => None,
            }
            .map(|r| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height));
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
        let palette = self.tokens_on(self.top_layer.as_ref());
        let strings = sonari_strings_in(self.lang);
        let set = &self.prefs.settings;
        let own = set.chosen_custom().filter(|_| self.searches_with_own());
        let engine_name = own.map_or_else(|| self.engine_here().name().to_string(), |c| c.name.clone());
        self.scene.draw_suggestions(
            &mut self.list_pixels,
            &geom,
            &self.lines,
            self.selected.or_else(|| suggestions::first(&self.lines, self.completion.is_some())),
            &engine_name,
            strings,
            &self.site_icons,
            &palette,
            self.scale,
        );
        let glass = glass::panel_glass(geom.panel, geom.canvas, menu_look::radii(self.scale).0);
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

    /// The keyboard goes back to what a menu was opened from: the page in front, or the Web Inspector
    /// in page `id`.
    fn focus_asker(&mut self, window: &mut MakoAppWindow, id: u64) {
        if inspector::tab_of(id).is_some() {
            self.keyboard_back_to(id);
        } else {
            self.focus_page(window);
        }
    }

    fn focus_page(&mut self, window: &mut MakoAppWindow) {
        self.blur_address();
        self.side_leaves_keyboard();
        match (self.surface(), self.tabs.active_id()) {
            (Surface::Web, Some(id)) if !self.welcome.open() => self.web.focus(id),
            _ => self.take_keyboard(window),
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
        let list = suggest(typed, &self.library, is_typed_address(typed));
        if let Some(top) = list.first().filter(|s| s.kind == SuggestionKind::TopHit) {
            self.completion = completion(typed, &top.target);
        }
    }

    /// The Top Hit that Enter would open is loaded once nothing was typed for a moment, in a tab
    /// that has no page yet: what it says waits for Enter, and it goes if that opens another.
    fn follow_top(&mut self) {
        const RESTS: Duration = Duration::from_millis(400);
        let may = self.settings().preload_top && !self.private && self.surface() == Surface::Start;
        let hit = self.completion.as_ref().filter(|_| may).and_then(|rest| self.settings().resolve_input(&format!("{}{rest}", self.field.text())));
        let Some(url) = hit.filter(|url| url.starts_with("http")) else {
            self.top_rests = None;
            return self.web.drop_early(None);
        };
        self.web.drop_early(Some(&url));
        if self.top_rests.as_ref().is_none_or(|(rests, _)| *rests != url) {
            self.top_rests = Some((url, Instant::now() + RESTS));
            tab_groups::wake_in(RESTS, self.web.wakes());
        }
    }

    fn preload_top(&mut self) {
        let due = self.top_rests.as_ref().is_some_and(|(_, due)| *due <= Instant::now());
        if due
            && let Some((url, _)) = self.top_rests.take()
            && let Some(id) = self.tabs.active_id().filter(|_| self.field_focused && self.surface() == Surface::Start)
        {
            self.web.open_early(id, &url);
        }
    }

    fn commit_address(&mut self, window: &mut MakoAppWindow, new_tab: bool) {
        let mut typed = self.field.text().to_string();
        let completed = self.completion.take().inspect(|rest| typed.push_str(rest)).is_some();
        let Some(url) = shell_core::sonari::resolve_typed_by(&typed, |words| self.search_for(words)) else {
            return;
        };
        if self.opens_elsewhere(window, &url) {
            return self.focus_page(window);
        }
        let id = match self.tabs.active_id() {
            Some(id) if !new_tab => {
                self.navigate(window, id, &url);
                id
            }
            _ => self.open_tab(window, &url, true),
        };
        // An address typed (or completed) is a typed visit, as Chrome's `typed_count` counts it.
        if completed || is_typed_address(&typed) {
            self.typed_next.insert(id);
        }
        self.focus_page(window);
    }

    /// Sends tab `id` to `url`: one of Sonari's own pages, or the engine's.
    fn navigate(&mut self, window: &mut MakoAppWindow, id: u64, url: &str) {
        if self.opens_elsewhere(window, url) {
            return;
        }
        let before = self.tabs.get(id).map(|t| t.url.clone());
        if let Some(tab) = self.tabs.get_mut(id) {
            tab.url = url.to_string();
        }
        self.name_own_page(id, before.as_deref());
        if is_own_page(url) {
            self.errors.remove(&id);
        } else {
            self.senders.insert(id, may_download::Sender::Person(url.to_string()));
            if self.asleep.remove(&id) {
                self.web.open(id, url);
            } else {
                self.web.navigate(id, url);
            }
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

    fn open_settings(&mut self, window: &MakoAppWindow, pane: Pane) {
        self.open_settings_at(window, Some(prefs_places::Place::Pane(pane)));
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
                    self.name_own_page(id, None);
                }
                self.relayout();
                self.show_active(window);
            }
            None => {
                self.open_tab(window, url, true);
            }
        }
        self.blur_address();
        self.take_keyboard(window);
    }

    /// Shows the page's context menu where the mouse is; only for the page in front.
    /// What the page in front asked for and what it was told, the main ones first, for the
    /// marks before Reload. One still waiting for its answer is not shown: its sheet says it.
    fn permits_here(&self) -> Vec<(shell_core::sonari::settings::PermissionKind, shell_core::sonari::settings::Permission)> {
        use shell_core::sonari::settings::{Permission, PermissionKind};
        let Some(tab) = self.tabs.active() else {
            return Vec::new();
        };
        let Some(kinds) = self.asked.get(&tab.id) else {
            return Vec::new();
        };
        let set = self.settings();
        let told = self.told.get(&tab.id);
        let mut out: Vec<_> = kinds
            .iter()
            .filter_map(|&kind| {
                let said = told
                    .and_then(|t| t.iter().find(|(k, _)| *k == kind).map(|&(_, p)| p))
                    .unwrap_or_else(|| set.permission_for(&tab.url, kind));
                (said != Permission::Ask).then_some((kind, said))
            })
            .collect();
        out.sort_by_key(|(kind, _)| PermissionKind::ALL.iter().position(|k| k == kind));
        out
    }

    fn open_page_menu(&mut self, window: &mut MakoAppWindow, request: u64, tab: u64, items: &[web::PageMenuItem], target: &web::MenuTarget, at: (f32, f32)) {
        if self.tabs.active_id() != Some(tab) {
            return self.web.answer(request, dialog::Answer::Cancel);
        }
        if let Some(older) = self.page_menu.take() {
            self.web.answer(older, dialog::Answer::Cancel);
        }
        let set = self.settings();
        let engine = set.chosen_custom().map_or_else(|| set.search_engine.name().to_string(), |c| c.name.clone());
        let history = self.tabs.get(tab).map_or((false, false), |t| (t.can_back, t.can_forward));
        let target = &web::MenuTarget { translate: self.translate_state(), ..target.clone() };
        let builder = menus::page_context_menu(self.strings(), target, items, &engine, set.show_develop, history);
        if builder.entries.is_empty() {
            return self.web.answer(request, dialog::Answer::Cancel);
        }
        window.release_pointer();
        self.savable = may_download::savable(items, target);
        self.page_menu = Some(request);
        self.pending_menu = Some(builder.pending(at, AnchorPlacement::Cursor));
    }

    /// The popovers move unless motion is reduced.
    fn sync_motion(&mut self) {
        let animated = !self.reduced_motion();
        self.buttons.set_reduced_motion(!animated);
        for layer in self.layers() {
            layer.set_animated(animated);
        }
    }

    /// All that lies over the page and has glass.
    fn layers(&mut self) -> impl Iterator<Item = &mut GlassLayer> {
        [
            self.top_layer.as_mut(),
            self.picks.layer.as_mut(),
            self.find_layer.as_mut(),
            self.card_layer.as_mut(),
            self.ghost_layer.as_mut(),
            self.popup_layer.as_mut(),
            self.forms.layer.as_mut(),
            self.identity.layer.as_mut(),
            self.tips.layer_mut(),
        ]
        .into_iter()
        .flatten()
    }

    /// The driver took the graphics device away (it was updated, or started again) and the window is
    /// drawn with another: what lies over it is made anew too, and all is drawn again. The pages are
    /// the engine's, which sees to its own: they are not touched.
    fn renew_layers(&mut self, window: &mut MakoAppWindow) {
        let renewals = window.renewals();
        if self.renewals == renewals {
            return;
        }
        self.renewals = renewals;
        self.ext_buttons.unframe();
        self.shared.lose_menu_glass();
        let ctx = window.ensure_dcomp_ctx();
        for layer in self.layers() {
            layer.renew(ctx.clone());
        }
        self.privacy.draw_again();
        self.welcome.draw_again();
        self.draw_layers_again();
        self.damage.mark(Damage::Full);
    }

    /// Whatever lies over the page is drawn again.
    fn draw_layers_again(&mut self) {
        self.list_dirty = true;
        self.picks.dirty = true;
        self.card_dirty = true;
        self.forms.dirty = true;
        self.identity.dirty = true;
        self.tips.draw_again();
    }

    /// Their glass is the menus', as the settings and the window's scale have it now.
    fn dress_layers(&mut self) {
        let (theme, scale) = (menus::theme(self.appearance, self.dark()), self.scale);
        let mut turned = false;
        for layer in self.layers() {
            layer.dress(&theme, scale);
            turned |= layer.turned();
        }
        if turned {
            self.draw_layers_again();
        }
    }

    /// The colours of what lies on the glass of `layer`: a menu's, light or dark as the theme is, or
    /// on glass set clear as reads over what is behind it. With no layer, the window's own.
    fn tokens_on(&self, layer: Option<&GlassLayer>) -> ThemeTokens {
        match layer {
            Some(layer) => glass_layer::inks(tokens(&self.appearance, layer.light().unwrap_or_else(|| self.dark()))),
            None => self.palette(),
        }
    }

    /// Pages show the interface's colour before they draw.
    fn sync_backdrop(&mut self) {
        let palette = tokens(&self.appearance, self.dark());
        self.web.set_backdrop(palette.background | 0xFF00_0000);
        self.dress_inspectors();
        inspector::turn(self.settings().show_develop);
    }

    /// The window is light or dark, and its glass, as the settings of Sonari, Mako and Windows are
    /// now.
    fn wear_look(&mut self, window: &mut MakoAppWindow) {
        let dark = self.dark();
        if dark != self.host_dark {
            self.host_dark = dark;
            window.set_dark_mode(dark);
        }
        self.host_deeper = self.prefs.settings.deeper_dark;
        window.set_glass(self.appearance.glass, dark);
        self.sync_backdrop();
        self.sync_motion();
        // What lies above the page is drawn apart, and has the theme's colors too.
        self.list_dirty = true;
        self.damage.mark(Damage::Full);
    }

    /// Mako's own settings changed: its look is Sonari's too, at once.
    fn mako_changed(&mut self, window: &mut MakoAppWindow, appearance: Appearance) {
        if appearance != self.appearance {
            self.appearance = appearance;
            self.web.set_settings(&self.engine_settings());
            self.wear_look(window);
            self.speak(window);
        }
    }

    /// The settings changed: everything that follows them follows them now.
    fn settings_changed(&mut self, window: &mut MakoAppWindow) {
        self.prefs.settings.sanitize();
        self.take_up_settings();
        if (self.dark(), self.prefs.settings.deeper_dark) != (self.host_dark, self.host_deeper) {
            self.wear_look(window);
        }
        self.speak(window);
        self.persist(window);
    }

    /// They changed in another window: they do here too, but for the sidebar, which each window
    /// opens and closes for itself.
    fn follow(&mut self, window: &mut MakoAppWindow, settings: &SonariSettings, pins: &together::Pins) {
        (self.prefs.pinned, self.prefs.other_pins) = pins.clone();
        // The Start Page's pages are not taken as they come: what is being done to them here stays.
        let ours = &self.prefs.settings;
        // Chosen just now, Vertical opens the sidebar, where the tabs go.
        let aside = settings.tab_layout == TabLayout::Vertical && ours.tab_layout != TabLayout::Vertical;
        let settings = SonariSettings { sidebar: ours.sidebar || aside, start_pages: ours.start_pages.clone(), ..settings.clone() };
        if aside {
            self.groups.open.insert(self.tabs.group());
        }
        let changed = settings != self.prefs.settings;
        if changed {
            let start_pages = std::mem::take(&mut self.settings_known.start_pages);
            self.settings_known = SonariSettings { start_pages, ..settings.clone() };
            let before = std::mem::replace(&mut self.prefs.settings, settings);
            self.forget_answers(&before);
            self.follow_profile();
            self.take_up_settings();
            self.wear_look(window);
            self.speak(window);
            // It says the profile's name, which may be another by now.
            self.sync_title(window);
        }
        // The other window has just written them.
        if self.sync_pages() || changed {
            self.paint(window);
        }
    }

    fn take_up_settings(&mut self) {
        self.animate_next = true;
        night::set(self.prefs.settings.deeper_dark);
        if self.editing.is_some() {
            // Its panel tells two of them.
            self.mark_editing();
        }
        let engine = self.engine_settings();
        self.web.set_settings(&engine);
        self.articles_due = true;
        self.about.waiting = self.web.waiting(&engine);
        self.guard_pages();
        self.refresh_offers();
        self.sync_backdrop();
        self.sync_motion();
        // The Start Page's picture is made again when what it shows changed.
        let set = &self.prefs.settings;
        let start = (set.start_background, set.start_picture.clone(), set.start_soft);
        if self.start_seen.as_ref() != Some(&start) {
            if self.start_seen.is_some() {
                self.damage.mark(Damage::Full);
            }
            // Their own picture, before one was chosen: it is asked for.
            if start.0 == shell_core::sonari::settings::StartBackground::Picture && start.1.is_empty() {
                self.pending_pick = Some(extensions_ui::Pick::StartPicture);
            }
            self.start_seen = Some(start);
        }
        self.library.prune(self.prefs.settings.history_kept, now_secs());
        self.follow_zooms();
        self.follow_extensions();
        self.relayout();
    }

    fn open_window(&self, private: bool) {
        self.open_window_at(private, None);
    }

    /// A new window, private or not, showing `url` when one is given.
    fn open_window_at(&self, private: bool, url: Option<&str>) {
        let urls = url.map(str::to_string).into_iter().collect();
        self.shared.order(together::Order::Open(together::Opening { private, urls, profile: self.profile.clone(), ..Default::default() }));
    }

    /// Where the held tab is drawn: under the pointer as it was taken, kept in its row.
    fn held_x(&self) -> Option<f32> {
        let drag = self.drag.filter(|d| d.moved)?;
        let rect = *self.layout.tabs.get(drag.index)?;
        if self.on_bar() {
            // Safari's goes wherever the pointer does.
            return Some(drag.x - drag.grab.min(rect.width));
        }
        let s = self.scale;
        let (from, to) = match self.layout.tab_strip {
            Some(strip) => (strip.x + 8.0 * s, strip.right() - 8.0 * s),
            None => (self.layout.toolbar.x, self.layout.width),
        };
        Some((drag.x - drag.grab).clamp(from, (to - rect.width).max(from)))
    }

    /// Whether the held tab was pulled off its row (down over the page, or up past the window):
    /// let go there, it opens in a window of its own.
    fn torn_off(&self) -> bool {
        let Some(drag) = self.drag.filter(|d| d.moved) else {
            return false;
        };
        if self.over.is_some() || self.groups.onto.is_some() {
            return true;
        }
        let row = self.layout.bar_row().unwrap_or(self.layout.toolbar);
        let reach = 44.0 * self.scale;
        let (width, height) = (self.width as f32, self.height as f32);
        let out = drag.y < -reach || drag.y > height + reach || drag.x < -reach || drag.x > width + reach;
        if self.on_bar() {
            return out || self.tabs.len() > 1 && tab_bar::pulled_off(self.bar.is_out(), drag.y, row, self.scale);
        }
        // A window's only tabs do not leave it for a new one: it goes along with them.
        out || (drag.y > row.bottom() + reach || drag.y < row.y - reach) && self.tabs.len() > self.held_tabs(drag).len()
    }

    /// The tabs `drag` holds: one, or the whole stack of a drop.
    fn held_tabs(&self, drag: TabDrag) -> Vec<u64> {
        if self.layout.mode == TabLayout::Drops {
            return self.layout.drop_for(drag.index).map(|d| self.drop_ids(d.index)).unwrap_or_default();
        }
        self.tabs.all().get(drag.index).map(|t| t.id).into_iter().collect()
    }

    /// The pointer that holds a tab is at `x`, `y`: over another window of this Sonari's, that one
    /// shows where the tab would go.
    fn look_below(&mut self, window: &MakoAppWindow, x: f32, y: f32) {
        let at = window.client_to_screen(x, y);
        let below = self.shared.window_at(at, window.hwnd(), &self.kin());
        if let Some((old, _)) = self.over.filter(|(old, _)| Some(*old) != below) {
            together::held_over(old, None);
        }
        self.over = below.map(|hwnd| (hwnd, together::held_over(hwnd, Some(at))));
    }

    /// A held tab moved to `x`, `y`: it follows, kept in its row; when its middle passes another's
    /// it takes that one's place and the others slide aside.
    fn hold_tab_at(&mut self, window: &MakoAppWindow, x: f32, y: f32) {
        let Some(mut drag) = self.drag else {
            return;
        };
        drag.x = x;
        drag.y = y;
        drag.dx = x - drag.start_x;
        if !drag.moved && (drag.dx.abs() > 5.0 * self.scale || (y - drag.start_y).abs() > 5.0 * self.scale) {
            drag.moved = true;
        }
        self.drag = Some(drag);
        if !drag.moved || self.gives_up(window) {
            return;
        }
        self.look_below(window, x, y);
        self.pull(drag.index);
        self.look_at_side(x, y);
        if let (Some(held), Some(rect)) = (self.held_x(), self.tab_rest.get(drag.index).copied()) {
            let slot = if self.on_bar() {
                tab_bar::slot_under(&self.tab_rest, drag.index, self.tabs.pinned_count(), x)
            } else {
                drag_slot(&self.tab_rest, drag.index, held, held + rect.width).min(self.tabs.len().saturating_sub(1))
            };
            if slot != drag.index && !self.torn_off() && self.tabs.move_tab(drag.index, slot) {
                self.animate_next = true;
                self.relayout();
                if let Some(d) = self.drag.as_mut() {
                    d.index = slot;
                }
            }
        }
        self.show_ghost(window);
        self.mark_chrome();
    }

    /// The held tab let go: off its row it opens in a new window; else it glides into its place
    /// from where the pointer left it.
    fn let_go_tab(&mut self, window: &mut MakoAppWindow, drag: TabDrag) {
        if escape_pressed() {
            self.drag = Some(drag);
            self.hold_nothing(window);
            return;
        }
        let torn = {
            let keep = self.drag;
            self.drag = Some(drag);
            let torn = self.torn_off();
            let held = self.held_x();
            self.drag = keep;
            (torn, held)
        };
        let over = self.over;
        let onto = self.groups.onto;
        self.hide_ghost();
        let ids = self.held_tabs(drag);
        let Some(&id) = ids.first() else {
            return;
        };
        if let Some(onto) = onto {
            self.land_on_side(window, &ids, onto);
            return;
        }
        if torn.0 {
            let at = window.client_to_screen(drag.x, drag.y);
            self.let_go_off(window, &ids, at, over);
            return;
        }
        if self.layout.mode == TabLayout::Drops {
            self.land_drop(window, drag.index, drag.start_x + drag.dx);
            return;
        }
        if let Some(x) = torn.1 {
            let strip = self.layout.bar_row().unwrap_or(self.layout.toolbar);
            self.transitions.place(id, x - strip.x);
            self.bar.put(id, x - strip.x);
        }
        self.animate_next = true;
        self.relayout();
        self.persist(window);
    }

    /// Escape, pressed while a tab is held, puts it back. The page may have the keyboard, so it is
    /// looked for as the pointer moves.
    fn gives_up(&mut self, window: &MakoAppWindow) -> bool {
        escape_pressed() && self.hold_nothing(window)
    }

    /// The held tab goes back to its row, and stays in this window. False when none is held.
    fn hold_nothing(&mut self, window: &MakoAppWindow) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        if drag.index != drag.home {
            self.tabs.move_tab(drag.index, drag.home);
        }
        self.pressed = None;
        self.buttons.set_pressed(None);
        window.release_pointer();
        self.hide_ghost();
        self.animate_next = true;
        self.relayout();
        self.mark_chrome();
        true
    }

    /// The tabs `ids` let go at `at` of the screen, off their row: with their pages as they are they
    /// go to the window they were `over`, to a place among its tabs, or to a new one right there. A
    /// window's only ones take it along.
    fn let_go_off(&mut self, window: &mut MakoAppWindow, ids: &[u64], at: (i32, i32), over: Option<(HWND, Option<usize>)>) {
        if let Some((hwnd, Some(place))) = over {
            let tabs = self.lift_tabs(window, ids);
            self.shared.order(together::Order::Join { tabs, window: hwnd, kin: self.kin(), at: place });
            return;
        }
        let only = self.tabs.len() == ids.len();
        if only && window.is_maximized() {
            self.animate_next = true;
            self.relayout();
            return;
        }
        let place = self.place_at(window, at);
        if only {
            window.move_to(place);
            self.persist(window);
            return;
        }
        let tabs = self.lift_tabs(window, ids);
        self.open_with(window, tabs, Some(place));
    }

    /// Where a window as big as this one goes for its toolbar to be at `at` of the screen.
    fn place_at(&self, window: &MakoAppWindow, at: (i32, i32)) -> ScreenRect {
        let own = window.placed_rect().map(|r| (r.width, r.height)).or(self.prefs.window_rect.map(|r| (r.2, r.3)));
        let size = own.unwrap_or(((DEFAULT_SIZE.0 * self.scale) as i32, (DEFAULT_SIZE.1 * self.scale) as i32));
        let Some((area, scale)) = together::monitor_at(at) else {
            return ScreenRect::new(at.0, at.1, size.0, size.1);
        };
        // As big to the eye on a monitor of another scale.
        let ratio = scale / self.scale.max(0.1);
        let size = ((size.0 as f32 * ratio).round() as i32, (size.1 as f32 * ratio).round() as i32);
        together::under_pointer(at, size, area, scale)
    }

    /// What a page opens (the page at `from`) is a tab here.
    fn take_popup(&mut self, popup: web::Popup, from: String, front: bool) {
        let id = self.tabs.open(&popup.url, front);
        self.start_popup(id, popup, from);
    }

    fn start_popup(&mut self, id: u64, popup: web::Popup, from: String) {
        self.senders.insert(id, may_download::Sender::Page { url: from, tab: popup.tab });
        self.web.open_popup(id, popup);
    }

    /// What a page opens has a window of its own: as big as the page said, or as this one.
    fn open_popup_window(&self, window: &MakoAppWindow, popup: web::Popup, from: String) {
        let place = window.placed_rect().and_then(|own| {
            let (area, scale) = together::monitor_at((own.x + own.width / 2, own.y + own.height / 2))?;
            Some(match popup.size {
                Some(size) => popups::place(size, self.bar_height(), own, area, if self.is_app() { APP_MIN } else { MIN_SIZE }, scale),
                None => together::beside(own, &[own], area, scale),
            })
        });
        self.shared.order(together::Order::Open(together::Opening {
            private: self.private,
            profile: self.profile.clone(),
            popup: Some(Box::new((popup, from))),
            place,
            app: self.popup_app(),
            ..Default::default()
        }));
    }

    /// A new window with `tabs` of this one, at `place` or a step from this one.
    fn open_with(&self, window: &MakoAppWindow, tabs: Vec<moving::Moving>, place: Option<ScreenRect>) {
        if tabs.is_empty() {
            return;
        }
        let place = place.or_else(|| {
            let own = window.placed_rect()?;
            let (area, scale) = together::monitor_at((own.x + own.width / 2, own.y + own.height / 2))?;
            Some(together::beside(own, &[own], area, scale))
        });
        self.shared.order(together::Order::Open(together::Opening { private: self.private, profile: self.profile.clone(), tabs, place, ..Default::default() }));
    }

    /// The floating tab while a tab is pulled off its row: in glass over this window, and in a
    /// window of its own out of it.
    fn show_ghost(&mut self, window: &MakoAppWindow) {
        if !self.torn_off() {
            self.hide_picture();
            return;
        }
        let Some(drag) = self.drag else {
            return;
        };
        let front = self.held_tabs(drag).first().and_then(|&id| self.tabs.get(id)).cloned();
        let Some(tab) = front else {
            return;
        };
        let inside = self.over.is_none() && RectF::new(0.0, 0.0, self.width as f32, self.height as f32).contains(drag.x, drag.y);
        let s = self.scale;
        let lifted = self.lifted_now();
        let (w, h) = lifted.map_or(((220.0 * s).round(), (32.0 * s).round()), |l| l.room);
        let pad = (glass::SHADOW_PAD * s * 0.5).round();
        let (cw, ch) = ((w + pad * 2.0) as usize, (h + pad * 2.0) as usize);
        self.ghost_pixels.resize(cw * ch, 0);
        let palette = self.tokens_on(self.ghost_layer.as_ref().filter(|_| inside && lifted.is_none()));
        let icon = self.icons.get(&tab.id).cloned();
        let label = tab.label(self.strings().new_tab);
        if let Some(look) = lifted {
            let page = self.previews.get(&tab.id);
            self.scene.draw_lifted(&mut self.ghost_pixels, cw, ch, RectF::new(pad, pad, w, h), look, &label, icon.as_ref(), page, &palette, s);
        } else {
            self.scene.draw_ghost(&mut self.ghost_pixels, cw, ch, RectF::new(pad, pad, w, h), &label, scene::Badge::Tab(icon.as_ref()), !inside, &palette, s);
        }
        // Over another window's tabs it hangs under the pointer: where it would go stays in sight.
        let below = if self.over.is_some_and(|(_, place)| place.is_some()) { h * 0.5 + 18.0 * s } else { 0.0 };
        let at = (drag.x - w * 0.5 - pad, drag.y - h * 0.5 - pad + below);
        if !inside {
            self.show_aloft(window, at, (cw as u32, ch as u32));
            return;
        }
        self.aloft = None;
        let panel = RectF::new(at.0 + pad, at.1 + pad, w, h);
        let canvas = RectF::new(at.0, at.1, cw as f32, ch as f32);
        let glass = lifted.is_none().then(|| glass::panel_glass(panel, canvas, h * 0.5));
        let animated = lifted.is_none() && !self.reduced_motion();
        if let Some(layer) = self.ghost_layer.as_mut() {
            layer.set_animated(animated);
            let _ = layer.show_panel(at.0 as i32, at.1 as i32, cw as u32, ch as u32, &self.ghost_pixels, glass);
            self.ghost_shown = true;
        }
    }

    /// The picture just drawn goes out of the window, with its corner at `at` as seen from it.
    fn show_aloft(&mut self, window: &MakoAppWindow, at: (f32, f32), size: (u32, u32)) {
        self.hide_layer();
        if !self.aloft.as_ref().is_some_and(|aloft| aloft.fits(size.0, size.1)) {
            self.aloft = aloft::Aloft::new(size.0, size.1);
        }
        let at = window.client_to_screen(at.0, at.1);
        if let Some(aloft) = self.aloft.as_mut() {
            aloft.show(at, &self.ghost_pixels);
        }
    }

    /// What is held is let go, or back in its row: nothing floats, and no other window waits for it.
    fn hide_ghost(&mut self) {
        if let Some((hwnd, _)) = self.over.take() {
            together::held_over(hwnd, None);
        }
        if self.groups.onto.take().is_some() {
            self.damage.mark(Damage::Redraw);
        }
        self.hide_picture();
    }

    fn hide_picture(&mut self) {
        self.aloft = None;
        self.hide_layer();
    }

    fn hide_layer(&mut self) {
        if std::mem::take(&mut self.ghost_shown)
            && let Some(layer) = self.ghost_layer.as_mut()
        {
            layer.hide();
        }
    }

    fn zoom(&mut self, window: &mut MakoAppWindow, how: Option<bool>) {
        if self.reader_zoom(window, how) {
            return;
        }
        let Some(tab) = self.tabs.active().filter(|t| !is_own_page(&t.url)) else {
            return;
        };
        let (id, url) = (tab.id, tab.url.clone());
        let now = self.zoom_of(&url);
        let next = how.map_or(1.0, |up| zoom_step(now, up));
        self.store_zoom(&url, next);
        self.web.set_zoom(id, next);
        self.persist(window);
    }

    fn store_zoom(&mut self, url: &str, zoom: f64) {
        if self.keep_app_zoom(zoom) {
            return;
        }
        let default = self.prefs.settings.page_zoom;
        self.prefs.settings.edit_site(url, |site| {
            site.zoom = ((zoom - default).abs() > 0.001).then_some(zoom);
        });
    }

    fn add_to_reading_list(&mut self) {
        if let Some(tab) = self.tabs.active() {
            let (url, title) = (tab.url.clone(), tab.title.clone());
            self.read_later(&url, &title);
        }
    }

    fn read_later(&mut self, url: &str, title: &str) {
        let now = now_secs();
        if !self.library.in_reading_list(url) {
            self.change_reading_list(|library| {
                library.add_to_reading_list(url, title, now);
            });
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
            self.end_naming(true);
            self.side_leaves_keyboard();
            self.blur_address();
            window.take_keyboard_focus();
            self.picture_overview();
        }
        self.sync_front();
        self.damage.mark(Damage::Full);
    }

    /// Asks for a picture of each page the overview shows.
    fn picture_overview(&mut self) {
        for tab in self.tabs.all() {
            if !is_own_page(&tab.url) {
                self.web.capture(tab.id);
            }
        }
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

    /// How much of the history may go, to choose from.
    fn history_choices(&self) -> menus::Builder {
        menus::clear_history_menu(self.strings(), self.today())
    }

    fn today(&self) -> menus::Today {
        let (now, offset) = (now_secs(), self.library.utc_offset);
        menus::Today { now, began: shell_core::sonari::library::local_day(now, offset) * 86_400 - offset }
    }

    /// Whether `(x, y)` is on what hangs over the window: what is under it neither lights up nor
    /// answers.
    fn is_covered(&self, x: f32, y: f32) -> bool {
        self.popover_panel.is_some_and(|p| p.contains(x, y))
    }

    /// The page in tab `id` asked for `kind`, whatever the answer: it is shown by its address.
    fn permission_seen(&mut self, id: u64, kind: PermissionKind) {
        let kinds = self.asked.entry(id).or_default();
        if !kinds.contains(&kind) {
            kinds.push(kind);
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    /// Says `words` in the address field for a moment.
    fn say(&mut self, words: &'static str) {
        self.notice = Some((words, Instant::now()));
        self.mark_chrome();
    }

    fn email_link(&self) {
        if let Some(tab) = self.tabs.active().filter(|t| !is_own_page(&t.url)) {
            let subject = encode_query(&tab.title).replace('+', "%20");
            let body = encode_query(&tab.url).replace('+', "%20");
            opener::open(&format!("mailto:?subject={subject}&body={body}"));
        }
    }

    fn run(&mut self, window: &mut MakoAppWindow, command: Command) {
        if self.is_settings() {
            return self.run_in_prefs(window, command);
        }
        if self.run_in_app(window, command) {
            return;
        }
        if self.is_locked() && !matches!(command, Command::NewWindow | Command::NewPrivateWindow | Command::Settings) {
            return;
        }
        let active = self.tabs.active_id();
        match command {
            Command::FocusAddress => self.focus_address(window),
            Command::NewTab => self.new_tab(window),
            Command::NewWindow => self.open_window(self.private),
            Command::NewPrivateWindow => self.open_window(true),
            Command::CloseTab => {
                if let Some(id) = active {
                    self.close_tab(window, id);
                }
            }
            Command::ReopenTab => self.reopen_tab(window),
            Command::NewGroup => self.new_group(window, &[]),
            Command::DeleteGroup => {
                if let Some(id) = self.tabs.group() {
                    self.ask_delete_group(window, id);
                }
            }
            Command::NextGroup => self.step_group(window, 1),
            Command::PreviousGroup => self.step_group(window, -1),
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
                    self.reload_tab(id);
                    // The arrow turns once as the page goes again.
                    if !self.reduced_motion() {
                        self.reload_spun = Some(Instant::now());
                        self.mark_chrome();
                    }
                }
            }
            Command::ReloadAnew => {
                if let Some(id) = active.filter(|&id| self.web.has_page(id) && !self.shows_copy(id)) {
                    self.web.reload_anew(id);
                } else {
                    self.run(window, Command::Reload);
                }
            }
            Command::Reader => {
                if !self.toggle_reader() {
                    self.run(window, Command::ReloadAnew);
                }
            }
            Command::Stop => {
                if let Some(id) = active {
                    self.web.stop(id);
                }
            }
            Command::Back => {
                if self.favorites_step(window, false) {
                    return;
                }
                if let Some(id) =
                    active.filter(|&id| self.tabs.get(id).is_some_and(|t| t.can_back))
                {
                    match self.shows_copy(id) {
                        true => self.web.back_over(id),
                        false => self.web.back(id),
                    }
                }
            }
            Command::Forward => {
                if self.favorites_step(window, true) {
                    return;
                }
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
            Command::Find => match self.surface() {
                Surface::Web => self.open_find(window),
                _ => self.search_own_page(window),
            },
            Command::FindNext => self.find_step(true),
            Command::FindPrevious => self.find_step(false),
            Command::Print => {
                if let Some(id) = active {
                    self.web.print(id);
                }
            }
            Command::SaveAs => {
                if let Some(id) = active {
                    self.saving = self.tabs.get(id).map(|tab| (id, tab.url.clone()));
                    self.web.save_as(id);
                }
            }
            Command::Settings => self.open_settings_at(window, None),
            Command::AddFavorite => self.star(true),
            Command::ShowFavorites => self.show_favorites(window, shell_core::sonari::library::TOP),
            Command::AddReadingList => self.add_to_reading_list(),
            Command::ToggleSidebar => self.turn_sidebar(window, None),
            Command::ShowHistory => self.turn_sidebar(window, Some(SidebarList::History)),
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
            Command::WebInspector => self.inspect(None),
            Command::Console => self.inspect(Some(inspector::Show::Console)),
            Command::PageResources => self.inspect(Some(inspector::Show::Resources)),
            Command::PickElement => self.inspect(Some(inspector::Show::Pick)),
            Command::RecordTimeline => self.inspect(Some(inspector::Show::Record)),
            Command::Responsive => self.toggle_responsive(window),
            Command::PageSource => {
                if let Some(tab) = self.page_in_front().and_then(|id| self.tabs.get(id)) {
                    self.act(window, Action::ViewSource(tab.url.clone()));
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
        // Chosen in a menu that was open as the window locked.
        if self.is_locked() {
            return;
        }
        match action {
            Action::NewTab => self.new_tab(window),
            Action::NewWindow => self.open_window(self.private),
            Action::NewPrivateWindow => self.open_window(true),
            Action::SwitchProfile(profile) => self.switch_profile(window, profile),
            Action::ManageProfiles => self.open_settings(window, Pane::Profiles),
            Action::ProfileWindow(profile) => {
                self.shared.order(together::Order::Open(together::Opening { profile, ..Default::default() }));
            }
            Action::MoveToNewWindow(id) => {
                let tabs = self.lift_tabs(window, &[id]);
                self.open_with(window, tabs, None);
            }
            Action::MergeWindows => self.shared.order(together::Order::Merge { window: window.hwnd() }),
            Action::ReopenTab => self.run(window, Command::ReopenTab),
            Action::Reload(id) => self.reload_tab(id),
            Action::Duplicate(id) => {
                if let Some(url) = self.tabs.get(id).map(|t| t.url.clone()) {
                    if self.is_behind(id) {
                        self.bring_tab(window, id, true);
                    }
                    // Beside the one it is a copy of, as in Safari.
                    match self.tabs.index_of(id) {
                        Some(at) => self.open_tab_at(window, &url, at + 1, true),
                        None => _ = self.open_tab(window, &url, true),
                    }
                }
            }
            Action::Pin(id, on) => {
                if let Some(set) = self.tabs.group_of(id) {
                    self.tabs.within(set, |tabs| tabs.set_pinned(id, on));
                }
                self.relayout();
                self.persist(window);
            }
            Action::Unstack(id) => {
                self.tabs.take_out(id);
                self.animate_next = true;
                self.relayout();
                self.persist(window);
            }
            Action::Mute(id, on) => {
                self.web.set_muted(id, on);
                if let Some(tab) = self.tabs.get_mut(id) {
                    tab.muted = on;
                }
            }
            Action::Media(id, spot, act) => self.web.media_act(id, &spot, act),
            Action::App(act) => self.app_act(window, act),
            Action::CopyLink(id) => self.copy_link(id),
            Action::CloseTab(id) => self.close_tab(window, id),
            Action::CloseOthers(id) => {
                let (others, _) = self.set_mates(id);
                if let Some(set) = self.tabs.group_of(id) {
                    self.tabs.within(set, |tabs| tabs.index_of(id).map(|n| tabs.select(n)));
                }
                self.close_many(window, others);
            }
            Action::CloseRight(id) => {
                let (_, after) = self.set_mates(id);
                self.close_many(window, after);
            }
            Action::ShowAllTabs => self.toggle_overview(window),
            Action::Download(id, part) => self.download_part(window, id, part),
            Action::ZoomTo(percent) => self.zoom_to(window, percent),
            Action::Run(command) => self.run(window, command),
            Action::ReadOn(theme) => self.read_on(window, theme),
            Action::ReadIn(font) => self.read_in(window, font),
            Action::SiteSettings => self.toggle_site_panel(window),
            Action::PrivacyReport => self.open_report(window),
            Action::SitePermission(kind, value) => self.permit_site(window, kind, value),
            Action::Settings => self.open_settings_at(window, None),
            Action::Extension(action) => self.extension_act(window, action),
            Action::ToggleSidebar => self.turn_sidebar(window, None),
            Action::Groups(action) => self.group_act(window, action),
            Action::ToggleFavoritesBar => self.run(window, Command::ToggleFavoritesBar),
            Action::ToggleStatusBar => self.run(window, Command::ToggleStatusBar),
            Action::TrackersHere => self.toggle_trackers_here(window),
            Action::Translate(act) => self.translate_act(window, act),
            Action::ClearHistory => {
                self.library.clear_history();
                self.history_selected.clear();
                self.write_library();
                self.forget_copies(None);
                self.forget_left(window, None);
                self.clear_privacy(None);
                self.web.clear_browsing_data(None);
                self.favicons.clear();
                self.forget_form_entries(None);
            }
            Action::Widgets(command) => self.widget_command(window, command),
            Action::ClearHistorySince(since) => {
                self.library.remove_since(since);
                self.history_selected.clear();
                self.write_library();
                self.forget_copies(Some(since));
                self.forget_left(window, Some(since));
                self.clear_privacy(Some(since));
                self.web.clear_browsing_data(Some(since));
                self.forget_form_entries(Some(since));
            }
            Action::ToggleFavorite => {
                let known = self.tabs.active().and_then(|t| self.library.favorite_of(&t.url)).map(|b| b.id);
                match known {
                    Some(id) => self.delete_favorite(id),
                    None => self.star(true),
                }
            }
            Action::Favorite(action) => self.favorite_act(window, action),
            Action::Line(act, id) => self.act_on_line(window, act, &id),
            Action::Pref(key, n) => self.pick_pref(window, key, n),
            Action::SheetFolder(n) => self.pick_sheet_folder(n),
            Action::SheetLogin(n) => self.pick_sheet_login(n),
            Action::ShowFavorites => self.run(window, Command::ShowFavorites),
            // Answered where the menu closes.
            Action::PageCommand(_) | Action::PickOption(_) => {}
            Action::OpenLinkInTab(url) => {
                // In the back, as Safari's, unless new tabs are set to come forward.
                let forward = self.settings().new_tab_comes_forward;
                self.open_tab(window, &url, forward);
            }
            Action::OpenLinkInWindow(url) => self.open_window_at(self.private, Some(&url)),
            Action::ReadLater { url, title } => self.read_later(&url, &title),
            Action::CopyText(text) => {
                use mako_ui::widgets::text_field::Clipboard;
                crate::app_kit::clipboard::SystemClipboard.set_text(&text);
            }
            Action::SearchFor(words) => {
                let url = self.search_for(&words);
                self.open_tab(window, &url, true);
                self.after_switch(window);
            }
            Action::ViewSource(page) => {
                self.open_tab(window, &format!("view-source:{page}"), true);
                self.after_switch(window);
            }
            Action::Inspect(x, y) => self.inspect(Some(inspector::Show::Element(x, y))),
            // Told to it already.
            Action::InspectorItem(_) => {}
            Action::EmptyCaches => self.web.empty_caches(),
            Action::EngineTools => self.engine_tools(),
            Action::Viewport(change) => self.viewport_action(window, change),
            Action::SayItIs(agent) => {
                self.prefs.settings.user_agent = agent;
                self.settings_changed(window);
                self.run(window, Command::Reload);
            }
            Action::PageBack => self.run(window, Command::Back),
            Action::PageForward => self.run(window, Command::Forward),
            Action::PageReload => self.run(window, Command::Reload),
            Action::RestartToUpdate => self.ask_restart(window),
            Action::AddToReadingList => self.add_to_reading_list(),
            Action::EmailLink => self.email_link(),
            Action::EmailAddress(url) => opener::open(&format!("mailto:?body={}", encode_query(&url).replace('+', "%20"))),
            Action::UsePicture(source, want) => self.use_picture(&source, want),
            Action::Open { url, new_tab } => self.open_entry(window, &url, new_tab),
            Action::RemoveReading(n) => {
                if let Some(url) = self.library.reading_list.get(n).map(|r| r.url.clone()) {
                    self.change_reading_list(|library| library.remove_from_reading_list(&url));
                }
            }
            Action::MarkRead(n) => {
                if let Some(url) = self.library.reading_list.get(n).map(|r| r.url.clone()) {
                    self.change_reading_list(|library| library.mark_read(&url));
                }
            }
            Action::RemoveVisit(url) => {
                self.library.remove_visit(&url);
                self.touch_library();
                self.privacy_follow_history();
            }
        }
        self.damage.mark(Damage::Full);
    }

    fn take_notes(&mut self, window: &mut MakoAppWindow) {
        self.notices_heard();
        self.weigh_tabs(false);
        self.sleep_idle_tabs();
        self.close_old_tabs(window);
        self.lock_answered(window);
        self.preload_top();
        self.keep_articles();
        self.waited_enough(window);
        if let Some(appearance) = self.look.changed() {
            self.mako_changed(window, appearance);
        }
        self.extension_ready(window);
        self.monitor_arrived();
        self.live_arrived();
        self.space_arrived();
        self.follow_updates();
        self.follow_packs();
        self.web.rest_translator();
        if self.file_icons.arrived() {
            self.list_dirty = true;
            self.damage.mark(Damage::Full);
        }
        if let Some(outcome) = self.importer.take() {
            self.imported(outcome);
            self.shared.order(together::Order::Library { from: window.hwnd() });
        }
        // History is written now and then, never on every page.
        if (self.library_dirty || self.privacy.dirty) && self.last_save.elapsed() >= SAVE_EVERY {
            self.save_library();
        }
        // The wallpaper came, or the glass is ready: the Start Page puts it under itself.
        if self.start_backdrop.is_none() || self.start_wanted.as_ref().is_some_and(|key| self.backdrops.has(key)) {
            self.start_due = true;
            if self.surface() == Surface::Start {
                self.damage.mark(Damage::Full);
            }
        }
        self.identity_arrived(window);
        if let Some(list) = self.fetcher.take() {
            self.engine_lines = list;
            if self.field_focused {
                self.refresh_suggestions();
            }
        }
        for note in self.web.take_notes() {
            let front = self.tabs.active_id();
            self.start_due = true;
            match note {
                Note::Engine(ok) => {
                    self.engine_failed = !ok;
                    self.damage.mark(Damage::Full);
                }
                Note::Failed { id } => {
                    self.retry_failed(window, id, shell_core::sonari::downloads::Stopped::Unknown);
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
                    self.forms_page_changed(id);
                    self.identity_tab_closed(id);
                    self.asked.remove(&id);
                    self.told.remove(&id);
                    if self.site_panel.as_ref().is_some_and(|p| p.tab == id) {
                        self.close_site_panel();
                    }
                    if self.translation.card.as_ref().is_some_and(|card| card.tab == id) {
                        self.close_translate_card();
                    }
                    if self.find.as_ref().is_some_and(|b| b.tab == id) {
                        self.close_find(window, false);
                    }
                    if self.status.as_ref().is_some_and(|(tab, _)| *tab == id) {
                        self.status = None;
                        self.list_dirty = true;
                    }
                    // What failed there stays until the page comes: under it is only the engine's.
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.loading = true;
                    }
                    if Some(id) == front {
                        self.progress.start();
                        self.mark_chrome();
                    }
                }
                Note::Finished { id, ok, status, http } => {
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
                    if self.retry_finished(window, id, ok, status) {
                        continue;
                    }
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.loading = false;
                    }
                    if Some(id) == front {
                        self.progress.finish();
                        self.mark_chrome();
                    }
                    if ok {
                        self.article_came(id);
                        self.page_done(id);
                    }
                    if !ok && offline::did_not_come(status) && self.show_copy(id) {
                        continue;
                    }
                    self.load_ended(id, ok, status, http);
                    // What it wrote as it loaded may be its article.
                    if ok {
                        self.look_for_article(id, 0);
                        self.look_again_for_tongue(id);
                    }
                }
                Note::Source { id, url } => {
                    let url = self.own_address(id, url);
                    // A page came: what it brings from now on is its own doing.
                    if site_key(&url).is_some() {
                        self.senders.remove(&id);
                    }
                    let zoom = self.zoom_of(&url);
                    self.web.set_zoom(id, zoom);
                    if !self.private && !self.is_app() && !self.retries.contains_key(&id) {
                        let title = self
                            .tabs
                            .get(id)
                            .map(|t| t.title.clone())
                            .unwrap_or_default();
                        let typed = self.typed_next.remove(&id);
                        self.library.record_visit_typed(&url, &title, now_secs(), typed);
                        self.privacy_visited(&url);
                        self.library_dirty = true;
                    }
                    if let Some(tab) = self.tabs.get_mut(id) {
                        let loads = tab.loading;
                        tab.url.clone_from(&url);
                        if !loads {
                            self.reader_page_moved(id, &url);
                            self.translation_page_moved(id);
                        }
                    }
                    if Some(id) == front {
                        self.sync_title(window);
                    }
                    self.mark_chrome();
                }
                Note::Title { id, title } => {
                    if Some(id) == front {
                        self.title_counts(window, &title);
                    }
                    if !self.private
                        && !self.is_app()
                        && let Some(url) = self.tabs.get(id).map(|t| t.url.clone())
                    {
                        self.library.retitle(&url, &title);
                        self.library_dirty = true;
                    }
                    // One of Sonari's own pages, over the page that says it, keeps its own name.
                    if let Some(tab) = self.tabs.get_mut(id).filter(|t| !is_own_page(&t.url)) {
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
                    let mods = crate::app_window::current_modifiers();
                    let asked = popups::Asked { user: popup.user, middle: popup.middle, size: popup.size };
                    let goes = popups::goes(asked, mods, self.settings());
                    let url = self.tabs.get(popup.tab).map(|t| t.url.clone()).unwrap_or_default();
                    let Some((popup, url)) = self.app_popup(window, popup, url) else {
                        continue;
                    };
                    // A page that waits in a group behind has it there, and stays behind with it.
                    let away = self.tabs.group_of(popup.tab).filter(|&set| set != self.tabs.group());
                    if goes == popups::Goes::Window && away.is_none() {
                        self.open_popup_window(window, popup, url);
                        continue;
                    }
                    let behind = goes == popups::Goes::Behind || away.is_some();
                    // It comes into the row as any other new tab does.
                    self.animate_next = away.is_none();
                    match away.and_then(|set| self.tabs.open_in(set, &popup.url)) {
                        Some(id) => self.start_popup(id, popup, url),
                        None => self.take_popup(popup, url, !behind),
                    }
                    self.relayout();
                    if !behind {
                        self.show_active(window);
                        self.blur_address();
                    }
                }
                Note::CloseAsked { id } => self.close_tab(window, id),
                Note::Leaves { url } => self.show_in_sonari(&url),
                Note::ToApp { app, url } => self.open_web_app(&app, Some(url)),
                Note::Notice(notice) => self.notice_came(*notice),
                Note::Focused { id } => {
                    if Some(id) == front {
                        self.commit_side(window);
                        self.blur_address();
                        self.side_leaves_keyboard();
                    }
                }
                Note::FullScreen { id, on } => {
                    let next = full_screen_after(self.full_screen, front, id, on);
                    if next != self.full_screen {
                        self.full_screen = next;
                        self.web.fills_display(next);
                        // The window fills the display too, and the menu bar and the Dock there
                        // step aside; going out, it is put back as it was.
                        window.set_full_screen(next.is_some());
                        self.relayout();
                    }
                }
                Note::Key { vk: key, mods } => {
                    if leaves_full_screen(key, mods) {
                        if let Some(id) = self.full_screen {
                            self.web.exit_full_screen(id);
                        }
                    } else if self.reader_key(key, mods) {
                        // Back from the Reader to the page.
                    } else if let Some(command) = command_for(key, mods) {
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
                                self.icons_seen += 1;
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
                    if self.tabs_aside() {
                        self.damage.mark(Damage::Full);
                    }
                }
                Note::Works { id, works } => {
                    self.rest.said(id, works, Instant::now());
                    self.sleep_idle_tabs();
                }
                Note::Zoom { id, zoom } => {
                    if let Some(url) = self.tabs.get(id).map(|t| t.url.clone())
                        && (self.zoom_of(&url) - zoom).abs() > 0.001
                    {
                        self.store_zoom(&url, zoom);
                        self.persist(window);
                    }
                }
                Note::Weighed(weights) => self.tabs_weighed(weights),
                Note::Preview { id, image } => {
                    // The tab may have closed or left while it was decoded.
                    if let Some(image) = image.filter(|_| self.tabs.get(id).is_some()) {
                        self.previews.insert(id, image);
                    }
                    if self.card.is_some_and(|c| c.open) {
                        self.card_dirty = true;
                    }
                    self.bar.picture_came(id);
                    if self.overview {
                        self.damage.mark(Damage::Full);
                    }
                }
                Note::Status { id, text } => {
                    self.status = (!text.is_empty()).then_some((id, text));
                    self.list_dirty = true;
                    self.mark_chrome();
                }
                Note::PermissionSeen { id, kind } => self.permission_seen(id, kind),
                Note::SiteCookies { id, count } => self.site_counted(id, count),
                Note::SiteCleared { id } => self.site_cleared(id),
                Note::SiteKeeps { site, cookies, bytes } => self.site_keeps(&site, cookies, bytes),
                Note::SiteEmptied { site } => self.site_emptied(&site),
                Note::EverySite(sites) => self.every_site_keeps(sites),
                Note::FindCount { id, count, active } => {
                    if let Some(bar) = self.find.as_mut().filter(|b| b.tab == id) {
                        bar.count = count;
                        bar.active = active;
                        self.list_dirty = true;
                        self.mark_chrome();
                    }
                }
                // A page nobody sees asks nothing of the person.
                Note::Ask(ask) if self.retries.contains_key(&ask.tab) => self.web.answer(ask.request, dialog::Answer::Cancel),
                Note::Ask(ask) => self.ask(window, ask),
                Note::Extensions(list) => self.extensions_listed(list),
                Note::Warns { id } => self.set_failed(id, None),
                Note::Began { id, failed } => {
                    let url = self.engine_url(id).filter(|_| failed);
                    let failed = url.map(|url| errors::Failed::coming(&url, self.errors.get(&id)));
                    self.set_failed(id, failed);
                    self.privacy_page_began(id);
                    self.reader_page_began(id);
                    self.translation_page_began(id);
                }
                Note::Built { id } => {
                    self.look_for_article(id, 0);
                    self.look_for_tongue(id, 0);
                    self.web.hear_media(id);
                }
                Note::Reader { id, can, open } => self.reader_said(id, can, open),
                Note::Translation { id, told } => self.translation_said(id, told),
                Note::Blocked { id, what: Blocked::Tracker(host) } => self.tracker_stopped(id, &host),
                Note::Blocked { id, what: Blocked::Ad } => self.ad_stopped(id),
                Note::Guarding { on, .. } => self.guarding_changed(on),
                Note::Store { id, message } => self.store_message(id, &message),
                Note::Page { id, source, message } => self.page_message(window, id, &source, &message),
                Note::ExtensionDeaf(id) => self.open_extension_options(window, &id),
                Note::OverlayClosed | Note::OverlaySize { .. } | Note::OverlayTabs(_) | Note::ClickHeard { .. } => {}
                Note::Inspector { id, ask } => self.inspector_asked(window, id, ask),
                Note::InspectorSaid { .. } | Note::InspectorTold { .. } | Note::InspectorFocused { .. } | Note::InspectorGone { .. } => {}
                Note::ExtensionAdded { id, folder } => self.extension_added(&id, &folder),
                Note::ExtensionFailed => self.extension_refused(),
                Note::Copied => self.article_kept(),
                Note::ContextMenu { request, tab, items, target } => self.page_menu_asked(window, request, tab, items, target),
                Note::Media { ask, found, last, .. } => self.media_said(window, ask, found, last),
                Note::MediaDone { id, act, done, picture } => self.media_done(id, act, done, &picture),
                Note::MediaBack { id } => self.media_back(id),
                // Chosen in the menu: it is not asked about when it comes.
                Note::MediaKept { id, url } => self.saving = Some((id, url)),
                Note::AppEmptied { id, site } => self.app_emptied(&id, site),
                Note::Offer { id, head, manifest } => self.offer_came(id, &head, &manifest),
                Note::OfferIcon { id, url, bytes } => self.offer_icon_came(id, &url, bytes),
                Note::Picture { source, want, picture, .. } => self.picture_read(window, &source, want, picture),
                Note::OpenApp { id, uri, origin } => self.open_app_asked(window, id, uri, origin),
                Note::Beside { url, front } => self.open_beside(window, &url, front),
                Note::PopupBlocked => {
                    self.say(self.strings().popup_blocked);
                }
                Note::Crashed { id, engine } => {
                    if engine {
                        // Every page went with the engine (each says so): the first word restarts
                        // it, and every tab loads again when it is looked at. The others' words
                        // come for pages already let go.
                        if self.web.has_made_page(id) {
                            self.engine_lost();
                        }
                    } else if self.retries.contains_key(&id) {
                        self.retry_failed(window, id, shell_core::sonari::downloads::Stopped::Unknown);
                    } else {
                        self.reload_tab(id);
                    }
                    if Some(id) == front {
                        self.say(self.strings().page_crashed);
                    }
                }
                Note::DownloadStarted { key, page, url, path, total } => self.download_started(window, key, page, &url, &path, total),
                Note::DownloadProgress { key, received } => self.download_progress(window, key, received),
                Note::DownloadState { key, state } => self.download_changed(window, key, state),
                Note::DownloadMoved { key, path } => self.download_moved(window, key, &path),
                Note::DownloadElsewhere { key } => self.download_elsewhere(window, key),
                Note::DownloadRefused { page } => {
                    self.close_empty(window, page);
                    self.retry_failed(window, page, shell_core::sonari::downloads::Stopped::Unknown);
                }
                Note::Coming { id, request, page, url } => self.may_download(window, may_download::Coming { request, tab: id, page, file: url }),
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
                Note::Cursor => {
                    // Put up at once: a film hides the cursor with the mouse still.
                    if self.surface() == Surface::Web && self.web.cursor().is_some() {
                        window.show_cursor(<Self as crate::app_window::AppWindowHandler>::cursor_shape(self));
                    }
                }
                Note::EnvironmentMade(_) | Note::PageMade { .. } | Note::CursorSaid { .. } => {}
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
        // Safari's tab bar has nothing turning in it.
        !self.on_bar() && self.tabs.all().iter().any(|t| t.loading && !is_own_page(&t.url))
    }

    fn needs_animation(&self) -> bool {
        self.pill.moving()
            || self.glide.moving()
            || self.forms.moving()
            || self.identity.moving()
            || self.reload_spun.is_some()
            || self.star_at.is_some()
            || self.drag_scroll().is_some()
            || self.spinning()
            || self.chrome_anim.is_animating()
            || self.progress.shown
            || self.notice.is_some()
            || self.reader.tells.telling()
            || self.adder.moving()
            || self.site_panel.as_ref().is_some_and(|p| p.flip.is_moving())
            || self.translation.card.as_ref().is_some_and(translate_card::Card::moving)
            || self.buttons.is_moving()
            || self.transitions.moving()
            || self.web.tells_later()
            || self.bar.moving()
            || self.ext_buttons.moving()
            || self.prefs_turning()
            || self.prefs_nav.moving()
            || self.fade.moving()
            || self.drop_lens.value != self.drop_lens.target
            || self.drop_lens.velocity != 0.0
            || self.card.is_some_and(|c| !c.open)
            || self.privacy.moving()
            || self.welcome.moving()
            || self.private_page.moving()
            || self.editing.as_ref().is_some_and(widgets::editing::Editing::moving)
    }

    fn step(&mut self, now: Instant) {
        let dt = self
            .last_tick
            .map_or(1.0 / 120.0, |last| now.duration_since(last).as_secs_f32().min(0.05));
        self.last_tick = Some(now);
        if self.prefs_nav.moving() {
            self.step_prefs(dt);
        }
        if self.transitions.moving() {
            let motion = mako_ui::motion::MotionPreference::from_reduced(self.reduced_motion());
            // Only tabs gliding in their row: only the chrome is drawn again, the page stays.
            let sliding = self.transitions.sliding();
            self.transitions.step(dt, motion);
            self.lay_out(true);
            // The page held at its size while a bar slid takes its place once all is still.
            let released = !self.transitions.moving() && self.hold.take().is_some();
            if sliding || released {
                self.place_page();
                // Until all is still (the tabs settle a little after the bar) things only move.
                let moving = self.transitions.moving();
                self.damage.mark(if moving { Damage::Slide } else { Damage::Full });
            } else {
                self.mark_chrome();
            }
        }
        self.step_glide(dt);
        self.step_bar(dt);
        self.step_extension_buttons(dt);
        if self.privacy.step(dt) {
            self.list_dirty = true;
        }
        if self.welcome.moving() {
            self.step_welcome(now);
        }
        if self.private_page.moving() {
            self.private_page.step(dt);
            self.damage.mark(Damage::Widgets);
        }
        if self.pill.moving() {
            self.pill.step(dt);
            self.list_dirty = true;
        }
        if let Some(card) = self.card.as_mut()
            && !card.open
            && card.since.elapsed() >= drops_view::CARD_DWELL
        {
            card.open = true;
            let id = card.tab;
            self.card_dirty = true;
            self.card_picture(id);
        }
        if self.drop_lens.value != self.drop_lens.target || self.drop_lens.velocity != 0.0 {
            // Viscous, as the Dock's glass: up quickly, back without a bounce.
            self.drop_lens.step(dt, tidal_glass::math::SpringParams { stiffness: 420.0, damping: 38.0 });
            self.mark_chrome();
        }
        if self.forms.moving() {
            self.forms.step(dt);
        }
        if self.identity.moving() {
            self.identity.step(dt);
        }
        if let Some(at) = self.star_at {
            if at.elapsed() >= favorites::STAR_POP {
                self.star_at = None;
            }
            self.mark_chrome();
        }
        self.scroll_dragging(dt);
        self.step_editing(dt, now);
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
        if self.reader.tells.step(now) {
            self.mark_chrome();
        }
        if self.adder.moving() {
            self.step_adder(dt, now);
        }
        if let Some(panel) = self.site_panel.as_mut().filter(|p| p.flip.is_moving()) {
            self.list_dirty |= panel.flip.step(now, panel.reads);
        }
        self.step_translate_card(dt);
        if !self.needs_animation() {
            self.last_tick = None;
        }
    }

    /// The tab overview is beside the sidebar, whose Tab Groups can be gone through in it.
    fn overview_area(&self) -> RectF {
        let page = self.layout.page;
        RectF::new(page.x, page.y, self.layout.width - page.x, page.height)
    }

    fn overview_geom(&self) -> OverviewGeom {
        overview_geometry(self.overview_area(), self.scale, self.tabs.len(), self.overview_scroll)
    }

    /// The sidebar's lines: the window's tabs, the Tab Groups, then the saved lists, the one
    /// open with its items under it (History grouped by day).
    fn sidebar_lines(&self) -> Vec<SideLine> {
        let t = self.strings();
        let line = |row, entry: Entry, glyph: Option<Sign>| SideLine {
            row,
            entry,
            glyph,
            selected: false,
            expanded: false,
            depth: 0,
        };
        let header = |title: &str| line(SideRow::Header, Entry::new(title, ""), None);
        let mut lines = self.group_lines();
        lines.push(header(t.sidebar_saved));
        for (list, title, mark) in [
            (SidebarList::Bookmarks, t.sidebar_bookmarks, Icon::Book),
            (SidebarList::ReadingList, t.sidebar_reading_list, Icon::Glasses),
            (SidebarList::History, t.sidebar_history, Icon::Clock),
        ] {
            let open = self.sidebar_list == Some(list);
            let mut l = line(SideRow::Saved(list), Entry::new(title, ""), Some(Sign::Mark(mark)));
            l.expanded = open;
            lines.push(l);
            if !open {
                continue;
            }
            let empty = match list {
                SidebarList::Bookmarks => self.library.favorites.is_empty(),
                SidebarList::ReadingList => self.library.reading_list.is_empty(),
                SidebarList::History => self.library.history.is_empty(),
            };
            if empty {
                lines.push(line(SideRow::Nothing, Entry::new(t.sidebar_empty, ""), None));
            }
            match list {
                SidebarList::Bookmarks => {
                    self.favorite_lines(&self.library.favorites, 0, &mut lines);
                    lines.push(line(SideRow::AllFavorites, Entry::new(t.fav_show_all, ""), Some(Sign::Mark(Icon::Book))));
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
                    lines.push(line(SideRow::AllHistory, Entry::new(t.history_show_all, ""), Some(Sign::Mark(Icon::Clock))));
                    if !self.library.history.is_empty() {
                        lines.push(line(SideRow::ClearHistory, Entry::new(t.clear_history, ""), Some(Sign::Letter(cup::TRASH))));
                    }
                }
            }
        }
        lines
    }

    /// The url of a sidebar item.
    fn side_url(&self, list: SidebarList, n: usize) -> Option<String> {
        match list {
            // Its lines go by the favorite itself, wherever it is.
            SidebarList::Bookmarks => None,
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
                self.icons_seen += 1;
            }
        }
        geom
    }

    /// The page a line of the History page is for.
    fn history_line_url(&self, item: history_page::HistoryItem) -> Option<String> {
        let history_page::HistoryItem::Line(n, _) = item else {
            return None;
        };
        let line = self.history_listing.lines.get(n)?;
        history_page::chosen(line, &self.library.history).map(|(url, _)| url)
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
                let at = (g.clear.x, g.clear.bottom());
                self.pending_menu = Some(self.history_choices().pending(at, AnchorPlacement::Below));
            }
            HistoryItem::CancelSelection => self.history_selected.clear(),
            HistoryItem::RemoveSelected => {
                for (url, day) in std::mem::take(&mut self.history_selected) {
                    self.library.remove_visit_on(&url, day);
                }
                self.write_library();
                self.privacy_follow_history();
            }
            HistoryItem::RemoveDay(day) => {
                self.library.remove_day(day);
                self.history_selected.retain(|(_, d)| *d != day);
                self.write_library();
                self.privacy_follow_history();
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
                        self.privacy_follow_history();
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

    /// The Downloads page laid out, with the files' own icons asked for once each.
    fn downloads_page_geom(&mut self) -> downloads_page::PageGeom {
        let side = (52.0 * self.scale).round() as u32;
        let there = |d: &&shell_core::sonari::downloads::Download| d.state == DownloadState::Completed && !d.missing;
        self.file_icons.ask(self.library.downloads.items.iter().filter(there).map(|d| d.path.clone()), side);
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

    /// Memory Saver: tabs left in the back long enough give their memory back, but for those at work
    /// there ([`work`]). How long each rests is counted all the time: from when it was last looked
    /// at, heard or busy.
    fn sleep_idle_tabs(&mut self) {
        let front = self.tabs.active_id();
        let now = Instant::now();
        // A download is the engine's page's own: none sleeps while one is coming.
        let minutes = self.prefs.settings.memory_saver.minutes().filter(|_| !self.library.downloads.any_active());
        let most = minutes.map(|minutes| Duration::from_secs(minutes * 60));
        let mut resting = Vec::new();
        for tab in self.tabs.everything() {
            if is_own_page(&tab.url) || self.asleep.contains(&tab.id) {
                continue;
            }
            if Some(tab.id) == front
                || tab.playing_audio
                || tab.loading
                || self.sheets.iter().any(|s| s.ask.tab == tab.id)
                || self.web.waits_for_answer(tab.id)
            {
                self.rest.used(tab.id, now);
            } else {
                resting.push(tab.id);
            }
        }
        // Its page goes, and all it held: the tab keeps its address, title and icon, and loads
        // again when it is looked at, as Chrome's Memory Saver does.
        for id in resting {
            if self.may_go(id, now, most) {
                self.rest.forget(id);
                self.lay_to_sleep(id);
            }
        }
    }

    /// Whether the page of tab `id` rested for `most` and nothing goes on in it. It is asked that when
    /// its time comes; [`Note::Works`] is the answer.
    fn may_go(&mut self, id: u64, now: Instant, most: Option<Duration>) -> bool {
        match self.rest.next(id, now, most) {
            work::Next::Stay => false,
            work::Next::Ask => !self.web.ask_work(id),
            work::Next::Sleep => true,
        }
    }

    /// The Start Page's area at its largest, from the page's own corner: no sidebar, no bars.
    fn start_whole(&self) -> RectF {
        let toolbar = if self.layout.has_chrome() { self.layout.toolbar.height } else { 0.0 };
        RectF::new(0.0, 0.0, self.width as f32, (self.height as f32 - toolbar).max(0.0))
    }

    /// Lays Sonari's own surfaces out again. While a bar slides (`moved`) the Start Page still
    /// shows the same.
    fn build_surfaces(&mut self, moved: bool) -> Surfaces {
        let surface = self.surface();
        let start = (surface == Surface::Start).then(|| {
            let mut data = self.surfaces.start.take().filter(|_| moved).map_or_else(
                || {
                    let data = self.start_data();
                    // The sites' own icons, kept from their visits.
                    self.seek_start_icons(&data);
                    data
                },
                |(data, _)| data,
            );
            let due = std::mem::take(&mut self.widgets_due);
            if self.editing.is_some() {
                self.rearrange(&mut data);
            } else if due && moved {
                self.refresh_views(&mut data);
            }
            let geom = self.start_geom(&data);
            (data, geom)
        });
        let private = (surface == Surface::Private).then(|| {
            let t = self.strings();
            private_page::geometry(&mut self.scene.text, t, self.layout.page, self.scale, self.lock.locked())
        });
        let overview = (surface == Surface::Overview).then(|| self.overview_geom());
        let sidebar = self.sidebar_geom();
        if let Some((geom, lines)) = &sidebar {
            for (line, rect) in lines.iter().zip(&geom.rows) {
                if line.glyph.is_none() && rect.bottom() > geom.list.y && rect.y < geom.list.bottom() {
                    self.seek_icon(&line.entry.url);
                }
            }
        }
        for n in 0..self.layout.favorites.len() {
            if let Some(url) = self.library.favorites.get(n).map(|b| b.url.clone()) {
                self.seek_icon(&url);
            }
        }
        let prefs = (surface == Surface::Settings).then(|| {
            self.prefs_surface(moved)
        });
        let downloads = (surface == Surface::Downloads).then(|| self.downloads_page_geom());
        let history = (surface == Surface::History).then(|| self.history_page_geom());
        let favorites = (surface == Surface::Favorites).then(|| self.favorites_page_geom());
        let error = self.front_error().cloned().map(|failed| {
            let t = self.strings();
            // While why is not known there is nothing to say.
            failed.why.map(|why| errors::geometry(&mut self.scene.text, t, why, &failed.what, self.layout.page, self.scale)).unwrap_or_default()
        });
        Surfaces {
            error,
            downloads,
            history,
            favorites,
            start,
            private,
            overview,
            sidebar,
            prefs,
            ready: true,
        }
    }

    /// Draws `dirty`, of what `damage` says changed. Whether the Start Page had to be drawn anew.
    fn render(&mut self, dirty: ScreenRect, damage: Damage) -> bool {
        let mut anew = false;
        let reload_turn = self.reload_turn();
        let drop_drag = self.drop_drag();
        // The held tab: how far it is drawn from its place in the row.
        let held_drag = match (self.drag.filter(|d| d.moved), self.held_x()) {
            (Some(d), Some(x)) if self.layout.mode != TabLayout::Drops => {
                self.layout.tabs.get(d.index).map(|r| (d.index, x - r.x))
            }
            (Some(d), _) => Some((d.index, d.dx)),
            _ => None,
        };
        let drag_torn = self.torn_off();
        let len = self.width.max(1) as usize * self.height.max(1) as usize;
        if self.frame.len() != len {
            self.frame.resize(len, 0);
        }
        let palette = self.palette();
        let dark = self.dark();
        let s = self.scale;
        let strings = self.strings();
        let surface = self.surface();
        let viewport = self.lay_responsive();
        let add_extension = self.store_page().is_some();
        if matches!(damage, Damage::Full | Damage::Slide) || !self.surfaces.ready {
            self.surfaces = self.build_surfaces(damage == Damage::Slide);
        }
        if self.widgets_due {
            self.renew_widgets();
        }
        let surfaces = std::mem::take(&mut self.surfaces);
        // The Start Page's middle is drawn once, to be only moved from there.
        let kept = surfaces.start.as_ref().and_then(|(data, geom)| self.keep_shot(data, geom, true));
        anew |= kept.as_ref().is_some_and(|k| k.anew);
        if damage != Damage::Widgets
            && let Some((data, geom)) = surfaces.start.as_ref().filter(|_| self.editing.is_some())
        {
            let shown = self.overlay(data, geom);
            if let Some(editing) = &mut self.editing {
                editing.shown = shown;
            }
        }
        let credit = surfaces.start.as_ref().and_then(|_| self.space_credit());
        let (start, overview, sidebar, prefs) =
            (&surfaces.start, &surfaces.overview, &surfaces.sidebar, &surfaces.prefs);
        let favorites = self.favorites(self.layout.favorites.len());
        let held = self.fav_held.filter(|h| h.moved);
        let fav_over = held.and_then(|h| h.over).or(self.carry.over_favorites());
        let page_words = (surface == Surface::Favorites).then(|| self.favorites_view_words());
        let history = self.can_step();
        let start_name = self.start_name();
        let overview_at = self.overview_area();
        // The star: lit when the page is a favorite, there when it can be one.
        let star = self.tabs.active().and_then(|t| {
            let known = self.library.is_favorite(&t.url);
            (known || self.page_to_add().is_some()).then_some(known)
        });
        let star_pop = self.star_pop();
        let overview_tabs: Vec<Entry> = self
            .tabs
            .all()
            .iter()
            .map(|t| Entry::new(&t.label(strings.new_tab), &t.url))
            .collect();

        let permits = self.permits_here();
        let shield = (self.privacy.panel_open(), self.shield_lit());
        let in_front = self.tabs.active().map_or("", |tab| tab.url.as_str());
        let extensions = self.ext_buttons.shown(in_front, !self.chrome_state.focused);
        let reader_mark = self.reader_mark();
        let translate_mark = self.translate_mark();
        let adder_shown = self.adder_shown();
        let reading = self.reader_back();
        let prefs_was = self.prefs_was();
        let credit_size = (Typography::CAPTION * s).round();
        let credit_w = credit.as_deref().map_or(0.0, |credit| {
            self.scene.text.measure_width(credit, FontFace::Regular, credit_size) + 8.0 * s
        });
        let (face, tone, side_tone) = (self.face(dark), self.page_tone(dark), self.side_tone(dark));
        let app_title = self.app_title();
        let mut root = Canvas::new(&mut self.frame, self.width as usize, self.height as usize);
        let mut canvas = root.with_clip(ClipRect {
            x0: dirty.x,
            y0: dirty.y,
            x1: dirty.right(),
            y1: dirty.bottom(),
        });
        if canvas.clip.is_empty() {
            return anew;
        }
        let page = self.layout.page;
        if canvas.is_visible(page) {
            // The Start Page covers the page itself, with its picture.
            if surface != Surface::Start {
                canvas.fill_rect(page, palette.background | 0xFF00_0000);
            }
            match (surface, start, prefs) {
                (Surface::Web, _, _) if self.engine_failed => {
                    self.scene
                        .draw_no_engine(&mut canvas, page, strings, &palette, s);
                }
                (Surface::Web, _, _) => {
                    if let Some(view) = &viewport {
                        self.responsive.draw(&mut canvas, &mut self.scene.text, strings, view, &palette, s);
                    }
                }
                (Surface::Start, Some((data, geom)), _) => {
                    // The wallpaper, softened, under the Start Page, as Safari's background image.
                    let mut painter = start_slide::Painter {
                        scene: &mut self.scene,
                        picture: self.start_backdrop.as_ref().filter(|b| b.0.cover.dark == dark).map(|b| &b.1.picture),
                        look: widgets::draw::PageLook {
                            strings,
                            palette: &palette,
                            scale: s,
                            icons: &self.site_icons,
                            pictures: self.live.pictures(),
                            cover: self.live.cover(),
                            credit: credit.as_deref(),
                            glassy: self.start_backdrop.as_ref().is_some_and(|b| b.1.glassy),
                            inks: Some(&self.start_inks),
                        },
                        credit: credit_w,
                    };
                    let over_at = kept.as_ref().map_or((page.x, page.y), |k| k.by);
                    match (kept, &self.start_shot) {
                        (Some(kept), Some(shot)) => painter.show(&mut canvas, page, geom, shot, kept.by, self.page_hover),
                        _ => painter.paint(&mut canvas, page, (page.x, page.y), geom, data, self.page_hover, StartLayer::Whole),
                    }
                    if let Some(editing) = &self.editing {
                        let (picture, look) = (painter.picture, painter.look);
                        painter.scene.draw_over(&mut canvas, page, (data, geom), picture, over_at, &look, &editing.shown, &editing.previews, self.appearance.glass);
                    }
                }
                (Surface::Private, _, _) if surfaces.private.is_some() => {
                    let geom = surfaces.private.as_ref().expect("laid out");
                    let over = self.page_hover == Some(PageHit::Unlock);
                    anew |= self.private_page.draw(&mut canvas, &mut self.scene.text, strings, (geom, s), &palette, (self.appearance.glass, over));
                    if self.lock.locked() {
                        let lights = Lights { state: self.chrome_state, anim: self.chrome_anim.snapshot() };
                        self.scene.draw_lights(&mut canvas, &self.layout.lights, &lights, &palette);
                    }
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
                            h24: self.lang.uses_24h(),
                        },
                        &palette,
                        dark,
                        s,
                    );
                }
                (Surface::Favorites, _, _) if surfaces.favorites.is_some() => {
                    let geom = surfaces.favorites.as_ref().expect("laid out");
                    let (title, path, summary, said) = page_words.clone().unwrap_or_default();
                    self.scene.draw_favorites_page(
                        &mut canvas,
                        page,
                        &favorites_page::PageView {
                            geom,
                            library: &self.library,
                            title,
                            path,
                            summary,
                            said,
                            hovered: match self.page_hover {
                                Some(PageHit::Favorites(item)) => Some(item),
                                _ => None,
                            },
                            focus: self.fav_page.focus,
                            held: held.map(|h| h.id),
                            over: fav_over.filter(|o| page.contains(o.rect().center_x(), o.rect().center_y())),
                            search: &self.fav_page.search,
                            search_focused: self.fav_page.search_focused,
                            icons: &self.site_icons,
                            strings,
                        },
                        &palette,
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
                                Some(PageHit::Download(item)) => geom.still(item),
                                _ => None,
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
                (Surface::Settings, _, Some((shown, geom))) => {
                    self.scene.draw_prefs(
                        &mut canvas,
                        page,
                        &prefs_form::PrefsView {
                            pane: self.prefs_nav.place.pane(),
                            was: prefs_was.0,
                            blank: prefs_was.1,
                            active: self.active,
                            icons: &self.ext_icons,
                            app_icon: self.shared.updates.program().and_then(|exe| self.file_icons.get(&exe.to_string_lossy())),
                            update_waits: self.about.update.is_waiting(),
                            site_icons: &self.site_icons,
                            page: shown,
                            state: &self.prefs_nav.state,
                            said: self.prefs_nav.said(),
                            pressed: self.prefs_nav.pressed,
                            focus: self.prefs_nav.focus(),
                            veil: self.prefs_nav.veil(),
                            geom,
                            hovered: self.pref_hover,
                            field: self.pref_field.as_ref().map(|(key, field)| (*key, field)),
                            homepage: &self.prefs.settings.homepage,
                            search: &self.prefs_search,
                            search_focused: self.prefs_search_focused,
                            strings,
                        },
                        &palette,
                        s,
                    );
                    let lights = Lights { state: self.chrome_state, anim: self.chrome_anim.snapshot() };
                    self.scene.draw_lights(&mut canvas, &self.layout.lights, &lights, &palette);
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
                overview_at,
                geom,
                &overview_tabs,
                self.tabs.active_index(),
                &previews,
                strings.overview_title,
                &self.site_icons,
                self.page_hover,
                self.prefs.settings.close_at_end,
                &palette,
                dark,
                s,
            );
        }
        if let (Some((geom, lines)), Some(area)) = (sidebar, self.layout.sidebar) {
            let mut look = group_side::SideLook::of(&self.groups, self.carry.over_side(), self.chrome_state.focused);
            look.tone = side_tone;
            self.scene.draw_sidebar(
                &mut canvas,
                area,
                geom,
                lines,
                &self.site_icons,
                self.page_hover,
                &look,
                &palette,
                dark,
                s,
            );
            if let Some(over) = fav_over.filter(|o| area.contains(o.rect().center_x(), o.rect().center_y())) {
                favorites_menu::draw_drop(&mut canvas.with_clip(ClipRect::from_rect_f(geom.list)), over, (0.0, 0.0), &palette, s);
            }
        }
        // The toolbar takes the page's colour, and its ink follows how dark that is.
        let tint = self
            .tabs
            .active_id()
            .filter(|_| surface == Surface::Web && (self.prefs.settings.color_in_tab_bar || self.web_app.is_some()) && !self.private)
            .and_then(|id| self.tints.get(&id).copied())
            // Until its page says one, the app's own.
            .or_else(|| self.web_app.as_ref()?.app.color);
        // From one colour to the next, never a jump.
        let base = palette.background | 0xFF00_0000;
        // The Reader's back goes on into the toolbar, whatever the page's own colour.
        let back = reading.filter(|_| !self.private);
        let own = tone.map(|(colour, _)| colour);
        self.fade.aim(own.or(back).or(tint.map(|t| night::under(fade::toolbar_tint(base, t, dark), dark))).unwrap_or(base));
        let shown = self.fade.now();
        let tint = (!self.private && shown != base).then_some(shown);
        let (chrome_palette, chrome_dark) = match tint {
            // A profile's colour says by itself what is read on it.
            Some(_) if tone.is_some_and(|(_, deep)| deep != dark) => (tokens(&self.appearance, !dark), !dark),
            _ if tone.is_some() => (palette, dark),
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
            permits,
            star,
            star_pop,
            history,
            favorites_menu: self.fav_menu.as_ref().map(|m| m.from),
            fav_drop: fav_over,
            landing: self.carry.over_chrome(),
            extensions,
            privacy: shield,
            drag: held_drag,
            favorites: &favorites,
            site_icons: &self.site_icons,
            notice: self.notice.map(|(n, _)| n),
            reader: reader_mark,
            translate: translate_mark,
            translate_open: self.translation.card.is_some(),
            adder: adder_shown,
            overview: self.overview,
            downloads: (!self.library.downloads.is_empty()).then(|| {
                let got = self.library.downloads.items.iter().filter(|d| d.is_active()).map(|d| d.received).sum();
                (self.library.downloads.any_active(), self.library.downloads.overall(), got)
            }),
            app: app_title.as_deref(),
            tint,
            buttons: &self.buttons,
            glass: self.appearance.glass,
            asleep: &self.asleep,
            drop_list: &self.drop_list,
            lens: (self.drop_lens.value > 0.001).then_some((self.drop_lens_x, self.drop_lens.value)),
            drop_drag,
            drag_torn,
            sliding: self.transitions.sidebar_sliding(),
            bar: self.bar.shown(self.pressed),
            start: start_buttons::StartView {
                name: &start_name,
                disabled: self.overview,
                open: self.groups.menu,
                focus: self.groups.ring.filter(|_| self.active),
                face,
                side_dark: Some(dark),
            },
        };
        self.scene
            .draw_chrome(&mut canvas, &self.layout, &view, &chrome_palette, chrome_dark);
        self.surfaces = surfaces;
        if let Some(card) = self.translation.card.as_mut() {
            card.go_with(self.scene.translate_chip);
        }
        anew
    }

    /// Puts on screen what changed, then does what waited for it.
    fn paint(&mut self, window: &mut MakoAppWindow) {
        self.draw(window);
        self.leave_page(window);
        self.prepare_start(window);
        self.web.tell_hidden();
    }

    /// Takes away the engine's page that gave its place, once what replaces it is drawn, and
    /// gives the window the keyboard it had.
    fn leave_page(&mut self, window: &MakoAppWindow) {
        match self.leaving {
            Leaving::No => return,
            Leaving::Asked if self.web.cover() => {
                self.leaving = Leaving::Covered;
                return;
            }
            Leaving::Covered if !self.web.is_covered() => return,
            Leaving::Asked | Leaving::Covered => {}
        }
        self.leaving = Leaving::No;
        self.web.bring_to_front(None);
        if std::mem::take(&mut self.keyboard_due) {
            let began = Instant::now();
            window.take_keyboard_focus();
            // What moves does not jump over the time the engine took to let go of it.
            self.last_tick = self.last_tick.map(|last| last + began.elapsed());
        }
    }

    fn draw(&mut self, window: &mut MakoAppWindow) {
        self.leave_start(window);
        self.meet_private();
        self.sync_live(window);
        self.dress_layers();
        if self.closing || window.is_minimized() {
            self.ahead = None;
            window.set_animating(false);
            return;
        }
        self.renew_layers(window);
        self.fit_prefs(window);
        self.sync_reader();
        self.sync_translation();
        self.follow_popup();
        self.keep_field();
        self.show_suggestions();
        self.show_picks(window);
        if self.card.is_some_and(|c| !c.still_there(&self.tabs)) {
            self.close_card();
        }
        self.show_card();
        self.show_tab_card();
        if self.bar.lift_due() {
            self.show_ghost(window);
        }
        self.show_forms();
        // A tab that went to another site changes stack: the drops are placed again.
        if self.prefs.settings.tab_layout == TabLayout::Drops
            && shell_core::sonari::drops::drops(self.tabs.all()) != self.drop_list
        {
            self.relayout();
            self.mark_chrome();
        }
        let damage = std::mem::take(&mut self.damage);
        self.start_due |= damage == Damage::Full;
        let (w, h) = (self.width as i32, self.height as i32);
        // Of the Start Page's widgets only those that changed are sent to the screen, and of a
        // private window's page only its face.
        let mut rects: Vec<ScreenRect> = Vec::new();
        let rect = match damage {
            Damage::Clean => {
                window.set_animating(self.needs_animation());
                return;
            }
            Damage::Full | Damage::Redraw | Damage::Slide => ScreenRect::new(0, 0, w, h),
            Damage::Chrome => {
                let chrome = if self.is_bare() {
                    RectF::new(0.0, 0.0, self.width as f32, prefs_form::CHROME * self.scale)
                } else {
                    inflate(self.layout.chrome, 2.0 * self.scale)
                };
                ScreenRect::new(0, 0, w, (chrome.bottom().ceil() as i32).min(h))
            }
            Damage::Widgets => {
                let face = self.surfaces.private.as_ref().map(|geom| vec![geom.face]);
                match face.or_else(|| self.renew_widgets()) {
                    Some(parts) => rects.extend(parts.iter().map(|&r| within(r, w, h)).filter(|r| !r.is_empty())),
                    None => rects.push(ScreenRect::new(0, 0, w, h)),
                }
                rects.iter().copied().reduce(around).unwrap_or(ScreenRect::new(0, 0, 0, 0))
            }
        };
        if rect.is_empty() {
            window.set_animating(self.needs_animation());
            return;
        }
        if self.render(rect, damage) {
            // What moves goes on from what is on screen now: the time a page took to be drawn for
            // the first time is not part of it, or it would jump.
            self.last_tick = self.last_tick.map(|_| Instant::now());
        }
        if rects.is_empty() {
            rects.push(rect);
        }
        // The glass of a page that is shown is kept ready for its widgets to move.
        let shown = self.start_backdrop.as_ref().filter(|_| self.surface() == Surface::Start);
        self.backdrops.set_shown(shown.map(|(key, _)| &key.cover));
        match window.present_rects(self.width, self.height, &self.frame, &rects) {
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
        // The page has its place, and the last frame is out.
        if self.hold.is_none() {
            self.ahead = None;
        }
        window.set_animating(self.needs_animation());
        if window.renewals() != self.renewals {
            // Given another device while it was drawn: what lies over it is to be drawn with it too.
            self.damage.mark(Damage::Full);
            window.wake_handle().wake();
        }
    }
}

/// The whole pixels of `r` in a window of `w` by `h`.
fn within(r: RectF, w: i32, h: i32) -> ScreenRect {
    let (x0, y0) = ((r.x.floor() as i32).max(0), (r.y.floor() as i32).max(0));
    let (x1, y1) = ((r.right().ceil() as i32).min(w), (r.bottom().ceil() as i32).min(h));
    ScreenRect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

/// The rectangle round the two.
fn around(a: ScreenRect, b: ScreenRect) -> ScreenRect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    ScreenRect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

/// Runs Sonari on the calling thread until its last window closes. `args` are what it was started
/// with: addresses or files to open, and `--private` for a private window. A Sonari that runs
/// already opens them instead. `version` is Sonari's own, which newer ones are told from.
pub fn run_sonari_app(args: Vec<String>, version: &str) -> Result<(), PortError> {
    together::run(&args, version)
}

fn window_title(lang: Language, private: bool) -> &'static str {
    let strings = sonari_strings_in(lang);
    if private { strings.private_browsing } else { strings.app_title }
}

/// Wakes a window once a minute, for Memory Saver to look at the tabs in the back, until what it
/// returns is dropped.
fn wake_each_minute(wake: crate::app_window::AppWakeHandle) -> std::sync::Arc<()> {
    let alive = std::sync::Arc::new(());
    let there = std::sync::Arc::downgrade(&alive);
    let _ = std::thread::Builder::new()
        .name("sonari-memory-saver".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(60));
            if there.strong_count() == 0 {
                break;
            }
            wake.wake();
        });
    alive
}

/// The pinned tabs kept for next time once this window's went from `known` to `now`: `kept` is what
/// all the windows left there.
fn pins_after(kept: &[String], known: &[String], now: &[String]) -> Vec<String> {
    if kept == known {
        return now.to_vec();
    }
    let mut pins: Vec<String> = kept.iter().filter(|url| now.contains(url) || !known.contains(url)).cloned().collect();
    for url in now {
        if !pins.contains(url) {
            pins.push(url.clone());
        }
    }
    pins
}

/// The layer of `rank` over the pages of `window`; the settings' window, which has none, does without.
fn layer_of(window: &mut MakoAppWindow, shared: &Rc<together::Shared>, rank: Rank, settings: bool) -> Option<GlassLayer> {
    if settings { None } else { GlassLayer::new(window, shared, rank) }
}

/// Makes a window, not shown yet, with its first tabs. `taken` is where the others are.
fn open_window(
    shared: &Rc<together::Shared>,
    opening: together::Opening,
    taken: &[ScreenRect],
) -> Result<(MakoAppWindow, SonariApp), PortError> {
    let site = web_apps::of_opening(shared, &opening);
    let together::Opening { private, urls, tabs, popup, place, launched, again, settings, profile, maximized: _, app: _ } = opening;
    let alone = shared.is_empty();
    // The first window of a new profile, opened for nothing in particular.
    let greets = alone && !private && urls.is_empty() && tabs.is_empty() && popup.is_none() && settings.is_none() && site.is_none();
    let prefs_path = default_sonari_prefs_path();
    let mako_here = dock_config_path().exists();
    let prefs_seen = file_stamp(&prefs_path);
    let mut prefs = language::kept_or_new(&prefs_path, &default_library_path(), mako_here);
    let pages_seen = prefs.settings.start_pages.clone();
    if prefs.settings.start_pages.page().is_some_and(|page| page.has(shell_core::sonari::start::Kind::World)) {
        crate::calendar::read_zones_ahead();
    }
    // How Sonari opens is about its first window.
    let opens_with = (launched && urls.is_empty()).then_some(prefs.settings.opens_with);
    let private = private || (alone && opens_with == Some(OpensWith::NewPrivateWindow));
    // A window that opens again is of the profile it was of. A private one is of none.
    let profile = again.as_ref().map_or(profile, |again| again.window.profile.clone());
    let profile = if !private && prefs.settings.profiles.get(&profile).is_some() { profile } else { FIRST.to_string() };
    let kin = together::Kin::new(private, &profile);
    let library_path = own_file(&profile, profile_work::LIBRARY);
    let favicons_dir = library_path.with_file_name("favicons");
    let space_dir = library_path.with_file_name("start");
    let privacy = privacy_ui::Privacy::load(own_file(&profile, privacy_ui::FILE), prefs.settings.history_kept.days());
    let library_seen = file_stamp(&library_path);
    let mut library = read_or_keep(&library_path, Library::from_json).unwrap_or_default();
    library.utc_offset = i64::from(crate::finder_fs::local_utc_offset_secs());
    library.prune(prefs.settings.history_kept, now_secs());
    library.downloads.settle_kept(in_parts::kept);
    // What was coming when Sonari last closed: finished if it is whole on disk, else not. With a
    // window open it is still coming, there.
    if shared.has_any(&kin) {
        library.downloads.leave_out_active();
    } else {
        library
            .downloads
            .settle_unfinished(|path| std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len()), now_secs());
    }
    library
        .downloads
        .prune(prefs.settings.downloads_kept, now_secs(), false);

    let appearance = DockConfig::load_or_create(&dock_config_path())
        .map(|config| config.appearance())
        .unwrap_or_default();
    let lang = prefs.settings.spoken(appearance.menu_bar.language, system_ui_language());
    set_active_language(lang);
    let os_dark = windows_apps_use_dark_theme();
    let dark = private || chosen_dark(prefs.settings.theme, appearance.interface.dark(os_dark));
    let prefs_deeper = prefs.settings.deeper_dark;
    night::set(prefs_deeper);
    let work_areas: Vec<ScreenRect> = all_monitors_metrics()
        .iter()
        .map(|monitor| monitor.metrics.work_area)
        .collect();
    let place = place.or_else(|| Some(opening_rect(Some(again.as_ref()?.window.rect?), &work_areas, pointer_monitor_metrics(), MIN_SIZE)));
    let least = if settings.is_some() { PREFS_MIN } else if site.is_some() { APP_MIN } else { MIN_SIZE };
    let place = place.or_else(|| Some(opening_rect(Some(site.as_ref()?.0.place?), &work_areas, pointer_monitor_metrics(), APP_MIN)));
    let rect = place.unwrap_or_else(|| {
        let rect = opening_rect(prefs.window_rect.filter(|_| site.is_none()), &work_areas, pointer_monitor_metrics(), MIN_SIZE);
        match together::monitor_at((rect.x + rect.width / 2, rect.y + rect.height / 2)) {
            Some((area, scale)) => together::beside(rect, taken, area, scale),
            None => rect,
        }
    });

    let own = settings.is_some();
    let title = site.as_ref().map_or(window_title(lang, private), |(app, _)| &app.name);
    let mut window = MakoAppWindow::create(&window_config(rect, dark, true, title, own, least))?;
    let (width, height, scale) = window.client_size_and_dpi();
    let fonts = Win32FontSource.load_ui_fonts();
    let host = window.content_visual();
    // With a layer above the page Sonari draws AutoFill; the engine's own lists stay off.
    let forms_layer = layer_of(&mut window, shared, Rank::Forms, own);
    let web = Web::start(
        shared.common.clone(),
        window.hwnd(),
        host,
        window.wake_handle(),
        lang.code(),
        claims,
        private,
        engine_profile(site.as_ref().map(|(app, _)| app), &profile),
        ((!private).then_some(profile.as_str()), site.as_ref().map(|(app, _)| app)),
        &autofill::engine_settings(&prefs.settings, forms_layer.is_some() || own, appearance.interface),
    );
    // A tab that leaves its window for a new one goes alone.
    let pinned = if private || own || site.is_some() || !tabs.is_empty() { Vec::new() } else { prefs.pins(&profile).to_vec() };
    // The last session is told by the windows that were left ([`left`]), not by the settings.
    prefs.session.clear();
    prefs.session_stacks.clear();
    // The tab that was in front, of a window that opens again.
    let had_front = again.is_some();
    let mut again = *again.unwrap_or_default();
    prefs_window::without_settings(&mut again.window, pinned.len());
    let front = had_front.then_some(again.window.front);
    prefs.session_group = again.window.group;
    let number = shared.next_tabs();
    let (update_seen, update) = shared.updates.look();
    let wallpaper = crate::app_kit::wallpaper::WallpaperProbe::default();
    let mut app = SonariApp {
        group_list: shared.groups_of(&profile),
        profile,
        borrowed: None,
        shared: shared.clone(),
        groups: tab_groups::State::default(),
        // The settings have no tabs to put to sleep.
        _alive: if own { std::sync::Arc::default() } else { wake_each_minute(window.wake_handle()) },
        look: mako_look::MakoLook::follow(dock_config_path(), window.wake_handle()),
        settings_known: prefs.settings.clone(),
        pins_known: pinned.clone(),
        moved_out: false,
        passing: false,
        over: None,
        aloft: None,
        prefs_path,
        prefs,
        library_path,
        privacy,
        welcome: welcome_ui::Welcome::default(),
        reader: reader_ui::Reader::default(),
        translation: translate_ui::Translation::default(),
        adder: adder::Adder::default(),
        library,
        library_dirty: false,
        last_save: Instant::now(),
        library_seen,
        last_favorite: Instant::now() - Duration::from_secs(1),
        fav_held: None,
        carry: carry::Carry::default(),
        fav_menu: None,
        fav_menu_geom: None,
        fav_page: favorites_page::FavPage::default(),
        fav_removed: None,
        fav_open: std::collections::HashSet::new(),
        star_at: None,
        pending_export: false,
        export_chosen: dialogs::Reply::default(),
        icons_sought: std::collections::HashSet::new(),
        appearance,
        lang,
        os_dark,
        host_dark: dark,
        host_deeper: prefs_deeper,
        active: true,
        minimized: false,
        maximized: window.is_maximized(),
        closing: false,
        present_failures: 0,
        renewals: 0,
        width,
        height,
        scale,
        frame: Vec::new(),
        damage: Damage::Full,
        scene: Scene::new(&fonts),
        layout: Layout::compute_with(LayoutInput {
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
            close_right: false,
            downloads: false,
            slide: None,
            extensions: 0,
            home: false,
            favorites_button: false,
            privacy_button: false,
            buttons: Default::default(),
            drops: &[],
        }, start_buttons::Beside::Arrow),
        tabs: Tabs::numbered_from(number),
        number,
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
        chrome_state: WindowChromeState::new(capabilities(own)),
        chrome_anim: ChromeAnimation::from_state(&WindowChromeState::new(capabilities(own))),
        progress: Progress::default(),
        full_screen: None,
        last_tick: None,
        glide: glide::Glide::default(),
        icons: HashMap::new(),
        site_icons: HashMap::new(),
        icons_seen: 0,
        previews: HashMap::new(),
        overview: false,
        overview_scroll: 0.0,
        sidebar_list: None,
        sidebar_scroll: 0.0,
        tints: HashMap::new(),
        fade: fade::Fade::default(),
        start_scroll: 0.0,
        editing: None,
        copied_widgets: Vec::new(),
        picking: None,
        writing: None,
        prefs_window: settings.as_ref().map(prefs_window::PrefsWindow::new),
        web_app: site.as_ref().map(|(app, asked)| web_apps::Here::new(&window, app.clone(), asked, popup.is_some())),
        prefs_scroll: 0.0,
        prefs_side_scroll: 0.0,
        prefs_nav: prefs_work::PrefsNav::default(),
        pref_field: None,
        drag: None,
        pending_menu: None,
        chosen: Rc::new(Cell::new(None)),
        front: put_away::Front::default(),
        notice: None,
        favorite_widths: Vec::new(),
        fetcher: Fetcher::new(window.wake_handle()),
        engine_lines: Vec::new(),
        lines: Vec::new(),
        selected: None,
        // Made first, so it lies under the layer of the sheets and popovers.
        ext_buttons: Default::default(),
        ext_icons: HashMap::new(),
        extensions_changed: false,
        site_panel: None,
        site_geom: None,
        asked: HashMap::new(),
        told: HashMap::new(),
        find: None,
        find_geom: None,
        find_layer: layer_of(&mut window, shared, Rank::Find, own),
        card_layer: layer_of(&mut window, shared, Rank::Card, own),
        ghost_layer: layer_of(&mut window, shared, Rank::Ghost, own),
        popup_layer: layer_of(&mut window, shared, Rank::Popup, own),
        find_pixels: Vec::new(),
        find_focused: false,
        responsive: responsive::Responsive::default(),
        top_layer: GlassLayer::new(&mut window, shared, Rank::Top),
        picks: profile_picks::Picks::default(),
        forms: autofill::Forms::new(forms_layer),
        identity: signin::Identity::new(
            layer_of(&mut window, shared, Rank::Identity, own),
            window.wake_handle(),
            shell_core::sonari::settings::chrome_identity(&web::engine_version()).0,
        ),
        list: None,
        list_dirty: false,
        list_pixels: Vec::new(),
        pointed: false,
        pointer_rest: PointerRest::default(),
        over_list: false,
        buttons: mako_ui::widgets::button::ButtonPhysics::default(),
        surfaces: Surfaces::default(),
        prefs_search: TextField::new("", 200),
        prefs_search_focused: false,
        about: prefs::About {
            sonari: shared.updates.version(),
            engine: web::engine_version(),
            update: update.stage,
            ..prefs::About::default()
        },
        update_seen,
        https_tries: HashMap::new(),
        last_front: HashMap::new(),
        rest: work::Rest::default(),
        looked_at: None,
        lock: private_lock::Lock::default(),
        top_rests: None,
        old_looked: None,
        drop_list: Vec::new(),
        drop_lens: tidal_glass::math::Spring1D::new(0.0),
        drop_lens_x: 0.0,

        app_icon: None,
        key_icon: None,
        tab_rest: Vec::new(),
        bar: Default::default(),

        ghost_pixels: Vec::new(),
        ghost_shown: false,
        card: None,
        card_geom: None,
        card_pixels: Vec::new(),
        card_dirty: false,
        last_shown: None,
        asleep: std::collections::HashSet::new(),
        pending_folder: false,
        folder_chosen: dialogs::Reply::default(),
        installer: extensions::Installer::new(window.wake_handle()),
        engine_extensions: Vec::new(),
        elsewhere: Vec::new(),
        pending_install: None,
        store_begin: None,
        store_complete: Vec::new(),
        pending_pick: None,
        picked: dialogs::Reply::default(),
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
        ahead: None,
        errors: HashMap::new(),
        copies_shown: HashMap::new(),
        articles_due: true,
        page_menu: None,
        asked_media: media_menu::Asked::default(),
        select_menu: None,
        inspector: inspector::app::Asked::default(),
        page_pointer: (0.0, 0.0),
        sheets: VecDeque::new(),
        sheet_geom: None,
        browsers: Vec::new(),
        importer: import::Importer::new(window.wake_handle()),
        pending_import: None,
        import_chosen: dialogs::Reply::default(),
        start_backdrop: None,
        backdrops: start_backdrop::Maker::new(wallpaper.clone(), window.wake_handle()),
        start_wanted: None,
        live: widgets::live::Live::new(window.wake_handle()),
        widgets_due: false,
        pages_dirty: false,
        pages_seen,
        page_steps: Default::default(),
        prefs_seen,
        wallpaper,
        start_pictures: 0,
        start_inks: HashMap::new(),
        start_shot: None,
        start_due: true,
        private_page: private_page::Host::default(),
        leaving: Leaving::No,
        keyboard_due: false,
        space: space::Space::new(space_dir, window.wake_handle()),
        space_picture: None,
        monitor: monitor::Monitor::new(window.wake_handle()),
        monitor_stats: None,
        weights: tab_weight::Weights::default(),
        frames_drawn: 0,
        frames_since: Instant::now(),
        frame_rate: 0.0,
        start_seen: None,
        downloads_search: TextField::new("", 200),
        downloads_search_focused: false,
        downloads_scroll: 0.0,
        history_search: TextField::new("", 200),
        history_search_focused: false,
        history_scroll: 0.0,
        history_period: shell_core::sonari::history::Period::All,
        history_selected: std::collections::HashSet::new(),
        history_listing: history_page::Listing::default(),
        page_mods: WinModifiers::default(),
        favicons: favicons::Store::new((!private).then_some(favicons_dir)),
        file_icons: opener::FileIcons::new(window.wake_handle()),
        downloads_open: false,
        retries: HashMap::new(),
        fresh_tried: HashSet::new(),
        leaves_anyway: false,
        senders: HashMap::new(),
        savable: Vec::new(),
        saving: None,
        empty_tabs: HashSet::new(),
        private_downloads: HashSet::new(),
        refused: None,
        own_icon: None,
        download_keys: HashMap::new(),
        download_hover: None,
        popover_panel: None,
        // Made last, so it lies over the others.
        tips: tooltip::Tooltips::new(GlassLayer::new(&mut window, shared, Rank::Tip), window.wake_handle()),
        clock: Instant::now(),
    };

    app.settle_app(&window);
    app.follow_profile();
    app.about.waiting = app.web.waiting(&app.engine_settings());
    app.guard_pages();
    app.hear_locks(&window);
    if let Some(place) = settings {
        app.tabs.open(&place.address(), true);
        app.buttons.set_reduced_motion(app.appearance.reduce_motion);
        app.relayout();
        app.show_active(&mut window);
        app.find_browsers();
        app.sync_backdrop();
        app.sync_motion();
        app.fit_prefs(&mut window);
        return Ok((window, app));
    }
    for url in &pinned {
        let id = app.open_tab(&mut window, url, false);
        app.tabs.set_pinned(id, true);
    }
    app.tabs.closed_before(again.closed);
    // The addresses asked for load; the tabs of a window that opens again wait until they are looked at.
    let mut wanted: Vec<left::Wanted> = urls
        .iter()
        .filter_map(|url| app.settings().resolve_input(url))
        .map(|url| left::Wanted { url, before: false, stack: shell_core::sonari::drops::StackMark::Auto, seen: 0 })
        .collect();
    wanted.extend(left::as_wanted(again.window.tabs, again.window.stacks, &again.window.seen));
    // With a group coming back in front of them, none of its own tabs loads.
    let grouped = site.is_none() && app.prefs.session_group.is_some_and(|id| app.hold_group(id));
    if !tabs.is_empty() {
        app.take_in_tabs(&mut window, tabs, usize::MAX, true);
    } else if let Some((popup, from)) = popup.map(|popup| *popup) {
        app.passing = popup.size.is_some();
        app.take_popup(popup, from, true);
    } else if let Some((site, asked)) = &site {
        // Its first page, or the one it was asked for, or left at.
        let url = asked.url.as_ref().filter(|url| site.holds(url)).unwrap_or(&site.url);
        app.open_tab(&mut window, url, true);
    } else if wanted.is_empty() && front.is_some() && !app.tabs.is_empty() {
        // It had pinned tabs alone.
        app.tabs.select(front.unwrap_or(0).min(app.tabs.len() - 1));
    } else if wanted.is_empty() {
        let url = app.settings().new_page_url(app.opens_with(false), None);
        app.open_tab(&mut window, &url, true);
    } else {
        app.open_wanted(&mut window, &wanted, front, grouped);
    }
    if grouped {
        app.restore_group();
    }
    let front = app.tabs.group();
    app.groups.open.insert(front);
    app.rest_on_set();
    app.buttons.set_reduced_motion(app.appearance.reduce_motion);
    app.relayout();
    app.show_active(&mut window);
    app.after_switch(&mut window);

    app.wallpaper.load(window.window_rect(), window.wake_handle());
    app.find_browsers();
    app.sync_backdrop();
    app.sync_motion();
    // Another window may be confirming one right now.
    if alone {
        extensions::clear_staging();
    }
    app.web.extensions(web::ExtensionOp::List);
    app.about.listing = true;
    if greets && !app.private && !app.settings().welcomed {
        app.open_welcome(&mut window, welcome_ui::Greet::New);
    }
    Ok((window, app))
}

/// The engine's profile of the pages of `app`, which may have a login of its own, or of `profile`.
fn engine_profile(app: Option<&shell_core::sonari::web_apps::WebApp>, profile: &str) -> Option<String> {
    app.and_then(|app| app.engine_name()).or_else(|| profile_work::engine_name(profile))
}

impl SonariApp {
    /// The engine's profile of this window's pages.
    fn engine_profile(&self) -> Option<String> {
        engine_profile(self.web_app.as_ref().map(|here| &here.app), &self.profile)
    }

    /// Whether the window that ended its turn is done, or only lost its surface.
    fn closes_for_good(&self, window: &MakoAppWindow) -> bool {
        self.closing || !window.has_glass_backdrop() || self.present_failures < PRESENT_ATTEMPTS
    }

    /// The window is gone; `last` when Sonari goes with it.
    fn clear_away(&mut self, window: &MakoAppWindow, last: bool) {
        if last {
            self.sync_library();
            let kept = self.prefs.settings.downloads_kept;
            self.library.downloads.prune(kept, now_secs(), true);
            self.library_dirty = true;
        }
        if self.is_settings() {
            // The keys that call the apps work again, also when some were being chosen.
            self.stop_calls();
            self.persist(window);
            self.shared.settings_place.replace(self.prefs_nav.place.clone());
            self.web.close_all();
            return;
        }
        self.end_naming(true);
        if self.is_app() {
            self.persist(window);
        } else {
            self.tell_last(window.hwnd());
            self.persist(window);
            self.leave_behind(window);
        }
        self.take_off();
        if !self.shared.has_others(window.hwnd(), &self.kin()) {
            self.web.files_rest();
        }
        self.web.close_all();
    }
}

/// Another window for `app`, whose surface was lost: with its pages in a child window, loaded again.
fn rebuild_window(shared: &Rc<together::Shared>, window: MakoAppWindow, app: &mut SonariApp) -> Result<MakoAppWindow, PortError> {
    shared.lose_menu_glass();
    app.web.close_all();
    app.top_layer = None;
    app.picks = profile_picks::Picks::default();
    app.card_layer = None;
    app.ghost_layer = None;
    app.popup_layer = None;
    app.find_layer = None;
    app.forms.layer = None;
    app.identity.layer = None;
    app.tips.lose_layer();
    app.privacy.lose_layer();
    app.welcome.lose_layer();
    app.list = None;
    // None of them in full screen.
    app.full_screen = None;
    let rect = window.placed_rect().unwrap_or_else(|| window.window_rect());
    app.take_off();
    drop(window);
    let least = if app.is_settings() { PREFS_MIN } else if app.is_app() { APP_MIN } else { MIN_SIZE };
    let mut window = MakoAppWindow::create(&window_config(rect, app.host_dark, false, window_title(app.lang, app.private), app.is_settings(), least))?;
    app.put_on(&window);
    if !app.is_settings() {
        app._alive = wake_each_minute(window.wake_handle());
    }
    app.look = mako_look::MakoLook::follow(dock_config_path(), window.wake_handle());
    app.backdrops = start_backdrop::Maker::new(app.wallpaper.clone(), window.wake_handle());
    app.file_icons.wakes(window.wake_handle());
    app.live.wakes(window.wake_handle());
    app.space.wakes(window.wake_handle());
    app.fetcher.wakes(window.wake_handle());
    app.installer.wakes(window.wake_handle());
    app.importer.wakes(window.wake_handle());
    app.monitor = monitor::Monitor::new(window.wake_handle());
    // What was held in the window that went is let go of.
    app.arrange_lost();
    app.write_release();
    app.start_due = true;
    app.leaving = Leaving::No;
    app.web = Web::start(
        shared.common.clone(),
        window.hwnd(),
        None,
        window.wake_handle(),
        app.lang.code(),
        claims,
        app.private,
        app.engine_profile(),
        ((!app.private).then_some(app.profile.as_str()), app.web_app.as_ref().map(|here| &here.app)),
        &app.prefs.settings,
    );
    app.guard_pages();
    app.hear_locks(&window);
    // The one in front loads now, the others when they are looked at.
    app.all_asleep();
    (app.present_failures, app.renewals) = (0, 0);
    app.relayout();
    app.show_active(&mut window);
    Ok(window)
}

#[cfg(test)]
mod drag_tests {
    use super::drag_slot;
    use mako_ui::geom::RectF;

    #[test]
    fn a_held_tab_takes_a_place_when_its_leading_edge_passes_another_tabs_middle() {
        let row: Vec<RectF> = (0..4).map(|n| RectF::new(n as f32 * 100.0, 0.0, 100.0, 28.0)).collect();
        let held = |x: f32| (x, x + 100.0);
        // Tab 1 (100..200) held a little right: its edge (240) short of tab 2's middle (250).
        let (l, r) = held(140.0);
        assert_eq!(drag_slot(&row, 1, l, r), 1);
        // Its edge well past tab 2's middle: tab 2's place, half over it.
        let (l, r) = held(165.0);
        assert_eq!(drag_slot(&row, 1, l, r), 2);
        // All the way: last; all the way back: first.
        let (l, r) = held(900.0);
        assert_eq!(drag_slot(&row, 1, l, r), 3);
        let (l, r) = held(-50.0);
        assert_eq!(drag_slot(&row, 1, l, r), 0);
        // Once there (it is tab 2 now, the other rests in place 1), the same spot keeps it there:
        // no going back and forth.
        let (l, r) = held(165.0);
        assert_eq!(drag_slot(&row, 2, l, r), 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_another_program_holds_is_never_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("sonari-held-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sonari-library.json");
        let hold = || std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let full = Library::default().to_json().unwrap();
        std::fs::write(&path, &full).unwrap();
        // Held for a moment: it is read as soon as it is let go.
        let held = hold();
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            drop(held);
        });
        assert!(read_or_keep(&path, Library::from_json).is_some());
        letting_go.join().unwrap();
        // Held for longer: what is saved meanwhile does not take its place.
        let held = hold();
        assert!(read_or_keep(&path, Library::from_json).is_none());
        write_atomically(&path, "new");
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), full);
        // Let go, it is kept beside the new one, once.
        write_atomically(&path, "new");
        write_atomically(&path, "newer");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "newer");
        let kept: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path()).filter(|f| *f != path).collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), full);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clearing_the_history_takes_the_kept_copies_it_reaches() {
        let dir = std::env::temp_dir().join(format!("sonari-copies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sonari-library.json");
        let names = || {
            let mut names: Vec<String> =
                std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        // A copy says when the file was last written, not when it was found unreadable.
        std::fs::write(&path, "{").unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1000)).unwrap();
        drop(file);
        assert!(read_or_keep(&path, Library::from_json).is_none());
        std::fs::write(dir.join("sonari-library.unreadable-2000.json"), "{").unwrap();
        // Not copies of this file: they stay, whatever is cleared.
        for other in ["sonari.unreadable-2000.json", "sonari-library.unreadable-x.json", "sonari-library.json.tmp"] {
            std::fs::write(dir.join(other), "").unwrap();
        }
        assert_eq!(names().len(), 6, "{:?}", names());
        // From 1500 on: the visits of the older copy are all from before it.
        forget_kept(&path, Some(1500));
        assert!(!dir.join("sonari-library.unreadable-2000.json").exists());
        assert!(dir.join("sonari-library.unreadable-1000.json").exists());
        forget_kept(&path, None);
        assert_eq!(
            names(),
            ["sonari-library.json", "sonari-library.json.tmp", "sonari-library.unreadable-x.json", "sonari.unreadable-2000.json"]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_kept_beside_the_new_one() {
        let dir = std::env::temp_dir().join(format!("sonari-unreadable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sonari-library.json");
        let names = || {
            let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        assert!(read_or_keep(&path, Library::from_json).is_none());
        assert!(names().is_empty(), "nothing there, nothing to keep");
        std::fs::write(&path, Library::default().to_json().unwrap()).unwrap();
        assert!(read_or_keep(&path, Library::from_json).is_some());
        assert_eq!(names().len(), 1);
        std::fs::write(&path, "{\"favorites\": [").unwrap();
        assert!(read_or_keep(&path, Library::from_json).is_none());
        let kept = names().into_iter().find(|name| name.contains("unreadable")).expect("a copy");
        assert_eq!(std::fs::read_to_string(dir.join(kept)).unwrap(), "{\"favorites\": [");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_windows_pinned_tabs_do_not_take_the_other_windows_out() {
        let list = |urls: &str| urls.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        // The only window that has any: just as they are in it.
        assert_eq!(pins_after(&list("a b"), &list("a b"), &list("b a c")), list("b a c"));
        assert_eq!(pins_after(&list("a b"), &list("a b"), &[]), list(""));
        // One of a tab alone pins it: after those of the others.
        assert_eq!(pins_after(&list("a b"), &[], &list("c")), list("a b c"));
        assert_eq!(pins_after(&list("a b"), &[], &list("a")), list("a b"));
        // What it no longer has goes, and only that.
        assert_eq!(pins_after(&list("a b c"), &list("a b"), &list("b")), list("b c"));
    }

    #[test]
    fn only_the_page_in_front_takes_the_window_full_screen() {
        assert_eq!(full_screen_after(None, Some(3), 3, true), Some(3));
        // A page behind asks in vain.
        assert_eq!(full_screen_after(None, Some(3), 4, true), None);
        assert_eq!(full_screen_after(None, None, 4, true), None);
        // Already in, it stays.
        assert_eq!(full_screen_after(Some(3), Some(3), 3, true), Some(3));
    }

    #[test]
    fn only_the_page_in_full_screen_takes_the_window_out() {
        assert_eq!(full_screen_after(Some(3), Some(3), 3, false), None);
        // It went to the back first: it still gives the window back.
        assert_eq!(full_screen_after(Some(3), Some(5), 3, false), None);
        // Another page leaving says nothing about this one.
        assert_eq!(full_screen_after(Some(3), Some(3), 4, false), Some(3));
        assert_eq!(full_screen_after(None, Some(3), 3, false), None);
    }

    #[test]
    fn f11_alone_takes_a_page_out_of_full_screen_and_sonari_keeps_it() {
        assert!(leaves_full_screen(vk::F11, NONE) && claims(vk::F11, NONE));
        assert!(!leaves_full_screen(vk::F11, CTRL));
        assert!(!leaves_full_screen(vk::F5, NONE));
    }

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
            (VK_O, CTRL_SHIFT, Command::ShowFavorites),
            (VK_OEM_2, CTRL, Command::ToggleStatusBar),
            (VK_OEM_5, CTRL_SHIFT, Command::Overview),
            (VK_I, CTRL_SHIFT, Command::WebInspector),
            (VK_F12, NONE, Command::WebInspector),
            (VK_J, CTRL_SHIFT, Command::Console),
            (VK_C, CTRL_SHIFT, Command::PickElement),
            (VK_M, CTRL_SHIFT, Command::Responsive),
            (VK_J, CTRL, Command::ShowDownloads),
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
            // Sites underline with it.
            (VK_U, CTRL),
        ] {
            assert!(!claims(key, mods), "{key:#x} {mods:?}");
        }
        assert!(claims(VK_T, CTRL) && claims(VK_D, CTRL));
        // Find on Page is Sonari's own bar, not the engine's.
        assert!(claims(VK_F, CTRL) && claims(VK_G, CTRL) && claims(VK_G, CTRL_SHIFT));
    }

    #[test]
    fn the_web_inspector_has_its_own_keys_but_for_tabs_and_windows() {
        for (key, mods) in [(VK_T, CTRL), (VK_W, CTRL), (VK_N, CTRL), (0x31, CTRL), (vk::PAGE_DOWN, CTRL), (VK_I, CTRL_SHIFT), (VK_F12, NONE)] {
            assert!(inspector_claims(key, mods), "{key:#x} {mods:?}");
        }
        // Find, clear, reload, save, zoom, its settings, the next of its tabs, the element picked, and
        // F6, which steps over a line of a script.
        for (key, mods) in [(VK_F, CTRL), (VK_L, CTRL), (VK_R, CTRL), (VK_S, CTRL), (vk::OEM_PLUS, CTRL), (VK_OEM_COMMA, CTRL), (vk::TAB, CTRL), (VK_C, CTRL_SHIFT), (VK_F6, NONE)] {
            assert!(!inspector_claims(key, mods), "{key:#x} {mods:?}");
        }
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
        // A slide takes the toolbar's and the widgets' changes with it, and not a hover's.
        for (other, both) in [(Damage::Chrome, Damage::Slide), (Damage::Widgets, Damage::Slide), (Damage::Redraw, Damage::Full), (Damage::Full, Damage::Full)] {
            for (mut first, then) in [(Damage::Slide, other), (other, Damage::Slide)] {
                first.mark(then);
                assert_eq!(first, both);
            }
        }
    }

    #[test]
    fn a_window_returns_where_it_was_or_opens_centred() {
        let monitor = MonitorMetrics {
            work_area: ScreenRect::new(0, 0, 1920, 1040),
            ..MonitorMetrics::default()
        };
        let areas = [monitor.work_area];
        let kept = opening_rect(Some((100, 80, 1000, 700)), &areas, monitor, MIN_SIZE);
        assert_eq!(kept, ScreenRect::new(100, 80, 1000, 700));
        let lost = opening_rect(Some((5000, 80, 1000, 700)), &areas, monitor, MIN_SIZE);
        assert_eq!(lost.x + lost.width / 2, 960, "off every display: centred");
    }
}
