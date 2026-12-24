//! Icons of Mako's own for other apps, as `.icns` files (or `.png`) in a folder: the Dock, the
//! launcher and `Alt+Tab` show one in place of the app's own.
//!
//! A file is for the app it is named after (`discord.icns`). `names.txt` beside the files has the
//! other names of an app (`code = vscode`: `Code.exe` has `vscode.icns`). The user's own folder,
//! `%APPDATA%\MakoShell\icons`, goes before the one beside `mako-shell.exe`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use shell_core::IconBitmap;

use crate::icons::downscale_area_premul;

static SHOWN: AtomicBool = AtomicBool::new(true);
static CHANGES: AtomicU32 = AtomicU32::new(0);

/// `Settings → Desktop & Dock`: whether apps have these icons. Whoever keeps icons of apps looks at
/// `changes` to know that they are out of date.
pub fn show(shown: bool) {
    if SHOWN.swap(shown, Ordering::Relaxed) != shown {
        CHANGES.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn changes() -> u32 {
    CHANGES.load(Ordering::Relaxed)
}

/// The files there are, by the name of the app each is for.
#[derive(Default)]
struct Shelf {
    /// The folders as they were looked through, and when each was last changed.
    folders: Vec<(PathBuf, Option<SystemTime>)>,
    files: HashMap<String, PathBuf>,
}

static SHELF: LazyLock<Mutex<Shelf>> = LazyLock::new(Mutex::default);

fn folders() -> Vec<PathBuf> {
    let own = std::env::var_os("APPDATA").map(|data| Path::new(&data).join("MakoShell").join("icons"));
    let with_mako = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("icons")));
    own.into_iter().chain(with_mako).collect()
}

impl Shelf {
    fn changed(folder: &Path) -> Option<SystemTime> {
        std::fs::metadata(folder).and_then(|data| data.modified()).ok()
    }

    /// Looks through the folders again if any has changed since.
    fn freshen(&mut self, folders: &[PathBuf]) {
        let now: Vec<_> = folders.iter().map(|folder| (folder.clone(), Self::changed(folder))).collect();
        if now != self.folders {
            self.files.clear();
            for folder in folders {
                self.take(folder);
            }
            self.folders = now;
        }
    }

    /// Adds what is in `folder`; a name taken already stays with who has it.
    fn take(&mut self, folder: &Path) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        let mut here: HashMap<String, PathBuf> = HashMap::new();
        for path in entries.flatten().map(|entry| entry.path()) {
            let is = |end: &str| path.extension().is_some_and(|own| own.eq_ignore_ascii_case(end));
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            // Of both kinds for one app, the one with every size.
            if is("icns") {
                here.insert(key_of(stem), path.clone());
            } else if is("png") {
                here.entry(key_of(stem)).or_insert_with(|| path.clone());
            }
        }
        let others = std::fs::read_to_string(folder.join("names.txt")).unwrap_or_default();
        for (other, name) in others.lines().filter_map(|line| line.split_once('=')) {
            if let Some(path) = here.get(&key_of(name)).cloned() {
                here.entry(key_of(other)).or_insert(path);
            }
        }
        for (name, path) in here {
            self.files.entry(name).or_insert(path);
        }
    }

    /// The file for an app known by any of `names`, the surest first.
    fn find<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> Option<&Path> {
        names.into_iter().find_map(|name| {
            let whole = key_of(name);
            let bare = key_of(without_version(name));
            [whole, bare].into_iter().filter(|key| !key.is_empty()).find_map(|key| self.files.get(&key))
        }).map(PathBuf::as_path)
    }
}

/// A name with nothing but its letters and digits: `Visual Studio Code` and `visual-studio-code` are
/// the same, `Notepad++` and `Notepad` are not.
fn key_of(name: &str) -> String {
    let mut key = String::with_capacity(name.len());
    for letter in name.chars() {
        match letter {
            '+' => key.push_str("plus"),
            '#' => key.push_str("sharp"),
            _ if letter.is_alphanumeric() => key.extend(letter.to_lowercase()),
            _ => {}
        }
    }
    key
}

/// `name` without what tells its version: `Blender 5.0`, `REAPER (x64)`, `Photoshop 2026`.
fn without_version(name: &str) -> &str {
    let name = name.split('(').next().unwrap_or(name).trim();
    let tells = |word: &str| {
        let word = word.trim_start_matches(['v', 'V', 'x', 'X']);
        word.starts_with(|first: char| first.is_ascii_digit())
            && word.chars().all(|letter| letter.is_ascii_digit() || matches!(letter, '.' | '-' | '_'))
            || word.eq_ignore_ascii_case("64-bit")
            || word.eq_ignore_ascii_case("32-bit")
    };
    let mut rest = name;
    while let Some((before, last)) = rest.rsplit_once([' ', '-', '_']) {
        if !tells(last) || before.trim().is_empty() {
            break;
        }
        rest = before.trim();
    }
    rest
}

