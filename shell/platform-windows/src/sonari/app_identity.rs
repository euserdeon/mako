//! What Windows knows of an app made of a site: a name, an icon and a program of its own, though
//! Sonari is what runs. It is its shortcut in the Start Menu, its line in Windows' list of apps, what
//! starts it with Windows, what its notifications are called, and what each of its windows says it is.
//! All of it is written for this user alone, and all of it goes when the app does.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use shell_core::IconBitmap;
use shell_core::sonari::web_apps::{WebApp, windows_id};
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, FOLDERID_RoamingAppData, ICustomDestinationList, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_LOADFROMFILE, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
};
use windows::core::{GUID, HSTRING, Interface};

use super::{app_icon, data_dir, image};
use crate::default_apps::{delete_hkcu_tree, delete_hkcu_value, hkcu_str, set_hkcu_str};
use crate::site_apps;
use crate::tracker::ComStaGuard;

/// The properties a window, or a shortcut, says what program it is with.
const fn of_program(pid: u32) -> PROPERTYKEY {
    PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C_2855_9F79_4B39_A8D0_E1D4_2DE1_D5F3), pid }
}
const ID: PROPERTYKEY = of_program(5);
const STARTS_AGAIN: PROPERTYKEY = of_program(2);
const ICON: PROPERTYKEY = of_program(3);
const NAME: PROPERTYKEY = of_program(4);
/// What a line of the menu of an icon in the taskbar says (`PKEY_Title`).
const TITLE: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xF29F_85E0_4FF9_1068_AB91_0800_2B27_B3D9), pid: 2 };

/// What starts Sonari with an app, and without its window.
pub(super) const APP_ARG: &str = "--app=";
pub(super) const AT_ARG: &str = "--app-at=";
pub(super) const UNSEEN_ARG: &str = "--unseen";
/// What Windows' list of apps starts to take one away.
pub(super) const REMOVE_ARG: &str = "--uninstall-app=";

const LIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const STARTS: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAMES: &str = site_apps::PROGRAMS;

/// What tells the apps of this Sonari from those of one whose files are somewhere else, as a test's
/// are: nothing in the user's own folder.
pub(super) fn mark() -> &'static str {
    static MARK: OnceLock<String> = OnceLock::new();
    MARK.get_or_init(|| {
        // SAFETY: The string is a copy the caller frees.
        let roaming = unsafe {
            let found = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None).ok();
            found.and_then(|name| {
                let path = name.to_string().ok().map(PathBuf::from);
                windows::Win32::System::Com::CoTaskMemFree(Some(name.0.cast()));
                path
            })
        };
        mark_of(&data_dir(), roaming.as_deref())
    })
}

fn mark_of(data: &Path, roaming: Option<&Path>) -> String {
    let own = roaming.is_none_or(|roaming| data.parent().is_some_and(|folder| folder.as_os_str().eq_ignore_ascii_case(roaming.as_os_str())));
    if own {
        return String::new();
    }
    let sum = data.to_string_lossy().to_lowercase().bytes().fold(0x811C_9DC5_u32, |sum, byte| (sum ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    format!("-{sum:08x}")
}

/// What Windows calls app `id`.
pub(super) fn own_id(id: &str) -> String {
    format!("{}{}", windows_id(id), mark())
}

/// `%APPDATA%\MakoShell\sonari-apps`: the icons of the apps.
pub(super) fn folder() -> PathBuf {
    data_dir().join("sonari-apps")
}

pub(super) fn picture_path(id: &str) -> PathBuf {
    folder().join(format!("{id}.png"))
}

/// The one its site has, kept for when the user goes back to it from another.
fn site_picture_path(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}-site.png"))
}

/// The icon as Windows reads it. Its name says what it was made of: Windows keeps the picture of a
/// name it has seen.
fn icon_path(id: &str) -> Option<PathBuf> {
    newest(&folder(), id)
}

fn newest(folder: &Path, id: &str) -> Option<PathBuf> {
    icons_in(folder, id).into_iter().max_by_key(|(n, _)| *n).map(|(_, path)| path)
}

/// The `.ico` files of app `id`, each with its number.
fn icons_in(folder: &Path, id: &str) -> Vec<(u32, PathBuf)> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let number = |name: &str| name.strip_prefix(id)?.strip_prefix('-')?.strip_suffix(".ico")?.parse().ok();
    files.filter_map(|file| Some((number(file.file_name().to_str()?)?, file.path()))).collect()
}

