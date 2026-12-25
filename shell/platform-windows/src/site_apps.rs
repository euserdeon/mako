//! Sites installed as apps in Sonari, as Mako's Dock sees them. Sonari runs all of them, so a window
//! of one is told from the others by the id Windows' own taskbar goes by. What each app is called, its
//! icon and what starts it are written where Windows keeps them (`HKCU\Software\Classes\
//! AppUserModelId`), and how much is new in one is a mark on its window. Sonari and the Dock are two
//! programs: this is what one writes and the other reads.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use shell_ports::FontSourcePort;
use shell_core::{IconBitmap, PinnedApp, SiteAppState, is_site_app, is_users_site_app, set_site_app_names, site_app_args, site_app_key};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, PROPERTYKEY};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_ENUMERATE_SUB_KEYS, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
};
use windows::Win32::UI::Accessibility::NotifyWinEvent;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_DESTROY, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EnumWindows, GetPropW, OBJID_WINDOW, RemovePropW,
    SetPropW,
};
use windows::core::{BOOL, GUID, HSTRING, PCWSTR, PWSTR, w};

use crate::default_apps::hkcu_str;
use crate::finder_fonts::Win32FontSource;
use crate::tracker::ComStaGuard;

/// Where Windows keeps what programs are called, by id.
pub(crate) const PROGRAMS: &str = r"Software\Classes\AppUserModelId";
/// What starts the app, beside the name and the icon Windows reads there.
pub(crate) const PROGRAM: &str = "MakoProgram";
/// The site's own shortcuts: a line for each, its name and its address with a tab between them.
pub(crate) const SHORTCUTS: &str = "MakoShortcuts";

/// `PKEY_AppUserModel_ID`.
const ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C_2855_9F79_4B39_A8D0_E1D4_2DE1_D5F3), pid: 5 };

/// On every window of an app: 1 with nothing new in it, 2 with something nobody counted, and from
/// there on two more than how much. Gone with the window.
const MARK: PCWSTR = w!("MakoSiteApp");
/// The most that is told.
const MOST: u32 = 99_999;

/// The window is one of an app's, and has `count` new things: `Some(0)` of a number nobody said.
/// Whoever listens hears of it, whatever window is in front.
pub fn say_count(window: HWND, count: Option<u32>) {
    let mark = count.map_or(1, |count| count.min(MOST) as usize + 2);
    // SAFETY: A mark on this process's own window, a number and no pointer.
    unsafe {
        if GetPropW(window, MARK).0 as usize == mark {
            return;
        }
        let _ = SetPropW(window, MARK, Some(HANDLE(std::ptr::without_provenance_mut(mark))));
        NotifyWinEvent(EVENT_OBJECT_NAMECHANGE, window, OBJID_WINDOW.0, CHILDID_SELF as i32);
    }
}

/// The window is one of an app's, with nothing new said of it yet.
pub fn say_app(window: HWND) {
    if said(window).is_none() {
        say_count(window, None);
    }
}

/// The window is no app's any more.
pub fn say_no_app(window: HWND) {
    // SAFETY: As above.
    unsafe {
        let _ = RemovePropW(window, MARK);
        NotifyWinEvent(EVENT_OBJECT_NAMECHANGE, window, OBJID_WINDOW.0, CHILDID_SELF as i32);
    }
}

/// What `window` said with [`say_count`]; `None` when it is no app's.
fn said(window: HWND) -> Option<Option<u32>> {
    // SAFETY: Reads a mark of a window, which may be gone: there is none then.
    let mark = unsafe { GetPropW(window, MARK) }.0 as usize;
    let mark = u32::try_from(mark).ok()?.checked_sub(1)?;
    Some(mark.checked_sub(1).map(|count| count.min(MOST)))
}

/// A window of an app, shown or not: one that goes on with its window closed still counts.
struct AppWindow {
    window: isize,
    key: String,
    count: Option<u32>,
}

static WINDOWS: Mutex<Vec<AppWindow>> = Mutex::new(Vec::new());

fn windows() -> MutexGuard<'static, Vec<AppWindow>> {
    WINDOWS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The id `window` says is its program's, when that is one of these apps'.
fn id_said(window: HWND) -> Option<String> {
    let _com = ComStaGuard::init();
    // SAFETY: Reads one property of a window; one that is gone has none.
    let said = unsafe { SHGetPropertyStoreForWindow::<IPropertyStore>(window).ok()?.GetValue(&ID).ok()? };
    site_app_key(&said.to_string())
}