/// The names an app may be known by, the surest first: its program or its shortcut (`path`, also
/// `shell:AppsFolder\<id>`) and its id, then the telling parts of that id
/// (`5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App`).
fn names<'a>(path: &'a str, id: &'a str) -> Vec<&'a str> {
    /// Parts of an id that name no app.
    const COMMON: [&str; 14] = [
        "microsoft", "windows", "desktop", "squirrel", "electron", "application", "programs",
        "launcher", "client", "update", "setup", "helper", "stable", "store",
    ];
    const APPS: &str = "shell:AppsFolder\\";
    let packaged = path.get(..APPS.len()).is_some_and(|start| start.eq_ignore_ascii_case(APPS));
    let (program, packaged_id) = if packaged { ("", &path[APPS.len()..]) } else { (path, "") };
    // A site installed from a browser is run by the browser, and a game by its shop: neither is it.
    // Only the whole id tells which it is (`steam://rungameid/365670 = blender`).
    let another = |id: &str| id.contains("_crx_") || id.contains("_pwa_") || id.contains("://");
    if let Some(whole) = [id, packaged_id, path].into_iter().find(|id| another(id)) {
        return vec![whole];
    }
    let stem = |path: &'a str| {
        let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
        match file.rsplit_once('.') {
            Some((stem, end)) if matches!(end.to_ascii_lowercase().as_str(), "exe" | "lnk" | "url" | "appref-ms") => stem,
            _ => file,
        }
    };
    let mut all = vec![stem(program)];
    for id in [id, packaged_id] {
        all.push(stem(id));
        // With folders in it, it is where the program is: their names are not the app's.
        if !id.contains(['\\', '/']) {
            all.extend(id.split(['.', '_', '!']).filter(|part| {
                part.len() >= 5 && !COMMON.iter().any(|common| part.eq_ignore_ascii_case(common))
            }));
        }
    }
    all.retain(|name| !name.is_empty());
    all
}

/// Whether apps are shown with Mako's icons, and those it has none for on a square of the same shape
/// (`icon_square`).
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
}

/// Mako's icon for an app, at most `side` pixels wide, if there is one and they are shown. COM is
/// to be started on this thread.
pub(crate) fn icon_of(path: &str, id: &str, side: u32) -> Option<IconBitmap> {
    if !shown() {
        return None;
    }
    let file = {
        let mut shelf = SHELF.lock().unwrap_or_else(PoisonError::into_inner);
        shelf.freshen(&folders());
        shelf.find(names(path, id))?.to_owned()
    };
    read(&file, side)
}

fn read(file: &Path, side: u32) -> Option<IconBitmap> {
    let bytes = std::fs::read(file).ok()?;
    let picture = if bytes.starts_with(b"icns") { picture_in(&bytes, side + side / 8)? } else { &bytes };
    let decoded = crate::finder_fs::decode_wic_bytes_scaled(picture, 1024, 1024).ok()?;
    decoded.is_valid().then(|| downscale_area_premul(without_margin(decoded), side))
}

/// An icon drawn on Apple's grid has a tile of 824 pixels in 1024, which is smaller than the tiles
/// of Finder and the Dock's own icons: what is empty around it goes, up to their size.
pub(crate) fn without_margin(icon: IconBitmap) -> IconBitmap {
    const FAINT: u32 = 12;
    let side = icon.width as usize;
    let cut = side * 43 / 1000;
    let clear = |x: usize, y: usize| icon.bgra_premul[y * side + x] >> 24 <= FAINT;
    let inside = |v: usize| (cut..side - cut).contains(&v);
    let empty = || (0..side).all(|y| (0..side).all(|x| (inside(x) && inside(y)) || clear(x, y)));
    if icon.width != icon.height || cut == 0 || !empty() {
        return icon;
    }
    let left = side - 2 * cut;
    let rows = icon.bgra_premul.chunks_exact(side).skip(cut).take(left);
    let pixels = rows.flat_map(|row| &row[cut..cut + left]).copied().collect();
    IconBitmap::new(left as u32, left as u32, pixels)
}