/// Keeps `icon` as app `id`'s. COM is to be started on this thread.
pub(super) fn keep_icon(id: &str, icon: &IconBitmap) -> bool {
    keep_icon_in(&folder(), id, icon)
}

fn keep_icon_in(folder: &Path, id: &str, icon: &IconBitmap) -> bool {
    let (Some(png), Some(ico)) = (image::png_of(icon), app_icon::ico(icon)) else {
        return false;
    };
    let before = icons_in(folder, id);
    let next = before.iter().map(|(n, _)| n + 1).max().unwrap_or(1);
    let written = std::fs::create_dir_all(folder).is_ok() && std::fs::write(folder.join(format!("{id}.png")), png).is_ok() && std::fs::write(folder.join(format!("{id}-{next}.ico")), ico).is_ok();
    if written {
        for (_, path) in before {
            let _ = std::fs::remove_file(path);
        }
    }
    written
}

/// Keeps `icon` as the one app `id`'s site has.
pub(super) fn keep_site_icon(id: &str, icon: &IconBitmap) {
    if let Some(png) = image::png_of(icon) {
        let _ = std::fs::write(site_picture_path(&folder(), id), png);
    }
}

pub(super) fn read_site_icon(id: &str) -> Option<IconBitmap> {
    image::decode_bytes(&std::fs::read(site_picture_path(&folder(), id)).ok()?, app_icon::SIDE)
}

/// The icon app `id` has. COM is to be started on this thread.
pub(super) fn read_icon(id: &str) -> Option<IconBitmap> {
    image::decode_bytes(&std::fs::read(picture_path(id)).ok()?, app_icon::SIDE)
}

fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mako-sonari.exe"))
}

fn command(exe: &Path, id: &str) -> String {
    format!("\"{}\" {APP_ARG}{id}", exe.display())
}

/// The user's own Start Menu.
fn menu() -> PathBuf {
    data_dir().parent().unwrap_or(Path::new(".")).join(r"Microsoft\Windows\Start Menu\Programs")
}

/// Where the shortcut of an app called `name` may be, the best first: another program's of that name
/// is not written over.
fn shortcut_paths(menu: &Path, name: &str) -> impl Iterator<Item = PathBuf> {
    const WAYS: u32 = 9;
    (1..=WAYS).map(move |n| menu.join(if n == 1 { format!("{name}.lnk") } else { format!("{name} {n}.lnk") }))
}

fn is_shortcut_of(path: &Path, id: &str) -> bool {
    path.exists() && id_in(path).as_deref() == Some(own_id(id).as_str())
}

/// Where the registry's keys of an app are, below `HKCU`.
struct Keys {
    list: String,
    names: String,
    starts: String,
    start: String,
}

impl Keys {
    fn of(root: &str, id: &str) -> Self {
        let mark = mark();
        Self {
            list: format!(r"{root}{LIST}\MakoSonari-{id}{mark}"),
            names: format!(r"{root}{NAMES}\{}", own_id(id)),
            starts: format!("{root}{STARTS}"),
            start: format!("MakoSonari-{id}{mark}"),
        }
    }
}