/// What the Dock has `window` under, when it is a window of one of these apps. Costs one question to
/// any other window, and more only once to these.
pub(crate) fn key_of(window: HWND) -> Option<String> {
    said(window)?;
    let raw = window.0 as isize;
    if let Some(known) = windows().iter().find(|known| known.window == raw) {
        return Some(known.key.clone());
    }
    let key = id_said(window)?;
    let mut all = windows();
    if !all.iter().any(|known| known.window == raw) {
        // How much is new in it is for `heard` to say, which tells the Dock too.
        all.push(AppWindow { window: raw, key: key.clone(), count: None });
    }
    Some(key)
}

/// Something happened to a window of the desktop: whether more or less is new in an app than was, the
/// Dock is told.
pub(crate) fn heard(event: u32, window: HWND) {
    let raw = window.0 as isize;
    // One that is gone, or that went back to being Sonari's, takes what it counted with it.
    let forget = || {
        let mut all = windows();
        let at = all.iter().position(|known| known.window == raw)?;
        let gone = all.remove(at);
        gone.count.is_some().then_some(gone.key)
    };
    let changed = match (event, said(window)) {
        (EVENT_OBJECT_DESTROY, _) | (EVENT_OBJECT_NAMECHANGE, None) => forget(),
        (EVENT_OBJECT_NAMECHANGE | EVENT_OBJECT_SHOW, Some(count)) => key_of(window).and_then(|key| {
            let mut all = windows();
            let known = all.iter_mut().find(|known| known.window == raw)?;
            (std::mem::replace(&mut known.count, count) != count).then_some(key)
        }),
        _ => None,
    };
    if let Some(key) = changed {
        crate::custom_icons::changed(vec![key]);
    }
}

/// How much is new in the app `app_id`, in all of its windows: `Some(0)` of a number nobody said.
fn count_in(app_id: &str) -> Option<u32> {
    let all = windows();
    let counts = all.iter().filter(|known| known.key.eq_ignore_ascii_case(app_id)).filter_map(|known| known.count);
    counts.reduce(|sum, count| sum.saturating_add(count).min(MOST))
}

/// An app as it is written for Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Installed {
    key: String,
    name: String,
    program: String,
    icon: PathBuf,
    /// When the icon was written: another one has the same name.
    drawn: Option<SystemTime>,
    shortcuts: Vec<(String, String)>,
}

/// The apps there are, as last read; `None` before the first time.
static INSTALLED: Mutex<Option<Vec<Installed>>> = Mutex::new(None);
/// The ones that came since the Dock last asked.
static CAME: Mutex<Vec<PinnedApp>> = Mutex::new(Vec::new());
static CHANGES: AtomicU32 = AtomicU32::new(0);

fn installed() -> MutexGuard<'static, Option<Vec<Installed>>> {
    INSTALLED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The names of the keys below `path` of this user's; `None` when they cannot be told.
fn keys_below(path: &str) -> Option<Vec<String>> {
    struct Open(HKEY);
    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: Opened below, and closed once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
    let mut raw = HKEY::default();
    // SAFETY: Opens a key of this user's to read it, closed when dropped.
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(path), None, KEY_ENUMERATE_SUB_KEYS, &raw mut raw) }.ok().ok()?;
    let key = Open(raw);
    let mut names = Vec::new();
    // The longest name of a key is 255 characters.
    let mut name = [0u16; 256];
    for n in 0.. {
        let mut len = name.len() as u32;
        // SAFETY: Writes at most `len` characters, and how many they were.
        let done = unsafe { RegEnumKeyExW(key.0, n, Some(PWSTR(name.as_mut_ptr())), &raw mut len, None, None, None, None) };
        if done.is_err() {
            break;
        }
        names.push(String::from_utf16_lossy(&name[..len as usize]));
    }
    Some(names)
}

