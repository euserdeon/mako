//! The apps the search and the launcher list: the Dock's, Mako's own and those Windows says are
//! installed (`shell:AppsFolder`, what its own Start menu is made of). Which of the latter are
//! apps is told in `shell_core::installed_apps`; here Windows is asked.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use shell_core::calendar::calendar_strings;
use shell_core::i18n::{
    calculator_strings_in, media_strings_in, notes_strings_in, sonari_strings_in, space_strings,
};
use shell_core::installed_apps::{ListedApp, Listing, Sorter};
use shell_core::{
    Language, PinnedApp, SpotlightItem, SpotlightItemKind, StartedApp, activity_strings_in,
    display_name_from_exe, fold_latin_lower, ui_strings,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, PROPERTYKEY};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_SAM_FLAGS, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2,
    KNOWN_FOLDER_FLAG, SHCreateItemFromParsingName, SHGetKnownFolderItem, SIGDN_NORMALDISPLAY,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR, w};

use crate::icons::companion_exe;
use crate::started_app::read_link;
use crate::system_status::take_com_string;
use crate::tracker::{ComStaGuard, to_wide_null};

const APPS_FOLDER: &str = r"shell:AppsFolder\";

/// `System.AppUserModel.ID`.
const APP_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9F4C_2855_9F79_4B39_A8D0_E1D4_2DE1_D5F3),
    pid: 5,
};
/// `System.AppUserModel.HostEnvironment`: 0 for a program, 1 and 2 for an app from a package.
const HOST: PROPERTYKEY = PROPERTYKEY { fmtid: APP_ID.fmtid, pid: 14 };
/// `System.Link.TargetParsingPath`.
const LINK_TARGET: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xB9B4_B3FC_2B51_4A42_B5D8_3241_46AF_CF25),
    pid: 2,
};
/// `System.Link.Arguments`.
const LINK_ARGUMENTS: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x436F_2667_14E2_4FEB_B30A_146C_53B5_B674),
    pid: 100,
};

/// Mako's own apps, by the names of their programs: they sit beside the Dock's.
const OWN: [&str; 9] = [
    "mako-finder.exe",
    "mako-sonari.exe",
    "mako-calendar.exe",
    "mako-calculator.exe",
    "mako-notes.exe",
    "mako-media.exe",
    "mako-activity.exe",
    "mako-settings.exe",
    "mako-space.exe",
];