/// Has Windows know `app`, or know it as it is now. `was` is the name its shortcut had.
pub(super) fn register(app: &WebApp, was: Option<&str>) {
    // Sonari looks after its apps before its first window, which starts it for the thread.
    let _com = ComStaGuard::init();
    if let Some(was) = was.filter(|was| *was != app.name) {
        remove_shortcut(&menu(), was, &app.id);
    }
    if let Err(error) = make_shortcut(&menu(), app, &exe()) {
        crate::probe_dwm_visual::capture_log(&format!("app {}: no shortcut, {error}", app.id));
    }
    if let Err(error) = write_keys("", app, &exe()) {
        crate::probe_dwm_visual::capture_log(&format!("app {}: {error}", app.id));
    }
    if let Err(error) = list_shortcuts(app, &exe()) {
        crate::probe_dwm_visual::capture_log(&format!("app {}: no list of shortcuts, {error}", app.id));
    }
    tell_dock();
}

/// Mako's Dock, if it runs, reads the apps again. A Sonari being tried out has none to show there.
fn tell_dock() {
    if mark().is_empty() {
        let _ = std::thread::Builder::new().name("sonari-tell-dock".into()).spawn(crate::custom_icons::tell_dock);
    }
}

/// As [`tell_dock`], said by the time it returns.
fn tell_dock_now() {
    if mark().is_empty() {
        crate::custom_icons::tell_dock();
    }
}

fn write_keys(root: &str, app: &WebApp, exe: &Path) -> Result<(), String> {
    let keys = Keys::of(root, &app.id);
    let icon = icon_path(&app.id);
    let shown = icon.as_ref().map_or_else(|| format!("{},0", exe.display()), |icon| icon.display().to_string());
    let host = shell_core::sonari::display_address(&app.url);
    for (name, value) in [
        ("DisplayName", app.name.as_str()),
        ("DisplayIcon", shown.as_str()),
        ("Publisher", host.as_str()),
        ("URLInfoAbout", app.url.as_str()),
        ("UninstallString", format!("\"{}\" {REMOVE_ARG}{}", exe.display(), app.id).as_str()),
    ] {
        set_hkcu_str(&keys.list, Some(name), value)?;
    }
    for name in ["NoModify", "NoRepair"] {
        set_hkcu_dword(&keys.list, name, 1)?;
    }
    set_hkcu_str(&keys.names, Some("DisplayName"), &app.name)?;
    set_hkcu_str(&keys.names, Some("IconUri"), &picture_path(&app.id).display().to_string())?;
    // For Mako's Dock, which starts the app and lists its site's shortcuts.
    set_hkcu_str(&keys.names, Some(site_apps::PROGRAM), &exe.display().to_string())?;
    let shortcuts = site_apps::shortcuts_said(app.shortcuts.iter().map(|one| (one.name.as_str(), one.url.as_str())));
    set_hkcu_str(&keys.names, Some(site_apps::SHORTCUTS), &shortcuts)?;
    if app.with_windows {
        // One that goes on with no window starts with none.
        let unseen = if app.goes_on { format!(" {UNSEEN_ARG}") } else { String::new() };
        set_hkcu_str(&keys.starts, Some(&keys.start), &format!("{}{unseen}", command(exe, &app.id)))?;
    } else {
        delete_hkcu_value(&keys.starts, &keys.start);
    }
    Ok(())
}

fn set_hkcu_dword(subkey: &str, name: &str, value: u32) -> Result<(), String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW};
    let (key, named) = (HSTRING::from(subkey), HSTRING::from(name));
    // SAFETY: Four bytes that outlive the call, in a key of this user's.
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, &named, REG_DWORD.0, Some(std::ptr::from_ref(&value).cast()), 4) }.ok().map_err(|error| format!("{name}: {error}"))
}