/// The apps written below `programs`; `None` when that cannot be read, which says nothing of them.
fn read_installed(programs: &str) -> Option<Vec<Installed>> {
    let read = |id: String| {
        let key = site_app_key(&id)?;
        let place = format!(r"{programs}\{id}");
        let value = |name: &str| hkcu_str(&place, Some(name)).filter(|value| !value.is_empty());
        let icon = PathBuf::from(value("IconUri").unwrap_or_default());
        Some(Installed {
            key,
            name: value("DisplayName")?,
            program: value(PROGRAM).unwrap_or_default(),
            drawn: std::fs::metadata(&icon).and_then(|icon| icon.modified()).ok(),
            icon,
            shortcuts: read_shortcuts(&value(SHORTCUTS).unwrap_or_default()),
        })
    };
    Some(keys_below(programs)?.into_iter().filter_map(read).collect())
}

/// [`SHORTCUTS`] as it is written.
pub fn shortcuts_said<'a>(shortcuts: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let plain = |text: &str| text.replace(['\t', '\n', '\r'], " ");
    shortcuts.map(|(name, url)| format!("{}\t{}", plain(name), plain(url))).collect::<Vec<_>>().join("\n")
}

fn read_shortcuts(said: &str) -> Vec<(String, String)> {
    let web = |url: &str| url.starts_with("https://") || url.starts_with("http://");
    let read = |line: &str| line.split_once('\t').filter(|(name, url)| !name.trim().is_empty() && web(url)).map(|(name, url)| (name.trim().to_owned(), url.to_owned()));
    said.lines().filter_map(read).take(8).collect()
}

/// The Dock starts: which apps there are, and which of their windows are open.
pub fn start() {
    extern "system" fn each(window: HWND, _: LPARAM) -> BOOL {
        heard(EVENT_OBJECT_SHOW, window);
        true.into()
    }
    // SAFETY: Asks each window of the desktop in turn, on this thread, before it returns.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(0)) };
    reload();
}

/// Sonari said that an app came, changed or went, or the Dock starts: they are read again, and every
/// Dock hears of it. The ones there were at the start are not new.
pub fn reload() {
    let Some(now) = read_installed(PROGRAMS) else {
        return;
    };
    let mut kept = installed();
    let before = kept.replace(now.clone());
    drop(kept);
    set_site_app_names(now.iter().map(|app| (app.key.clone(), app.name.clone())).collect::<BTreeMap<_, _>>());
    let Some(before) = before.filter(|before| *before != now) else {
        return;
    };
    let (came, touched) = differences(&before, &now);
    CAME.lock().unwrap_or_else(PoisonError::into_inner).extend(came);
    CHANGES.fetch_add(1, Ordering::AcqRel);
    crate::custom_icons::changed(touched);
}

/// The user's apps that are in `now` and were not in `before`, and every one that is not as it was.
fn differences(before: &[Installed], now: &[Installed]) -> (Vec<PinnedApp>, Vec<String>) {
    let was = |key: &str| before.iter().find(|app| app.key == key);
    let came = now.iter().filter(|app| was(&app.key).is_none() && is_users_site_app(&app.key) && !app.program.is_empty());
    let came = came.map(|app| PinnedApp { id: app.key.clone(), name: app.name.clone(), exec: app.program.clone(), args: site_app_args(&app.key) }).collect();
    let changed = now.iter().filter(|app| was(&app.key) != Some(app)).map(|app| app.key.clone());
    let gone = before.iter().filter(|app| !now.iter().any(|other| other.key == app.key)).map(|app| app.key.clone());
    (came, changed.chain(gone).collect())
}

/// How many times apps came, changed or went in this process.
pub fn changes() -> u32 {
    CHANGES.load(Ordering::Acquire)
}

/// The apps installed since this was last asked, to be kept in the Dock.
pub fn take_new() -> Vec<PinnedApp> {
    std::mem::take(&mut *CAME.lock().unwrap_or_else(PoisonError::into_inner))
}

/// How the app `app_id` stands on this PC.
pub fn state_of(app_id: &str) -> SiteAppState {
    let all = installed();
    match all.as_ref().filter(|_| is_site_app(app_id)) {
        None => SiteAppState::Untold,
        Some(all) => all.iter().find(|app| app.key.eq_ignore_ascii_case(app_id)).map_or(SiteAppState::Gone, |app| SiteAppState::RunBy(app.program.clone())),
    }
}

/// The site's own shortcuts of the app `app_id`, the name and the address of each.
pub fn shortcuts(app_id: &str) -> Vec<(String, String)> {
    installed().iter().flatten().find(|app| app.key.eq_ignore_ascii_case(app_id)).map(|app| app.shortcuts.clone()).unwrap_or_default()
}