/// How the app of Mako's whose program is `file` is called; `None` for any other.
fn own_name(file: &str, lang: Language) -> Option<String> {
    Some(match file.to_ascii_lowercase().as_str() {
        "mako-calendar.exe" => calendar_strings(lang).calendar.to_owned(),
        "mako-calculator.exe" => calculator_strings_in(lang).app_name.to_owned(),
        "mako-notes.exe" => notes_strings_in(lang).app_name.to_owned(),
        "mako-media.exe" => media_strings_in(lang).app_title.to_owned(),
        "mako-activity.exe" => activity_strings_in(lang).app_title.to_owned(),
        "mako-settings.exe" => ui_strings(lang).search_settings_category.to_owned(),
        "mako-space.exe" => space_strings(lang).app_name.to_owned(),
        "mako-sonari.exe" => sonari_strings_in(lang).app_title.to_owned(),
        "mako-finder.exe" => display_name_from_exe(file, ""),
        _ => return None,
    })
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn key_of(name: &str) -> String {
    fold_latin_lower(name.trim())
}

/// An entry of Windows' list, and what opens it.
struct Entry {
    app: ListedApp,
    open: String,
}

/// The apps and the tools the search finds, the Dock's own first.
pub(crate) fn apps(pinned: &[PinnedApp], lang: Language) -> Vec<SpotlightItem> {
    let _com = ComStaGuard::init();
    let entries = Some(listed_by_windows()).filter(|all| !all.is_empty()).unwrap_or_else(in_start_menu);
    // Listed or not: an app's counts of use are kept under its id or its program.
    for Entry { app, .. } in &entries {
        crate::launcher::usage::app_is_named(&app.id, &app.name);
        if app.args.is_empty() && app.there {
            crate::launcher::usage::app_is_named(&app.target, &app.name);
        }
    }
    let windows = std::env::var("SystemRoot").unwrap_or_default();
    arrange(pinned, &entries, &windows, &removers(), companion_exe, lang)
}

/// `beside` finds a program of Mako's by its name alone.
fn arrange(
    pinned: &[PinnedApp],
    entries: &[Entry],
    windows: &str,
    removers: &[String],
    beside: impl Fn(&str) -> Option<String>,
    lang: Language,
) -> Vec<SpotlightItem> {
    let s = ui_strings(lang);
    let listed: Vec<ListedApp> = entries.iter().map(|entry| entry.app.clone()).collect();
    let mut sorted = Sorter::new(&listed, windows, removers).sorted();
    let item = |listing: Listing, title: &str, target: &str| {
        let (kind, subtitle) = match listing {
            Listing::App => (SpotlightItemKind::App, s.search_apps),
            Listing::Tool => (SpotlightItemKind::Tool, s.launcher_kind_tools),
        };
        SpotlightItem {
            kind,
            title: title.trim().to_owned(),
            subtitle: subtitle.to_owned(),
            target: target.to_owned(),
        }
    };
    let mut items: Vec<SpotlightItem> = Vec::with_capacity(sorted.len() + pinned.len());
    let mut names: HashSet<String> = HashSet::new();

    // With arguments it is something of its own in a program (a site, a profile), which the
    // program alone would not open: the installed one, if there is, is listed below.
    for pin in pinned.iter().filter(|pin| !pin.is_launcher() && pin.args.is_empty()) {
        let own = own_name(file_name(&pin.exec), lang);
        let program = beside(&pin.exec).unwrap_or_else(|| pin.exec.clone());
        let same = sorted.iter().position(|&(at, _)| {
            let Entry { app, open } = &entries[at];
            let started = StartedApp::of(&app.target, &app.args).or_else(|| StartedApp::of_package(open));
            started.is_some_and(|started| started.is(&program))
        });
        let shown = match (own, same) {
            (Some(own), _) => item(Listing::App, &own, &program),
            // Called and opened as Windows does: a pin made from a window has a name of its own.
            (None, Some(at)) => {
                let (at, _) = sorted.remove(at);
                item(Listing::App, &entries[at].app.name, &entries[at].open)
            }
            (None, None) => item(Listing::App, &pin.name, &program),
        };
        names.insert(key_of(&pin.name));
        names.insert(key_of(&shown.title));
        if !items.iter().any(|other| key_of(&other.title) == key_of(&shown.title)) {
            items.push(shown);
        }
    }
    for (file, program) in OWN.iter().filter_map(|file| Some((file, beside(file)?))) {
        let own = own_name(file, lang).unwrap_or_default();
        if names.insert(key_of(&own)) {
            items.push(item(Listing::App, &own, &program));
        }
    }
    for (at, listing) in sorted {
        let Entry { app, open } = &entries[at];
        if names.insert(key_of(&app.name)) {
            items.push(item(listing, &app.name, open));
        }
    }
    items
}

// ---- Asking Windows ---------------------------------------------------------------------------

fn text_of(item: &IShellItem2, key: &PROPERTYKEY) -> String {
    // SAFETY: A property read off a live item; the string is ours to free.
    let text = unsafe { item.GetString(key) }.map(take_com_string);
    text.unwrap_or_default().trim().to_owned()
}

fn name_of(item: &IShellItem2) -> String {
    // SAFETY: As above.
    let name = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.map(take_com_string);
    name.unwrap_or_default().trim().to_owned()
}

/// Fills in what the disk tells about `app`, whose target and arguments are known.
fn look_at(mut app: ListedApp) -> ListedApp {
    if app.packaged {
        return app;
    }
    let ends = |end: &str| {
        let at = app.target.len().checked_sub(end.len());
        at.and_then(|at| app.target.get(at..)).is_some_and(|tail| tail.eq_ignore_ascii_case(end))
    };
    if ends(".url") {
        // A shortcut to an address, to a site or to a game: what it opens is written in it.
        if let Some(address) = address_in(Path::new(&app.target)) {
            app.target = address;
        }
    } else if ends(".exe") {
        app.console = is_console(Path::new(&app.target)).unwrap_or(false);
    }
    app.there = Path::new(&app.target).is_file();
    app.opens_folder = !app.args.is_empty() && Path::new(app.args.trim_matches('"')).is_dir();
    app
}

/// Everything in `shell:AppsFolder`. COM is to be started on this thread.
fn listed_by_windows() -> Vec<Entry> {
    // SAFETY: Read-only enumeration of a known folder.
    let all: windows::core::Result<IEnumShellItems> = unsafe {
        SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KNOWN_FOLDER_FLAG(0), None)
            .and_then(|folder| folder.BindToHandler(None, &BHID_EnumItems))
    };
    let Ok(all) = all else {
        return Vec::new();
    };
    let mut found = Vec::new();
    loop {
        let mut next: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: Room for one item, and where to write how many came.
        let more = unsafe { all.Next(&mut next, Some(&mut fetched)) };
        let Some(item) = next[0].take().filter(|_| more.is_ok() && fetched == 1) else {
            break;
        };
        let Ok(item) = item.cast::<IShellItem2>() else {
            continue;
        };
        let (name, id) = (name_of(&item), text_of(&item, &APP_ID));
        if name.is_empty() || id.is_empty() {
            continue;
        }
        // SAFETY: As for the texts.
        let packaged = unsafe { item.GetUInt32(&HOST) }.is_ok_and(|host| host != 0);
        let target = text_of(&item, &LINK_TARGET);
        let args = text_of(&item, &LINK_ARGUMENTS);
        let open = format!("{APPS_FOLDER}{id}");
        let app = look_at(ListedApp { name, id, packaged, target, args, ..ListedApp::default() });
        found.push(Entry { app, open });
    }
    found
}