/// The site's own shortcuts, in the menu of the app's icon in Windows' taskbar and Start Menu.
fn list_shortcuts(app: &WebApp, exe: &Path) -> windows::core::Result<()> {
    let id = HSTRING::from(own_id(&app.id));
    // SAFETY: The shell's own objects, used on this COM thread; the strings outlive the calls.
    unsafe {
        let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        if app.shortcuts.is_empty() {
            // Most apps never had one, and then there is nothing to delete.
            let _ = list.DeleteList(&id);
            return Ok(());
        }
        list.SetAppID(&id)?;
        let mut room = 0;
        let _: IObjectArray = list.BeginList(&raw mut room)?;
        let lines: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        for one in app.shortcuts.iter().filter(|one| goes_in_a_command(&one.url)) {
            let line: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            line.SetPath(&HSTRING::from(exe.as_os_str()))?;
            line.SetArguments(&HSTRING::from(format!("{APP_ARG}{} {AT_ARG}{}", app.id, one.url)))?;
            if let Some(icon) = icon_path(&app.id) {
                line.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)?;
            }
            let says: IPropertyStore = line.cast()?;
            says.SetValue(&TITLE, &text(&one.name))?;
            says.Commit()?;
            lines.AddObject(&line)?;
        }
        list.AddUserTasks(&lines.cast::<IObjectArray>()?)?;
        list.CommitList()
    }
}

/// Whether `url` is one argument of a command line as it is.
fn goes_in_a_command(url: &str) -> bool {
    !url.contains(|c: char| c == '"' || c.is_whitespace() || c.is_control())
}

/// Windows forgets the lines [`list_shortcuts`] gave it for app `id`.
fn unlist_shortcuts(id: &str) {
    // SAFETY: As above.
    unsafe {
        if let Ok(list) = CoCreateInstance::<_, ICustomDestinationList>(&DestinationList, None, CLSCTX_INPROC_SERVER) {
            let _ = list.DeleteList(&HSTRING::from(own_id(id)));
        }
    }
}

/// Takes all of app `id`, called `name`, out of Windows.
pub(super) fn unregister(id: &str, name: &str) {
    forget(id, name);
    tell_dock();
}

/// As [`unregister`], for a program that Windows started to do only this and that ends next.
pub(super) fn unregister_and_end(id: &str, name: &str) {
    let _com = ComStaGuard::init();
    forget(id, name);
    tell_dock_now();
}

fn forget(id: &str, name: &str) {
    // Of one that is in no list kept, Windows has the name.
    let told = if name.is_empty() { hkcu_str(&Keys::of("", id).names, Some("DisplayName")) } else { None };
    if let Some(name) = told.as_deref().or(Some(name).filter(|name| !name.is_empty())) {
        remove_shortcut(&menu(), name, id);
    }
    remove_keys("", id);
    unlist_shortcuts(id);
    remove_files(&folder(), id);
}

/// Takes every app out of Windows, for when Sonari itself goes. What each is stays with what else the
/// user keeps in Sonari, and Windows knows them again if it comes back.
pub(super) fn unregister_all() {
    let _com = ComStaGuard::init();
    let kept = super::web_apps::Store::default();
    kept.load(super::default_library_path().with_file_name(super::web_apps::FILE));
    for app in kept.all() {
        remove_shortcut(&menu(), &app.name, &app.id);
        remove_keys("", &app.id);
        unlist_shortcuts(&app.id);
    }
    tell_dock_now();
}

fn remove_keys(root: &str, id: &str) {
    let keys = Keys::of(root, id);
    delete_hkcu_tree(&keys.list);
    delete_hkcu_tree(&keys.names);
    delete_hkcu_value(&keys.starts, &keys.start);
}

/// The icons of app `id`.
fn remove_files(folder: &Path, id: &str) {
    let _ = std::fs::remove_file(folder.join(format!("{id}.png")));
    let _ = std::fs::remove_file(site_picture_path(folder, id));
    for (_, path) in icons_in(folder, id) {
        let _ = std::fs::remove_file(path);
    }
    // Only when it is empty.
    let _ = std::fs::remove_dir(folder);
}

/// Whether Windows starts another Sonari for `app` than this one, one that is not there any more: it
/// is to be told again. One that still is there keeps it.
pub(super) fn is_astray(app: &WebApp) -> bool {
    let keys = Keys::of("", &app.id);
    match hkcu_str(&keys.list, Some("UninstallString")) {
        None => true,
        Some(command) => program_of(&command).is_some_and(|program| !Path::new(program).exists()),
    }
}

