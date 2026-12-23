//! The icons people give apps in place of their own (Dock → right-click → Change Icon…).
//!
//! Each picture is a copy kept in one folder (`%LOCALAPPDATA%\MakoShell\icons` on Windows),
//! listed in `custom-icons.json` there by the app it belongs to: the same lowercase id the Dock
//! groups windows and keeps apps by (`DockItem::app_id`). Reading the pictures is the
//! platform's; this keeps the list, names the copies and fits pictures into a square.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::{CoreError, IconBitmap};

/// The list's file name, in the icons folder.
pub const CUSTOM_ICONS_FILE: &str = "custom-icons.json";

/// The kinds of picture a custom icon may be, by file extension, lowercase.
pub const CUSTOM_ICON_EXTENSIONS: [&str; 9] = [
    "png", "jpg", "jpeg", "ico", "bmp", "webp", "gif", "tif", "icns",
];

/// The longest app id part of a copy's file name.
const MAX_NAME_STEM: usize = 48;

/// One app's own icon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomIcon {
    /// The Dock's id of the app (`DockItem::app_id`), lowercase.
    pub app_id: String,
    /// The app's name as the Dock showed it, for Settings to list.
    #[serde(default)]
    pub name: String,
    /// The copy's file name in the icons folder.
    pub file: String,
}

/// Every app's own icon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomIconStore {
    #[serde(default = "store_version")]
    pub version: u32,
    #[serde(default)]
    pub icons: Vec<CustomIcon>,
}

fn store_version() -> u32 {
    1
}

impl Default for CustomIconStore {
    fn default() -> Self {
        Self {
            version: store_version(),
            icons: Vec::new(),
        }
    }
}

impl CustomIconStore {
    /// The list in `dir`; empty when there is none or it cannot be read. Entries naming no
    /// plain file in the folder are dropped.
    pub fn load(dir: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(dir.join(CUSTOM_ICONS_FILE)) else {
            return Self::default();
        };
        Self::from_json(&text)
    }

    /// The list written as `text`; empty when it does not parse.
    pub fn from_json(text: &str) -> Self {
        let mut store: Self = serde_json::from_str(text).unwrap_or_default();
        store
            .icons
            .retain(|icon| !icon.app_id.trim().is_empty() && is_plain_file_name(&icon.file));
        for icon in &mut store.icons {
            icon.app_id = icon.app_id.to_ascii_lowercase();
        }
        let mut seen = Vec::new();
        store.icons.retain(|icon| {
            let first = !seen.contains(&icon.app_id);
            seen.push(icon.app_id.clone());
            first
        });
        store
    }

    /// Writes the list into `dir`, whole or not at all.
    pub fn save(&self, dir: &Path) -> Result<(), CoreError> {
        let io = |source| CoreError::ConfigIo {
            path: dir.display().to_string(),
            source,
        };
        std::fs::create_dir_all(dir).map_err(io)?;
        let json = serde_json::to_string_pretty(self)?;
        static WRITE_ID: AtomicU64 = AtomicU64::new(0);
        let id = WRITE_ID.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".custom-icons-{}-{id}.tmp", std::process::id()));
        let path = dir.join(CUSTOM_ICONS_FILE);
        let write = || -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            let result = file.write_all(json.as_bytes());
            drop(file);
            result
                .and_then(|()| std::fs::rename(&temp, &path))
                .inspect_err(|_| {
                    let _ = std::fs::remove_file(&temp);
                })
        };
        write().map_err(io)
    }

    /// The icon of `app_id`, if it has one.
    pub fn get(&self, app_id: &str) -> Option<&CustomIcon> {
        self.icons
            .iter()
            .find(|icon| icon.app_id.eq_ignore_ascii_case(app_id))
    }

    /// Where the copy of `app_id`'s icon is in `dir`, if it has one.
    pub fn path_of(&self, dir: &Path, app_id: &str) -> Option<PathBuf> {
        self.get(app_id)
            .filter(|icon| is_plain_file_name(&icon.file))
            .map(|icon| dir.join(&icon.file))
    }

    /// Gives `app_id` the copy `file`. Returns the file of the icon it replaces, if any.
    pub fn set(&mut self, app_id: &str, name: &str, file: &str) -> Option<String> {
        let app_id = app_id.to_ascii_lowercase();
        let entry = CustomIcon {
            app_id: app_id.clone(),
            name: name.trim().to_string(),
            file: file.to_string(),
        };
        match self.icons.iter_mut().find(|icon| icon.app_id == app_id) {
            Some(icon) => {
                let old = std::mem::replace(icon, entry);
                (old.file != file).then_some(old.file)
            }
            None => {
                self.icons.push(entry);
                None
            }
        }
    }

    /// Gives `app_id` its own icon back. Returns the file it no longer needs, if it had one.
    pub fn remove(&mut self, app_id: &str) -> Option<String> {
        let at = self
            .icons
            .iter()
            .position(|icon| icon.app_id.eq_ignore_ascii_case(app_id))?;
        Some(self.icons.remove(at).file)
    }

    /// The apps whose icon differs between `self` and `other`: given, changed or taken back.
    pub fn changed_apps(&self, other: &Self) -> Vec<String> {
        let mut changed: Vec<String> = Vec::new();
        for icon in &self.icons {
            if other.get(&icon.app_id).map(|o| &o.file) != Some(&icon.file) {
                changed.push(icon.app_id.clone());
            }
        }
        for icon in &other.icons {
            if self.get(&icon.app_id).is_none() {
                changed.push(icon.app_id.clone());
            }
        }
        changed
    }

    /// The names of the apps with an icon of their own, as Settings lists them.
    pub fn names(&self) -> Vec<String> {
        self.icons
            .iter()
            .map(|icon| {
                if icon.name.is_empty() {
                    icon.app_id.clone()
                } else {
                    icon.name.clone()
                }
            })
            .collect()
    }
}