/// Of the pictures in an `.icns`, the smallest PNG at least `side` pixels wide, or else the largest.
/// (Old files have pictures of other kinds too, which are passed over.)
fn picture_in(icns: &[u8], side: u32) -> Option<&[u8]> {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    let long = |at: usize| Some(u32::from_be_bytes(icns.get(at..at + 4)?.try_into().ok()?));
    let mut best: Option<(u32, &[u8])> = None;
    let mut at = 8;
    while let Some(length) = long(at + 4) {
        let length = length as usize;
        // A length shorter than its own heading, or past the end: a broken file.
        let Some(data) = icns.get(at + 8..at.checked_add(length)?) else {
            break;
        };
        if data.starts_with(PNG) && let Some(width) = long(at + 8 + 16) {
            let better = best.is_none_or(|(kept, _)| {
                if kept < side { width > kept } else { width >= side && width < kept }
            });
            if better {
                best = Some((width, data));
            }
        }
        at += length;
    }
    best.map(|(_, data)| data)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As much of a PNG as is looked at: its signature, and its width in its first heading.
    fn png(width: u32) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(width.to_be_bytes());
        png.extend(width.to_be_bytes());
        png
    }

    fn icns(pictures: &[Vec<u8>]) -> Vec<u8> {
        let mut body = Vec::new();
        for picture in pictures {
            body.extend(b"ic07");
            body.extend((picture.len() as u32 + 8).to_be_bytes());
            body.extend(picture);
        }
        let mut file = b"icns".to_vec();
        file.extend((body.len() as u32 + 8).to_be_bytes());
        file.extend(body);
        file
    }

    #[test]
    fn the_smallest_picture_that_is_large_enough_is_taken() {
        let file = icns(&[png(16), b"old kind".to_vec(), png(128), png(1024), png(256)]);
        let width = |side| picture_in(&file, side).map(|data| u32::from_be_bytes(data[16..20].try_into().unwrap()));
        assert_eq!(width(84), Some(128));
        assert_eq!(width(128), Some(128));
        assert_eq!(width(200), Some(256));
        assert_eq!(width(4000), Some(1024), "the largest when none is");
        assert_eq!(width(10), Some(16));
    }

    #[test]
    fn only_an_empty_margin_is_cut() {
        let icon = |ink: std::ops::Range<usize>| {
            let pixels = (0..256 * 256).map(|at| {
                if ink.contains(&(at % 256)) && ink.contains(&(at / 256)) { 0xFF00_00FFu32 } else { 0 }
            });
            IconBitmap::new(256, 256, pixels.collect())
        };
        let cut = without_margin(icon(25..231));
        assert_eq!((cut.width, cut.height), (234, 234));
        assert_eq!(cut.bgra_premul[14 * 234 + 14], 0xFF00_00FF);
        assert_eq!(cut.bgra_premul[13 * 234 + 13], 0);
        assert_eq!(without_margin(icon(2..254)).width, 256, "an icon that fills its picture");
    }

    #[test]
    fn a_broken_file_is_no_icon_and_never_hangs() {
        assert!(picture_in(b"icns", 64).is_none());
        assert!(picture_in(b"icns\0\0\0\x10ic07\0\0\0\0", 64).is_none());
        let mut cut = icns(&[png(64), png(128)]);
        cut.truncate(cut.len() - 4);
        let kept = picture_in(&cut, 128).unwrap();
        assert_eq!(kept[16..20], 64u32.to_be_bytes(), "what is whole is still used");
        assert!(picture_in(b"icns\0\0\0\x10ic07\xFF\xFF\xFF\xFFabcd", 64).is_none());
    }

    #[test]
    fn an_app_is_found_by_its_program_its_shortcut_or_its_id() {
        let mut shelf = Shelf::default();
        for (name, file) in [
            ("discord", "discord"), ("code", "vscode"), ("whatsappdesktop", "whatsapp"), ("blender", "blender"),
            ("notepadplusplus", "npp"), ("reaper", "reaper"), ("7zip", "7zip"), ("photoshop", "ps"),
            ("steamrungameid365670", "blender"),
        ] {
            shelf.files.insert(name.into(), file.into());
        }
        let find = |path: &str, id: &str| {
            shelf.find(names(path, id)).and_then(|file| file.to_str().map(str::to_owned))
        };
        let start = |name: &str| format!(r"C:\ProgramData\Start Menu\Programs\{name}.lnk");
        for (path, id, file) in [
            (r"C:\Users\a\Discord\app-1.0\Discord.exe".to_owned(), "discord", "discord"),
            (r"C:\Apps\Code.exe".to_owned(), "", "vscode"),
            ("steam://rungameid/365670".to_owned(), "", "blender"),
            (r"shell:AppsFolder\steam://rungameid/365670".to_owned(), "", "blender"),
            ("".to_owned(), "5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App", "whatsapp"),
            (r"shell:AppsFolder\5319275A.WhatsAppDesktop_cv1g!App".to_owned(), "", "whatsapp"),
            (r"shell:AppsFolder\{6D80-77}\Discord\Code.exe".to_owned(), "", "vscode"),
            (start("Blender 5.0"), "", "blender"),
            (start("REAPER (x64)"), "", "reaper"),
            (start("Photoshop 2026"), "", "ps"),
            (start("7-Zip"), "", "7zip"),
            (start("Notepad++"), "", "npp"),
        ] {
            assert_eq!(find(&path, id).as_deref(), Some(file), "{path} {id}");
        }
        for (path, id) in [
            (r"C:\Windows\notepad.exe", ""),
            (r"C:\Discord\other.exe", ""),
            (r"shell:AppsFolder\{6D80-77}\Discord\other.exe", ""),
            (r"C:\Apps\Code.exe", "Code._crx_abcdef"),
            ("", "steam://rungameid/400"),
            ("steam://rungameid/400", ""),
            ("", ""),
        ] {
            assert_eq!(find(path, id), None, "{path} {id}");
        }
    }

    #[test]
    fn the_users_own_icons_go_first_and_new_files_are_seen() {
        let root = std::env::temp_dir().join(format!("mako-app-icons-{}", std::process::id()));
        let (own, shipped) = (root.join("own"), root.join("shipped"));
        for folder in [&own, &shipped] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(shipped.join("discord.icns"), "").unwrap();
        std::fs::write(shipped.join("vscode.icns"), "").unwrap();
        std::fs::write(shipped.join("vscode.png"), "").unwrap();
        std::fs::write(shipped.join("names.txt"), "Code = vscode\nGone = missing\n\n").unwrap();
        let folders = [own.clone(), shipped.clone()];
        let mut shelf = Shelf::default();
        shelf.freshen(&folders);
        assert_eq!(shelf.find(["Discord"]), Some(shipped.join("discord.icns").as_path()));
        assert_eq!(shelf.find(["Code"]), Some(shipped.join("vscode.icns").as_path()), "not the PNG");
        assert_eq!(shelf.find(["Gone"]), None);
        std::fs::write(own.join("Discord.png"), "").unwrap();
        // The clock of a folder may be coarse: told apart by hand.
        shelf.folders[0].1 = None;
        shelf.freshen(&folders);
        assert_eq!(shelf.find(["discord"]), Some(own.join("Discord.png").as_path()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Which apps of this computer have an icon, and how long one takes: put `icons` beside the
    /// test's program, and where to write in `MAKO_APP_ICONS_LIST`.
    #[test]
    #[ignore = "reads the apps installed here"]
    fn apps_here_that_have_an_icon() {
        use std::fmt::Write;
        let _com = crate::tracker::ComStaGuard::init();
        let mut list = String::new();
        let began = std::time::Instant::now();
        let mut sheet = vec![0xF0F0F0u32; 1200 * 1000];
        let mut found = 0u32;
        for item in crate::system_status::build_spotlight_catalog(&[], shell_core::Language::EnUs) {
            let mut shelf = SHELF.lock().unwrap();
            shelf.freshen(&folders());
            let file = shelf.find(names(&item.target, "")).map(Path::to_owned);
            drop(shelf);
            let drawn = icon_of(&item.target, "", 96);
            if let Some(icon) = &drawn {
                let (column, row) = (found as usize % 12, found as usize / 12);
                for (at, pixel) in icon.bgra_premul.iter().enumerate() {
                    let (x, y) = (at % icon.width as usize, at / icon.width as usize);
                    let under = &mut sheet[(row * 100 + y) * 1200 + column * 100 + x];
                    let left = 255 - (pixel >> 24);
                    let mixed = |shift: u32| {
                        ((pixel >> shift & 0xFF) + (*under >> shift & 0xFF) * left / 255).min(255) << shift
                    };
                    *under = mixed(0) | mixed(8) | mixed(16);
                }
                found += 1;
            }
            let slug = file.as_deref().and_then(Path::file_stem).and_then(|stem| stem.to_str());
            assert_eq!(slug.is_some(), drawn.is_some(), "{} is read", item.title);
            writeln!(list, "{}\t{}\t{}", slug.unwrap_or("-"), item.title, item.target).unwrap();
        }
        writeln!(list, "{found} in {:?}", began.elapsed()).unwrap();
        let to = PathBuf::from(std::env::var_os("MAKO_APP_ICONS_LIST").unwrap());
        let rgb: Vec<u8> = sheet.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        std::fs::write(to.with_extension("png"), crate::test_png::encode_png(1200, 1000, &rgb)).unwrap();
        std::fs::write(to, list).unwrap();
    }
}