/// The Start menu's shortcuts, for when Windows' own list cannot be had.
fn in_start_menu() -> Vec<Entry> {
    fn collect(dir: &Path, depth: u32, found: &mut Vec<Entry>) {
        let Ok(files) = std::fs::read_dir(dir) else {
            return;
        };
        for path in files.flatten().map(|file| file.path()) {
            if path.is_dir() {
                if depth < 4 {
                    collect(&path, depth + 1, found);
                }
                continue;
            }
            let link = path.to_string_lossy().into_owned();
            let is_link = path.extension().is_some_and(|end| end.eq_ignore_ascii_case("lnk"));
            let Some((target, args)) = is_link.then(|| read_link(&link)).flatten() else {
                continue;
            };
            // Windows shows its own apps in the user's language ("File Explorer.lnk").
            let own = || path.file_stem().map(|stem| stem.to_string_lossy().into_owned());
            let shown = shell_item(&link).map(|item| name_of(&item)).filter(|name| !name.is_empty());
            let name = shown.or_else(own).unwrap_or_default();
            let app = ListedApp { name, id: link.clone(), target, args, ..ListedApp::default() };
            found.push(Entry { app: look_at(app), open: link });
        }
    }
    let mut found = Vec::new();
    for root in ["ProgramData", "APPDATA"].iter().filter_map(std::env::var_os) {
        collect(&PathBuf::from(root).join(r"Microsoft\Windows\Start Menu\Programs"), 0, &mut found);
    }
    found
}

fn shell_item(target: &str) -> Option<IShellItem2> {
    let wide = to_wide_null(target);
    // SAFETY: A terminated name.
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()
}

/// What Windows calls an entry of its list, and the program and the arguments it opens (both empty
/// for an app from a package). `None` for a target that is not in that list.
pub(crate) fn listed(target: &str) -> Option<(String, String, String)> {
    let start = target.get(..APPS_FOLDER.len())?;
    if !start.eq_ignore_ascii_case(APPS_FOLDER) {
        return None;
    }
    let _com = ComStaGuard::init();
    let item = shell_item(target)?;
    Some((name_of(&item), text_of(&item, &LINK_TARGET), text_of(&item, &LINK_ARGUMENTS)))
}

/// The file `target` opens, where that is one: that of an app in Windows' list, or itself.
pub(crate) fn file_of(target: &str) -> Option<String> {
    let path = listed(target).map_or_else(|| target.to_owned(), |(_, program, _)| program);
    Path::new(&path).is_absolute().then_some(path)
}

/// The address in the shortcut to one at `path` (an `.ini` with `URL=` in it).
fn address_in(path: &Path) -> Option<String> {
    let mut text = Vec::new();
    std::fs::File::open(path).ok()?.take(16 * 1024).read_to_end(&mut text).ok()?;
    let text = String::from_utf8_lossy(&text);
    let is = |line: &&str| line.get(..4).is_some_and(|key| key.eq_ignore_ascii_case("URL="));
    text.lines().map(str::trim).find(is).map(|line| line[4..].trim().to_owned())
}

