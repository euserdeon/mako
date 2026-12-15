//! What lies on the desktop: the files of the user's and the public Desktop folders, and disks.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use finder_core::{FileEntry, FileKind, TagColor, TagStore, compare_natural};
use shell_core::{DesktopPreferences, DesktopSort};
use shell_ports::FsEntryRaw;

/// Which item: its path, as Windows compares paths (letter case aside).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemKey(pub String);

impl ItemKey {
    pub fn of(path: &Path) -> Self {
        Self(path.to_string_lossy().to_lowercase())
    }
}

/// What kind of disk an item is, for the choices of what the desktop shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskKind {
    Hard,
    External,
    Optical,
    Server,
}

impl DiskKind {
    pub fn is_shown(self, prefs: &DesktopPreferences) -> bool {
        match self {
            Self::Hard => prefs.show_hard_disks,
            Self::External => prefs.show_external_disks,
            Self::Optical => prefs.show_optical_disks,
            Self::Server => prefs.show_servers,
        }
    }

    /// Whether it can be ejected.
    pub const fn ejects(self) -> bool {
        matches!(self, Self::External | Self::Optical)
    }
}

/// A file as the platform lists it, with what only the desktop asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawItem {
    pub raw: FsEntryRaw,
    /// The name to show, as the system would (`.lnk` and, when it hides them, extensions gone).
    pub label: String,
    /// When it was last opened, in Unix seconds.
    pub opened: i64,
}

/// One thing on the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopItem {
    pub key: ItemKey,
    pub entry: FileEntry,
    pub label: String,
    pub opened: i64,
    pub disk: Option<DiskKind>,
    /// The line under the name (`Show item info`), once it is known.
    pub info: Option<String>,
}

impl DesktopItem {
    pub fn from_raw(item: RawItem, tags: &TagStore) -> Self {
        let tags = tags.tags_for(&item.raw.path);
        Self {
            key: ItemKey::of(&item.raw.path),
            label: item.label,
            opened: item.opened,
            disk: None,
            info: None,
            entry: FileEntry::from_raw(item.raw, tags),
        }
    }

    pub fn from_disk(entry: FileEntry, kind: DiskKind) -> Self {
        Self {
            key: ItemKey::of(&entry.path),
            label: entry.name.clone(),
            opened: 0,
            disk: Some(kind),
            info: None,
            entry,
        }
    }

    pub fn path(&self) -> &PathBuf {
        &self.entry.path
    }

    /// A folder (and not a disk): files can be put into it.
    pub fn is_folder(&self) -> bool {
        self.entry.is_dir && self.disk.is_none()
    }

    /// When it came to the desktop. Windows keeps no such date: the creation date is the nearest,
    /// as a copied or a new file is created there.
    pub fn added(&self) -> i64 {
        self.entry.created_unix_secs
    }

    /// A program, or something that opens one: files dropped on it are opened with it.
    pub fn takes_drops(&self) -> bool {
        self.entry.is_dir || matches!(self.entry.kind, FileKind::Application | FileKind::Shortcut)
    }

    fn first_tag(&self) -> usize {
        self.entry
            .tags
            .iter()
            .filter_map(|tag| TagColor::ALL.iter().position(|color| color == tag))
            .min()
            .unwrap_or(TagColor::ALL.len())
    }
}

/// Files out of two folders that are one desktop: the user's come first, and a path is listed
/// once. Hidden and system files are left out by the platform.
pub fn merge(folders: impl IntoIterator<Item = Vec<RawItem>>, tags: &TagStore) -> Vec<DesktopItem> {
    let mut seen = HashSet::new();
    folders
        .into_iter()
        .flatten()
        .map(|raw| DesktopItem::from_raw(raw, tags))
        .filter(|item| seen.insert(item.key.clone()))
        .collect()
}