/// The icon of the app `app_id`. COM is to be started on this thread.
pub(crate) fn icon_of(app_id: &str) -> Option<IconBitmap> {
    let path = installed().iter().flatten().find(|app| app.key.eq_ignore_ascii_case(app_id)).map(|app| app.icon.clone())?;
    read_icon(&path)
}

fn read_icon(path: &Path) -> Option<IconBitmap> {
    let bytes = std::fs::read(path).ok()?;
    crate::custom_icons::read_picture(&bytes).map(with_margin)
}

/// `icon`, which fills its square as Windows' own places want it, with the room around it that the
/// Dock's own icons have: without it, it is larger than its neighbours.
///
/// Theirs are drawn on Apple's grid, a tile of 824 pixels in 1024, of which `without_margin` takes
/// 43 thousandths from each side: the tile is 0.88 of what is left.
fn with_margin(icon: IconBitmap) -> IconBitmap {
    const TILE: f32 = 824.0 / 1024.0 / (1.0 - 2.0 * 0.043);
    let (width, height) = (icon.width as usize, icon.height as usize);
    let room = (width as f32 * (1.0 / TILE - 1.0) / 2.0).round() as usize;
    let (across, down) = (width + 2 * room, height + 2 * room);
    let mut pixels = vec![0; across * down];
    for (y, row) in icon.bgra_premul.chunks_exact(width.max(1)).enumerate() {
        let from = (y + room) * across + room;
        pixels[from..from + width].copy_from_slice(row);
    }
    IconBitmap::new(across as u32, down as u32, pixels)
}

/// `icon` with how much is new in the app `app_id` on its corner, as on a Mac: part of the icon, so
/// that it grows and moves with it. Any other app's, and one with nothing new, is as it was.
pub(crate) fn with_count(app_id: &str, icon: IconBitmap) -> IconBitmap {
    thread_local! {
        static TEXT: RefCell<Option<TextEngine>> = const { RefCell::new(None) };
    }
    if !is_site_app(app_id) {
        return icon;
    }
    match count_in(app_id) {
        Some(count) => TEXT.with_borrow_mut(|text| counted(icon, count, text.get_or_insert_with(engine))),
        None => icon,
    }
}

fn engine() -> TextEngine {
    TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts())
}