/// Whether the program at `path` is one for a console, by its header (`Subsystem`).
fn is_console(path: &Path) -> Option<bool> {
    const HEADER_AT: usize = 0x3C;
    const SUBSYSTEM_AT: u64 = 4 + 20 + 68;
    const CONSOLE: [u8; 2] = 3u16.to_le_bytes();
    let mut file = std::fs::File::open(path).ok()?;
    let mut start = [0u8; HEADER_AT + 4];
    file.read_exact(&mut start).ok()?;
    let at = u32::from_le_bytes(start[HEADER_AT..].try_into().ok()?);
    let mut subsystem = [0u8; 2];
    file.seek(SeekFrom::Start(u64::from(at) + SUBSYSTEM_AT)).ok()?;
    file.read_exact(&mut subsystem).ok()?;
    (start.starts_with(b"MZ")).then_some(subsystem == CONSOLE)
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: Opened by `RegOpenKeyExW` and owned here alone.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// The commands that programs here registered to be removed with.
fn removers() -> Vec<String> {
    let path = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall");
    texts_under(path, "", &[w!("UninstallString"), w!("QuietUninstallString")])
}

/// What `values` say in every key under `path`, of all users and of this one. `below` is where in
/// each of the keys they are.
pub(crate) fn texts_under(path: PCWSTR, below: &str, values: &[PCWSTR]) -> Vec<String> {
    let places: [(HKEY, REG_SAM_FLAGS); 3] = [
        (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        (HKEY_CURRENT_USER, KEY_WOW64_64KEY),
    ];
    let mut found = Vec::new();
    for (root, view) in places {
        let mut key = HKEY::default();
        // SAFETY: A terminated path and a valid out-pointer.
        if unsafe { RegOpenKeyExW(root, path, Some(0), KEY_READ | view, &mut key) } != ERROR_SUCCESS {
            continue;
        }
        let key = Key(key);
        // A bound, so a list changing meanwhile can never keep this going.
        for index in 0..8192 {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let room = PWSTR(name.as_mut_ptr());
            // SAFETY: The buffer is writable for the length given with it.
            let next = unsafe { RegEnumKeyExW(key.0, index, Some(room), &mut len, None, None, None, None) };
            if next != ERROR_SUCCESS {
                break;
            }
            let place = HSTRING::from(String::from_utf16_lossy(&name[..len as usize]) + below);
            found.extend(values.iter().filter_map(|&value| read_text(&key, PCWSTR(place.as_ptr()), value)));
        }
    }
    found
}

/// A text of the registry, with what it names of the environment (`%ProgramFiles%`) filled in.
fn read_text(key: &Key, under: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut text = [0u16; 2048];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: Terminated names, and a buffer writable for the length given with it.
    let read = unsafe {
        let to = Some(text.as_mut_ptr().cast());
        RegGetValueW(key.0, under, value, RRF_RT_REG_SZ, None, to, Some(&mut bytes))
    };
    let len = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
    (read == ERROR_SUCCESS && len > 0).then(|| String::from_utf16_lossy(&text[..len]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, target: &str, args: &str) -> Entry {
        let app = ListedApp {
            name: name.into(),
            id: name.into(),
            target: target.into(),
            args: args.into(),
            there: true,
            ..ListedApp::default()
        };
        Entry { app, open: format!("{APPS_FOLDER}{name}") }
    }

    fn pin(id: &str, name: &str, exec: &str, args: &[&str]) -> PinnedApp {
        PinnedApp {
            id: id.into(),
            name: name.into(),
            exec: exec.into(),
            args: args.iter().map(|&arg| arg.to_owned()).collect(),
        }
    }

    /// As with Notes and Calendar beside the Dock's program, and no other of Mako's.
    fn arranged(pinned: &[PinnedApp], entries: &[Entry]) -> Vec<(SpotlightItemKind, String, String)> {
        let beside = |file: &str| {
            let here = ["mako-notes.exe", "mako-calendar.exe"].contains(&file);
            here.then(|| format!(r"D:\Mako\{file}"))
        };
        let items = arrange(pinned, entries, r"C:\Windows", &[], beside, Language::PtBr);
        items.into_iter().map(|item| (item.kind, item.title, item.target)).collect()
    }

    fn app(title: &str, target: &str) -> (SpotlightItemKind, String, String) {
        (SpotlightItemKind::App, title.to_owned(), target.to_owned())
    }

    /// "mako-notes.exe" alone is nothing Windows can open.
    #[test]
    fn makos_own_apps_are_opened_by_their_whole_path_pinned_or_not() {
        let pinned = [pin("mako-notes", "Notes", "mako-notes.exe", &[])];
        let own = [app("Notas", r"D:\Mako\mako-notes.exe"), app("Calendário", r"D:\Mako\mako-calendar.exe")];
        assert_eq!(arranged(&pinned, &[]), own);
        assert_eq!(arranged(&[], &[]), [own[1].clone(), own[0].clone()]);
    }

    #[test]
    fn a_pinned_app_is_listed_once_as_windows_knows_it() {
        let entries = [
            entry("Alpha", r"C:\A\alpha.exe", ""),
            entry("Visual Editor", r"C:\Editor\code.exe", ""),
            entry("Chat", r"C:\Chat\Update.exe", "--processStart Chat.exe"),
            entry("Regedit", r"C:\Windows\regedit.exe", ""),
        ];
        let pinned = [
            pin("chat", "chat", r"C:\Chat\app-1.0\Chat.exe", &[]),
            pin("code", "Code", r"c:\editor\Code.exe", &[]),
            pin("portable", "Portable", r"E:\portable.exe", &[]),
        ];
        let found = arranged(&pinned, &entries);
        let titles: Vec<&str> = found.iter().map(|(_, title, _)| title.as_str()).collect();
        assert_eq!(titles, ["Chat", "Visual Editor", "Portable", "Calendário", "Notas", "Alpha", "Regedit"]);
        assert_eq!(found[1], app("Visual Editor", r"shell:AppsFolder\Visual Editor"));
        assert_eq!(found[2], app("Portable", r"E:\portable.exe"));
        assert_eq!(found[6].0, SpotlightItemKind::Tool);
    }

    /// Its program alone would open the browser.
    #[test]
    fn a_pinned_site_is_opened_as_the_installed_one() {
        let pinned = [
            pin("music", "Music", r"C:\B\browser.exe", &["--app-id=a"]),
            pin("gone", "Gone", r"C:\B\browser.exe", &["--app-id=b"]),
        ];
        let entries = [entry("Music", r"C:\B\browser.exe", "--app-id=a")];
        let found = arranged(&pinned, &entries);
        assert!(found.contains(&app("Music", r"shell:AppsFolder\Music")));
        assert!(!found.iter().any(|(_, title, target)| title == "Gone" || target == r"C:\B\browser.exe"));
    }

    #[test]
    fn what_is_written_in_files_tells_what_they_open() {
        let dir = std::env::temp_dir().join(format!("mako-installed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shortcut = dir.join("game.url");
        std::fs::write(&shortcut, "[InternetShortcut]\r\nIDList=\r\nurl=steam://rungameid/1\r\n").unwrap();
        assert_eq!(address_in(&shortcut).as_deref(), Some("steam://rungameid/1"));
        let program = |name: &str, subsystem: u8| {
            let mut data = vec![0u8; 0x80 + 94];
            data[..2].copy_from_slice(b"MZ");
            data[0x3C] = 0x80;
            data[0x80 + 92] = subsystem;
            let path = dir.join(name);
            std::fs::write(&path, data).unwrap();
            path
        };
        assert_eq!(is_console(&program("window.exe", 2)), Some(false));
        assert_eq!(is_console(&program("console.exe", 3)), Some(true));
        assert_eq!(is_console(&shortcut), None);
        assert_eq!(is_console(&dir.join("not there.exe")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the search lists on this computer, and how long it takes: where to write in
    /// `MAKO_APPS_LIST`.
    #[test]
    #[ignore = "reads the apps installed here"]
    fn apps_here() {
        use std::fmt::Write;
        use windows::Win32::System::Com::{COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx};
        // As the threads that ask have it: Mako's worker is in the multithreaded one.
        let read_in = |apartment: Option<COINIT>| {
            let reader = std::thread::spawn(move || {
                // SAFETY: A thread of its own, which ends with it.
                let _ = apartment.map(|kind| unsafe { CoInitializeEx(None, kind) });
                let began = std::time::Instant::now();
                let found = apps(&[], Language::PtBr);
                let took = began.elapsed();
                let resolved = found.iter().filter(|item| listed(&item.target).is_some()).count();
                (found, took, resolved)
            });
            reader.join().unwrap()
        };
        let mut text = String::new();
        let (found, took, resolved) = read_in(Some(COINIT_MULTITHREADED));
        writeln!(text, "{} in {took:?}, {resolved} lead somewhere", found.len()).unwrap();
        for apartment in [None, Some(COINIT_APARTMENTTHREADED)] {
            let (other, took, same) = read_in(apartment);
            println!("{} in {took:?} ({apartment:?})", other.len());
            assert!(other == found && same == resolved, "{apartment:?}");
        }
        println!("{text}");
        let _com = ComStaGuard::init();
        for item in &found {
            writeln!(text, "{:?}\t{}\t{}", item.kind, item.title, item.target).unwrap();
        }
        let listed: HashSet<&str> = found.iter().map(|item| item.target.as_str()).collect();
        for Entry { app, open } in listed_by_windows().iter().filter(|one| !listed.contains(one.open.as_str())) {
            writeln!(text, "-\t{}\t{}\t{}\t{open}", app.name, app.target, app.args).unwrap();
        }
        std::fs::write(std::env::var_os("MAKO_APPS_LIST").unwrap(), text).unwrap();
    }
}