/// Puts `order`, places in `items`, in the order `sort` asks for. Disks always come first, as
/// Finder puts them, and the newest or largest before the rest where the sort is by that.
pub fn sort_places(items: &[DesktopItem], order: &mut [usize], sort: DesktopSort) {
    order.sort_by(|&a, &b| {
        let (a, b) = (&items[a], &items[b]);
        let by_name = || compare_natural(&a.label, &b.label).then_with(|| a.key.cmp(&b.key));
        b.disk
            .is_some()
            .cmp(&a.disk.is_some())
            .then_with(|| match sort {
                DesktopSort::None | DesktopSort::SnapToGrid | DesktopSort::Name => {
                    std::cmp::Ordering::Equal
                }
                DesktopSort::Kind => compare_natural(&a.entry.kind_label, &b.entry.kind_label),
                DesktopSort::LastOpened => b.opened.cmp(&a.opened),
                DesktopSort::Added => b.added().cmp(&a.added()),
                DesktopSort::Modified => {
                    b.entry.modified_unix_secs.cmp(&a.entry.modified_unix_secs)
                }
                DesktopSort::Created => b.entry.created_unix_secs.cmp(&a.entry.created_unix_secs),
                DesktopSort::Size => b.entry.size_bytes.cmp(&a.entry.size_bytes),
                DesktopSort::Tags => a.first_tag().cmp(&b.first_tag()),
            })
            .then_with(by_name)
    });
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A file or, with no extension and `dir`, a folder, for the tests of the whole crate.
    pub fn item(name: &str, dir: bool, modified: i64) -> DesktopItem {
        let path = PathBuf::from(r"C:\Users\me\Desktop").join(name);
        let extension = path
            .extension()
            .filter(|_| !dir)
            .map(|ext| ext.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let raw = FsEntryRaw {
            name: name.to_string(),
            path,
            is_dir: dir,
            is_hidden: false,
            is_system: false,
            is_symlink: false,
            size_bytes: if dir { 0 } else { name.len() as u64 * 1000 },
            modified_unix_secs: modified,
            created_unix_secs: modified,
            extension,
        };
        DesktopItem::from_raw(
            RawItem {
                raw,
                label: name.to_string(),
                opened: modified,
            },
            &TagStore::new(),
        )
    }

    pub fn disk(name: &str, kind: DiskKind) -> DesktopItem {
        let mut entry = item(name, true, 0).entry;
        entry.kind = FileKind::Drive;
        entry.path = PathBuf::from(format!(r"{}:\", name.chars().next().unwrap()));
        DesktopItem::from_disk(entry, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{disk, item};
    use super::*;

    fn sorted(items: &[DesktopItem], sort: DesktopSort) -> Vec<&str> {
        let mut order: Vec<usize> = (0..items.len()).collect();
        sort_places(items, &mut order, sort);
        order.iter().map(|&at| items[at].label.as_str()).collect()
    }

    #[test]
    fn every_order_puts_disks_first_and_settles_ties_by_name() {
        let items = [
            item("file 10.txt", false, 5),
            item("file 2.txt", false, 5),
            item("Album", true, 9),
            disk("E", DiskKind::External),
        ];
        assert_eq!(
            sorted(&items, DesktopSort::Name),
            ["E", "Album", "file 2.txt", "file 10.txt"],
            "numbers are read as numbers"
        );
        assert_eq!(
            sorted(&items, DesktopSort::Modified),
            ["E", "Album", "file 2.txt", "file 10.txt"]
        );
        assert_eq!(
            sorted(&items, DesktopSort::Size),
            ["E", "file 10.txt", "file 2.txt", "Album"]
        );
    }

    #[test]
    fn the_two_folders_are_one_desktop() {
        let raw = |name: &str| {
            let of = item(name, false, 1);
            RawItem {
                raw: FsEntryRaw {
                    name: name.into(),
                    path: of.path().clone(),
                    is_dir: false,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 0,
                    modified_unix_secs: 1,
                    created_unix_secs: 1,
                    extension: "txt".into(),
                },
                label: name.into(),
                opened: 1,
            }
        };
        let items = merge(
            [vec![raw("a.txt"), raw("b.txt")], vec![raw("A.TXT")]],
            &TagStore::new(),
        );
        let names: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(names, ["a.txt", "b.txt"]);
    }
}