/// The program a command line starts.
fn program_of(command: &str) -> Option<&str> {
    match command.strip_prefix('"') {
        Some(rest) => rest.split_once('"').map(|(program, _)| program),
        None => command.split(' ').next(),
    }
}

fn text(value: &str) -> PROPVARIANT {
    PROPVARIANT::from(value)
}

fn make_shortcut(menu: &Path, app: &WebApp, exe: &Path) -> windows::core::Result<()> {
    let _ = std::fs::create_dir_all(menu);
    let ours = shortcut_paths(menu, &app.name).find(|path| is_shortcut_of(path, &app.id));
    let Some(place) = ours.or_else(|| shortcut_paths(menu, &app.name).find(|path| !path.exists())) else {
        return Err(windows::Win32::Foundation::ERROR_FILE_EXISTS.into());
    };
    let wide = |path: &Path| HSTRING::from(path.as_os_str());
    // SAFETY: The shell's own object, used on this COM thread; the strings outlive the calls.
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shortcut.SetPath(&wide(exe))?;
        shortcut.SetArguments(&HSTRING::from(format!("{APP_ARG}{}", app.id)))?;
        shortcut.SetDescription(&HSTRING::from(shell_core::sonari::display_address(&app.url)))?;
        if let Some(folder) = exe.parent() {
            shortcut.SetWorkingDirectory(&wide(folder))?;
        }
        if let Some(icon) = icon_path(&app.id) {
            shortcut.SetIconLocation(&wide(&icon), 0)?;
        }
        let says: IPropertyStore = shortcut.cast()?;
        says.SetValue(&ID, &text(&own_id(&app.id)))?;
        says.Commit()?;
        shortcut.cast::<IPersistFile>()?.Save(&wide(&place), true)
    }
}

/// Deletes the shortcut called `name` that is app `id`'s: another program's of that name stays.
fn remove_shortcut(menu: &Path, name: &str, id: &str) {
    for path in shortcut_paths(menu, name).filter(|path| is_shortcut_of(path, id)) {
        let _ = std::fs::remove_file(path);
    }
}

/// What the shortcut at `path` says its program is.
fn id_in(path: &Path) -> Option<String> {
    use windows::Win32::System::Com::STGM_READ;
    // SAFETY: Reads a file of the user's through the shell's own object, on this COM thread.
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shortcut.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path.as_os_str()), STGM_READ).ok()?;
        let value = shortcut.cast::<IPropertyStore>().ok()?.GetValue(&ID).ok()?;
        Some(value.to_string()).filter(|id| !id.is_empty())
    }
}

/// What a window of an app says it is, until it is dropped: Windows wants it taken back before the
/// window goes.
pub(super) struct Worn {
    hwnd: HWND,
    icons: [Option<HICON>; 2],
}

impl Worn {
    /// Window `hwnd` is of `app` from now on: its place in the taskbar, what starts it again from
    /// there, its name and its icon.
    pub(super) fn new(hwnd: HWND, app: &WebApp) -> Self {
        let mut worn = Self { hwnd, icons: [None, None] };
        worn.say(app);
        worn
    }

    /// The same of an app that changed.
    pub(super) fn say(&mut self, app: &WebApp) {
        let icon = icon_path(&app.id);
        let named = icon.as_ref().map(|icon| format!("{},0", icon.display()));
        // SAFETY: This thread's own window, whose properties are set here and taken back when this
        // is dropped.
        unsafe {
            if let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(self.hwnd) {
                let _ = store.SetValue(&ID, &text(&own_id(&app.id)));
                let _ = store.SetValue(&STARTS_AGAIN, &text(&command(&exe(), &app.id)));
                let _ = store.SetValue(&NAME, &text(&app.name));
                if let Some(named) = &named {
                    let _ = store.SetValue(&ICON, &text(named));
                }
                let _ = store.Commit();
                site_apps::say_app(self.hwnd);
            }
        }
        let before = std::mem::take(&mut self.icons);
        if let Some(icon) = icon {
            for (n, (which, side)) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)].into_iter().enumerate() {
                // SAFETY: Reads the picture from Sonari's own file; it is this value's to destroy, and
                // the window lets go of it first.
                unsafe {
                    let side = GetSystemMetrics(side).max(16);
                    // The larger one is drawn larger still in places.
                    let side = if which == ICON_BIG { side * 2 } else { side };
                    let Ok(handle) = LoadImageW(None, &HSTRING::from(icon.as_os_str()), IMAGE_ICON, side, side, LR_LOADFROMFILE) else {
                        continue;
                    };
                    let handle = HICON(handle.0);
                    SendMessageW(self.hwnd, WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(handle.0 as isize)));
                    self.icons[n] = Some(handle);
                }
            }
        }
        before.into_iter().flatten().for_each(let_go);
    }
}