/// The lowercase extension of `path` when it is a kind of picture a custom icon may be.
pub fn custom_icon_extension(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    CUSTOM_ICON_EXTENSIONS
        .contains(&ext.as_str())
        .then_some(ext)
}

/// The name of the copy of a picture with extension `ext` for `app_id`. `stamp` keeps each
/// copy's name new, so a picture in use is never written over.
pub fn custom_icon_file_name(app_id: &str, ext: &str, stamp: u64) -> String {
    let stem: String = app_id
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(MAX_NAME_STEM)
        .collect();
    let stem = if stem.is_empty() { "app".into() } else { stem };
    let ext: String = ext
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .take(8)
        .collect();
    let ext = if ext.is_empty() { "img".into() } else { ext };
    format!("{stem}-{stamp:x}.{ext}")
}

/// Whether `name` is a file name alone: no folder, no way out of the icons folder.
fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && name != CUSTOM_ICONS_FILE
}

/// Straight RGBA, `side` × `side`, as premultiplied BGRA.
pub fn rgba_to_bitmap(side: u32, rgba: &[u8]) -> Option<IconBitmap> {
    let count = (side as usize).checked_mul(side as usize)?;
    if side == 0 || rgba.len() != count * 4 {
        return None;
    }
    let pixels = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            let a = u32::from(p[3]);
            let mul = |c: u8| (u32::from(c) * a + 127) / 255;
            (a << 24) | (mul(p[0]) << 16) | (mul(p[1]) << 8) | mul(p[2])
        })
        .collect();
    Some(IconBitmap::new(side, side, pixels))
}