/// `icon` with `count` on it; 0 is something new that is not counted, a mark with nothing in it.
fn counted(icon: IconBitmap, count: u32, text: &mut TextEngine) -> IconBitmap {
    const RED: u32 = 0xFF_FF3B30;
    let (width, height) = (icon.width as usize, icon.height as usize);
    let side = width.min(height) as f32;
    let words = match count {
        0 => String::new(),
        1..=999 => count.to_string(),
        _ => "999+".to_owned(),
    };
    let tall = side * if words.is_empty() { 0.24 } else { 0.34 };
    let size = tall * 0.68;
    let wide = (text.measure_width(&words, FontFace::Semibold, size) + tall * 0.52).max(tall).min(side);
    let at = RectF::new(width as f32 - side * 0.01 - wide, side * 0.01, wide, tall);
    let mut pixels = icon.bgra_premul;
    let mut canvas = Canvas::new(&mut pixels, width, height);
    canvas.fill_rounded_rect(at, tall * 0.5, RED);
    text.draw_text_centered(&mut canvas, &words, at, FontFace::Semibold, size, 0xFF_FFFFFF);
    IconBitmap::new(width as u32, height as u32, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(key: &str, name: &str) -> Installed {
        Installed {
            key: key.to_owned(),
            name: name.to_owned(),
            program: r"C:\Sonari\mako-sonari.exe".to_owned(),
            icon: PathBuf::new(),
            drawn: None,
            shortcuts: Vec::new(),
        }
    }

    #[test]
    fn a_new_app_is_kept_in_the_dock_and_one_that_changed_is_drawn_again() {
        let (one, two) = (app("mako.sonari.app.a1", "Mail"), app("mako.sonari.app.a2", "Chat"));
        let (came, touched) = differences(std::slice::from_ref(&one), &[one.clone(), two.clone()]);
        assert_eq!(came.len(), 1);
        assert_eq!((came[0].id.as_str(), came[0].name.as_str(), &came[0].args[..]), ("mako.sonari.app.a2", "Chat", &["--app=a2".to_owned()][..]));
        assert_eq!(touched, ["mako.sonari.app.a2"]);
        let called = app("mako.sonari.app.a1", "Work mail");
        let (came, touched) = differences(&[one.clone(), two.clone()], &[called]);
        assert!(came.is_empty(), "one that was there is not kept again, where the user may have taken it out");
        assert_eq!(touched, ["mako.sonari.app.a1", "mako.sonari.app.a2"]);
        let tried = app("mako.sonari.app.a1-0f3c99aa", "Test");
        assert!(differences(&[], &[tried]).0.is_empty(), "one of a Sonari being tried out stays out of the user's Dock");
    }

    #[test]
    fn the_sites_shortcuts_are_told_line_by_line() {
        let said = shortcuts_said([("New\tmail", "https://a.example/new"), ("Chat", "https://a.example/chat")].into_iter());
        assert_eq!(read_shortcuts(&said), [("New mail".to_owned(), "https://a.example/new".to_owned()), ("Chat".to_owned(), "https://a.example/chat".to_owned())]);
        assert!(read_shortcuts("Run\tcalc.exe\nno address\n\thttps://a.example/").is_empty());
        assert!(read_shortcuts("").is_empty());
    }

    #[test]
    fn the_count_is_on_the_corner_and_the_rest_of_the_icon_is_as_it_was() {
        let blue = 0xFF_2060C0;
        let plain = IconBitmap::new(128, 128, vec![blue; 128 * 128]);
        let mut text = engine();
        for (count, across) in [(0, 0.20..0.28), (3, 0.30..0.38), (42, 0.34..0.60), (5_000, 0.60..1.0)] {
            let with = counted(plain.clone(), count, &mut text);
            assert_eq!((with.width, with.height), (128, 128));
            let row = &with.bgra_premul[128 * 20..128 * 21];
            let touched = row.iter().filter(|pixel| **pixel != blue).count() as f32 / 128.0;
            assert!(across.contains(&touched), "{count}: {touched}");
            assert!(with.bgra_premul[128 * 64..].iter().all(|pixel| *pixel == blue), "{count}");
        }
    }

    #[test]
    fn an_apps_icon_is_as_large_as_its_neighbours_in_the_dock() {
        let blue = 0xFF_0A_84_FF;
        let icon = with_margin(IconBitmap::new(256, 256, vec![blue; 256 * 256]));
        assert!(icon.is_valid() && icon.width == icon.height);
        let solid = icon.bgra_premul.iter().filter(|pixel| **pixel == blue).count();
        assert_eq!(solid, 256 * 256, "nothing of it is cut or drawn again");
        let tile = 256.0 / icon.width as f32;
        let mut apple = vec![0; 1024 * 1024];
        (100..924).for_each(|y| apple[y * 1024 + 100..y * 1024 + 924].fill(blue));
        let neighbour = crate::app_icons::without_margin(IconBitmap::new(1024, 1024, apple));
        assert!((tile - 824.0 / neighbour.width as f32).abs() < 0.005, "{tile}");
    }

    /// What a Dock shows of the sites' apps whose windows are on the desktop this runs on, and their
    /// icons in `MAKO_SETTINGS_SNAPSHOT_DIR`.
    #[test]
    #[ignore = "needs a Sonari with apps running on a desktop of its own"]
    fn what_the_dock_shows_of_the_apps_that_run() {
        use shell_core::{DockConfig, DockModel};
        use shell_ports::WindowTracker;
        // SAFETY: Paired with this thread's end, which is the test's.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        start();
        let windows = crate::Win32WindowTracker.list_windows().unwrap();
        let mut model = DockModel::from_config(&DockConfig { pinned: Vec::new(), ..DockConfig::default() });
        model.sync_windows(&windows, std::process::id());
        let mut icons = crate::Win32IconProvider::new();
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        for (n, item) in model.items().iter().enumerate() {
            println!("item {n}: {} | {} | {:?} | running {} | shortcuts {:?}", item.app_id, item.display_name, item.args, item.is_running(), shortcuts(&item.app_id));
            let key = icons.ensure_icon(&item.app_id, &item.exec, item.windows.first().copied(), 256);
            let icon = icons.get_cached(&key).unwrap();
            let rgb: Vec<u8> = icon.bgra_premul.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            std::fs::write(dir.join(format!("dock-{n}.png")), crate::test_png::encode_png(icon.width, icon.height, &rgb)).unwrap();
        }
    }
}