fn let_go(icon: HICON) {
    // SAFETY: An icon this module loaded, which no window has any more.
    let _ = unsafe { DestroyIcon(icon) };
}

impl Drop for Worn {
    fn drop(&mut self) {
        site_apps::say_no_app(self.hwnd);
        // SAFETY: As in `say`; a window that is gone refuses, which is as good.
        unsafe {
            for which in [ICON_BIG, ICON_SMALL] {
                SendMessageW(self.hwnd, WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(0)));
            }
            if let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(self.hwnd) {
                for key in [STARTS_AGAIN, NAME, ICON, ID] {
                    let _ = store.SetValue(&key, &PROPVARIANT::default());
                }
                let _ = store.Commit();
            }
        }
        std::mem::take(&mut self.icons).into_iter().flatten().for_each(let_go);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::web_apps::whole_site;

    struct Place(PathBuf, String);

    impl Place {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("mako-app-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder, format!(r"Software\MakoShell-test-app-{name}-{}\", std::process::id()))
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
            delete_hkcu_tree(self.1.trim_end_matches('\\'));
        }
    }

    fn app(id: &str, name: &str) -> WebApp {
        let url = "https://chat.example/".to_string();
        WebApp { id: id.into(), name: name.into(), scope: whole_site(&url).unwrap(), url, ..WebApp::default() }
    }

    fn com() {
        // SAFETY: Each test has a thread of its own, which ends with it.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
    }

    #[test]
    fn only_a_sonari_kept_elsewhere_marks_its_apps() {
        let roaming = Path::new(r"C:\Users\me\AppData\Roaming");
        assert_eq!(mark_of(Path::new(r"c:\users\me\appdata\roaming\MakoShell"), Some(roaming)), "");
        let test = mark_of(Path::new(r"D:\test\MakoShell"), Some(roaming));
        assert_eq!(test.len(), 9);
        assert_ne!(test, mark_of(Path::new(r"D:\other\MakoShell"), Some(roaming)));
    }