/// `bitmap` centred on a transparent square as wide as its longer side: a picture that is not
/// square fits whole, never stretched.
pub fn fit_square(bitmap: IconBitmap) -> IconBitmap {
    if !bitmap.is_valid() || bitmap.width == bitmap.height {
        return bitmap;
    }
    let side = bitmap.width.max(bitmap.height);
    let (w, h, s) = (bitmap.width as usize, bitmap.height as usize, side as usize);
    let (left, top) = ((s - w) / 2, (s - h) / 2);
    let mut pixels = vec![0u32; s * s];
    for (y, row) in bitmap.bgra_premul.chunks_exact(w).enumerate() {
        let at = (top + y) * s + left;
        pixels[at..at + w].copy_from_slice(row);
    }
    IconBitmap::new(side, side, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mako-custom-icons-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_list_round_trips_through_its_folder() {
        let dir = temp_dir("round-trip");
        let mut store = CustomIconStore::default();
        assert_eq!(store.set("Notes", "Notes", "notes-1.png"), None);
        assert_eq!(store.set("tool", "", "tool-2.icns"), None);
        store.save(&dir).unwrap();

        let loaded = CustomIconStore::load(&dir);
        assert_eq!(loaded, store);
        assert_eq!(loaded.get("NOTES").unwrap().file, "notes-1.png");
        assert_eq!(loaded.path_of(&dir, "notes"), Some(dir.join("notes-1.png")));
        assert_eq!(loaded.names(), ["Notes", "tool"]);
        // No temporary file is left behind.
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_or_broken_list_is_empty_and_old_ones_load() {
        let dir = temp_dir("missing");
        assert_eq!(CustomIconStore::load(&dir), CustomIconStore::default());
        assert_eq!(
            CustomIconStore::from_json("{not json"),
            CustomIconStore::default()
        );
        // A list from before `name` and `version` existed.
        let old =
            CustomIconStore::from_json(r#"{"icons":[{"app_id":"Calc","file":"calc-1.png"}]}"#);
        assert_eq!(old.version, 1);
        assert_eq!(old.get("calc").unwrap().name, "");
        assert_eq!(old.icons[0].app_id, "calc");
    }

    #[test]
    fn files_outside_the_folder_are_never_listed() {
        let store = CustomIconStore::from_json(
            r#"{"icons":[
                {"app_id":"a","file":"..\\..\\secret.png"},
                {"app_id":"b","file":"C:\\x.png"},
                {"app_id":"c","file":"sub/x.png"},
                {"app_id":"d","file":".."},
                {"app_id":"e","file":"custom-icons.json"},
                {"app_id":"","file":"blank.png"},
                {"app_id":"f","file":"f-1.png"},
                {"app_id":"F","file":"f-2.png"}
            ]}"#,
        );
        assert_eq!(store.icons.len(), 1);
        assert_eq!(store.get("f").unwrap().file, "f-1.png");
    }

    #[test]
    fn setting_and_removing_say_which_copy_is_no_longer_needed() {
        let mut store = CustomIconStore::default();
        assert_eq!(store.set("app", "App", "app-1.png"), None);
        assert_eq!(
            store.set("APP", "App", "app-2.png"),
            Some("app-1.png".into())
        );
        assert_eq!(store.set("app", "App", "app-2.png"), None);
        assert_eq!(store.icons.len(), 1);
        assert_eq!(store.remove("App"), Some("app-2.png".into()));
        assert_eq!(store.remove("app"), None);
    }

    #[test]
    fn changed_apps_lists_given_changed_and_taken_back_icons() {
        let mut before = CustomIconStore::default();
        before.set("same", "", "same-1.png");
        before.set("changed", "", "changed-1.png");
        before.set("gone", "", "gone-1.png");
        let mut after = CustomIconStore::default();
        after.set("same", "", "same-1.png");
        after.set("changed", "", "changed-2.png");
        after.set("new", "", "new-1.png");
        let mut changed = after.changed_apps(&before);
        changed.sort();
        assert_eq!(changed, ["changed", "gone", "new"]);
    }

    #[test]
    fn copies_are_named_safely_and_by_kind() {
        assert_eq!(custom_icon_file_name("my app", "PNG", 255), "my_app-ff.png");
        assert_eq!(custom_icon_file_name("..\\x", "icns", 1), "___x-1.icns");
        assert_eq!(custom_icon_file_name("", "", 2), "app-2.img");
        let long = "a".repeat(200);
        assert!(custom_icon_file_name(&long, "png", 3).len() < 64);
        assert_eq!(
            custom_icon_extension(Path::new("C:\\x\\Icon.ICNS")),
            Some("icns".into())
        );
        assert_eq!(
            custom_icon_extension(Path::new("pic.jpeg")),
            Some("jpeg".into())
        );
        assert_eq!(custom_icon_extension(Path::new("notes.txt")), None);
        assert_eq!(custom_icon_extension(Path::new("noext")), None);
    }

    #[test]
    fn rgba_becomes_premultiplied_bgra() {
        let bmp = rgba_to_bitmap(1, &[255, 128, 0, 128]).unwrap();
        assert_eq!(bmp.bgra_premul, [0x8080_4000]);
        let opaque = rgba_to_bitmap(1, &[1, 2, 3, 255]).unwrap();
        assert_eq!(opaque.bgra_premul, [0xFF01_0203]);
        assert!(rgba_to_bitmap(2, &[0; 4]).is_none());
        assert!(rgba_to_bitmap(0, &[]).is_none());
    }

    #[test]
    fn pictures_that_are_not_square_are_centred_whole() {
        // 4 wide, 2 tall: one transparent row above and below.
        let wide = IconBitmap::new(4, 2, vec![0xFFFF_FFFF; 8]);
        let square = fit_square(wide);
        assert_eq!((square.width, square.height), (4, 4));
        let rows: Vec<u32> = square
            .bgra_premul
            .chunks(4)
            .map(|row| row.iter().filter(|&&p| p != 0).count() as u32)
            .collect();
        assert_eq!(rows, [0, 4, 4, 0]);

        // 1 wide, 3 tall: one column in the middle.
        let tall = IconBitmap::new(1, 3, vec![7; 3]);
        let square = fit_square(tall);
        assert_eq!((square.width, square.height), (3, 3));
        assert_eq!(square.bgra_premul, [0, 7, 0, 0, 7, 0, 0, 7, 0]);

        // Square pictures are left as they are.
        let same = IconBitmap::new(2, 2, vec![1, 2, 3, 4]);
        assert_eq!(fit_square(same.clone()), same);
    }
}