    #[test]
    fn an_app_is_in_the_registry_and_then_is_not() {
        let place = Place::new("keys");
        let exe = Path::new(r"C:\Sonari\mako-sonari.exe");
        let mut chat = app("a1", "Chat");
        write_keys(&place.1, &chat, exe).unwrap();
        let keys = Keys::of(&place.1, "a1");
        assert_eq!(hkcu_str(&keys.list, Some("DisplayName")).as_deref(), Some("Chat"));
        assert_eq!(hkcu_str(&keys.list, Some("Publisher")).as_deref(), Some("chat.example"));
        assert_eq!(hkcu_str(&keys.list, Some("UninstallString")).as_deref(), Some(r#""C:\Sonari\mako-sonari.exe" --uninstall-app=a1"#));
        assert_eq!(hkcu_str(&keys.names, Some("DisplayName")).as_deref(), Some("Chat"));
        assert_eq!(hkcu_str(&keys.starts, Some(&keys.start)), None);
        (chat.with_windows, chat.goes_on) = (true, true);
        write_keys(&place.1, &chat, exe).unwrap();
        assert_eq!(hkcu_str(&keys.starts, Some(&keys.start)).as_deref(), Some(r#""C:\Sonari\mako-sonari.exe" --app=a1 --unseen"#));
        write_keys(&place.1, &app("a2", "Mail"), exe).unwrap();
        remove_keys(&place.1, "a1");
        assert_eq!((hkcu_str(&keys.list, Some("DisplayName")), hkcu_str(&keys.names, Some("DisplayName"))), (None, None));
        assert_eq!(hkcu_str(&keys.starts, Some(&keys.start)), None);
        assert!(hkcu_str(&Keys::of(&place.1, "a2").list, Some("DisplayName")).is_some(), "another's stays");
    }

    #[test]
    fn a_shortcut_says_whose_it_is_and_only_its_own_goes() {
        com();
        let place = Place::new("link");
        make_shortcut(&place.0, &app("a1", "Chat"), Path::new(r"C:\Windows\notepad.exe")).unwrap();
        let path = place.0.join("Chat.lnk");
        assert_eq!(id_in(&path).as_deref(), Some(own_id("a1").as_str()));
        remove_shortcut(&place.0, "Chat", "a2");
        assert!(path.exists(), "that one is another app's");
        remove_shortcut(&place.0, "Chat", "a1");
        assert!(!path.exists());
    }

    #[test]
    fn another_programs_shortcut_of_that_name_is_not_written_over() {
        com();
        let place = Place::new("taken");
        let theirs = place.0.join("Chat.lnk");
        std::fs::write(&theirs, "another program's").unwrap();
        let exe = Path::new(r"C:\Windows\notepad.exe");
        make_shortcut(&place.0, &app("a1", "Chat"), exe).unwrap();
        make_shortcut(&place.0, &app("a1", "Chat"), exe).unwrap();
        let names = || {
            let mut names: Vec<String> = std::fs::read_dir(&place.0).unwrap().flatten().map(|file| file.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        assert_eq!(names(), ["Chat 2.lnk", "Chat.lnk"], "one beside it, and only one");
        remove_shortcut(&place.0, "Chat", "a1");
        assert_eq!((names(), std::fs::read_to_string(&theirs).unwrap().as_str()), (vec!["Chat.lnk".to_string()], "another program's"));
    }

    #[test]
    fn a_new_icon_has_a_new_name() {
        com();
        let place = Place::new("icon");
        let red = IconBitmap::new(8, 8, vec![0xFF_FF0000; 64]);
        let icon = app_icon::made(&red, false, app_icon::SIDE);
        assert!(keep_icon_in(&place.0, "a1", &icon) && keep_icon_in(&place.0, "a10", &icon));
        assert_eq!(newest(&place.0, "a1"), Some(place.0.join("a1-1.ico")));
        assert!(keep_icon_in(&place.0, "a1", &icon));
        assert_eq!(newest(&place.0, "a1"), Some(place.0.join("a1-2.ico")));
        assert_eq!(icons_in(&place.0, "a1").len(), 1, "the one before goes");
        // Windows' own reader takes it, at each of its sizes.
        let file = HSTRING::from(place.0.join("a1-2.ico").as_os_str());
        for side in [16, 32, 256] {
            // SAFETY: Reads the test's own file, and lets go of the icon.
            let read = unsafe { LoadImageW(None, &file, IMAGE_ICON, side, side, LR_LOADFROMFILE) };
            let_go(HICON(read.expect("it reads").0));
        }
        let kept = image::decode_bytes(&std::fs::read(place.0.join("a1.png")).unwrap(), 256).unwrap();
        assert_eq!((kept.bgra_premul[0], kept.bgra_premul[128 * 256 + 128]), (0, 0xFF_FF0000));
        remove_files(&place.0, "a1");
        assert!(icons_in(&place.0, "a1").is_empty() && newest(&place.0, "a10").is_some());
    }

    #[test]
    fn the_program_of_a_command() {
        assert_eq!(program_of(r#""C:\A b\x.exe" --app=a1"#), Some(r"C:\A b\x.exe"));
        assert_eq!(program_of(r"C:\x.exe --app=a1"), Some(r"C:\x.exe"));
    }
}
