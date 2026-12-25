//! What a search looks for, and the way through the folders to find it.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use shell_core::i18n::{fill, finder_strings};
use shell_core::menu_bar::fold_latin_lower;
use shell_ports::FsEntryRaw;

use crate::format::format_bytes_short;
use crate::model::FileKind;

const DAY: i64 = 86_400;
const MB: u64 = 1024 * 1024;

/// The most files a search shows.
const MOST: usize = 5000;
/// How many folders are read at the same time, and how many each thread takes at once: what takes
/// long is waiting for the disk.
const HANDS: usize = 4;
const ARMFUL: usize = 16;
/// How often it tells of what it found meanwhile.
const EVERY: Duration = Duration::from_millis(150);

/// A kind of file a search can be kept to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    Folders,
    Applications,
    Documents,
    Pdfs,
    Images,
    Music,
    Movies,
    Code,
    Archives,
}

impl SearchKind {
    /// In the order of the menu.
    pub const ALL: [Self; 9] = [
        Self::Folders,
        Self::Applications,
        Self::Documents,
        Self::Pdfs,
        Self::Images,
        Self::Music,
        Self::Movies,
        Self::Code,
        Self::Archives,
    ];

    pub fn label(self) -> &'static str {
        let t = finder_strings();
        match self {
            Self::Folders => t.group_folders,
            Self::Applications => t.group_applications,
            Self::Documents => t.group_documents,
            Self::Pdfs => t.group_pdfs,
            Self::Images => t.group_images,
            Self::Music => t.group_music,
            Self::Movies => t.group_movies,
            Self::Code => t.group_code,
            Self::Archives => t.group_archives,
        }
    }

    fn holds(self, kind: FileKind) -> bool {
        match self {
            Self::Folders => kind == FileKind::Folder,
            Self::Applications => matches!(kind, FileKind::Application | FileKind::Shortcut),
            Self::Documents => matches!(kind, FileKind::Document | FileKind::Text | FileKind::Pdf),
            Self::Pdfs => kind == FileKind::Pdf,
            Self::Images => kind == FileKind::Image,
            Self::Music => kind == FileKind::Audio,
            Self::Movies => kind == FileKind::Video,
            Self::Code => kind == FileKind::Code,
            Self::Archives => kind == FileKind::Archive,
        }
    }
}

/// What a file has to be, beside its name, for a search to show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<SearchKind>,
    /// Changed today, or in so many days before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days: Option<u16>,
    /// Larger than so many megabytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over_mb: Option<u16>,
}

impl SearchFilter {
    /// The days and the sizes of the menu.
    pub const DAYS: [u16; 3] = [0, 7, 30];
    pub const SIZES_MB: [u16; 3] = [1, 100, 1024];

    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    pub fn days_label(days: u16) -> &'static str {
        let t = finder_strings();
        match days {
            0 => t.group_today,
            1..=7 => t.group_last_7_days,
            _ => t.group_last_30_days,
        }
    }

    pub fn size_label(megabytes: u16) -> String {
        fill(finder_strings().group_over, &[&format_bytes_short(u64::from(megabytes) * MB)])
    }

    /// All of it in a few words, or nothing when any file will do.
    pub fn label(&self) -> Option<String> {
        let parts: Vec<String> = [
            self.kind.map(|kind| kind.label().to_string()),
            self.days.map(|days| Self::days_label(days).to_string()),
            self.over_mb.map(Self::size_label),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// Whether `name` has `part` in it, whatever the case and the accents of both.
pub fn name_has(name: &str, part: &str) -> bool {
    if name.is_ascii() && part.is_ascii() {
        let (name, part) = (name.as_bytes(), part.as_bytes());
        return part.is_empty() || name.windows(part.len()).any(|window| window.eq_ignore_ascii_case(part));
    }
    fold_latin_lower(name).contains(&fold_latin_lower(part))
}

/// What a search looks for, ready to be held against each file.
#[derive(Debug, Clone)]
pub struct SearchTerms {
    words: Vec<String>,
    filter: SearchFilter,
    utc_offset_secs: i64,
    /// Now, in Unix seconds.
    now: i64,
}

impl SearchTerms {
    pub fn new(query: &str, filter: SearchFilter, utc_offset_secs: i32, now: i64) -> Self {
        let words = query.split_whitespace().map(fold_latin_lower).collect();
        Self { words, filter, utc_offset_secs: i64::from(utc_offset_secs), now }
    }

    fn day_of(&self, unix_secs: i64) -> i64 {
        (unix_secs + self.utc_offset_secs).div_euclid(DAY)
    }

    /// Every word is somewhere in the name, and the file is as the filter wants it.
    pub fn match_file(&self, file: &FsEntryRaw) -> bool {
        self.words.iter().all(|word| name_has(&file.name, word))
            && self.filter.kind.is_none_or(|kind| kind.holds(FileKind::from_extension(file.is_dir, &file.extension)))
            && self.filter.days.is_none_or(|days| {
                self.day_of(self.now) - self.day_of(file.modified_unix_secs) <= i64::from(days)
            })
            && self
                .filter
                .over_mb
                .is_none_or(|megabytes| !file.is_dir && file.size_bytes > u64::from(megabytes) * MB)
    }

    /// Goes through all that is in `roots`, what is nearest to them first, and through none of
    /// `skip`. `tell` hears of the files as they are found, and `stop` is asked at each folder.
    pub fn look_in(
        &self,
        roots: Vec<PathBuf>,
        skip: &[PathBuf],
        list: impl Fn(&Path) -> Vec<FsEntryRaw> + Sync,
        stop: impl Fn() -> bool + Sync,
        mut tell: impl FnMut(Vec<FsEntryRaw>),
    ) {
        let mut left = MOST;
        let mut found = Vec::new();
        let mut last_told = None::<Instant>;
        for root in roots {
            let mut folders = VecDeque::from([root]);
            while !folders.is_empty() {
                let next: Vec<PathBuf> = folders.drain(..folders.len().min(HANDS * ARMFUL)).collect();
                let files = list_all(&next, &list, &stop);
                if stop() {
                    return;
                }
                for file in files {
                    if file.is_dir
                        && !file.is_symlink
                        && !skip.iter().any(|skipped| same_path(skipped, &file.path))
                    {
                        folders.push_back(file.path.clone());
                    }
                    if left > 0 && self.match_file(&file) {
                        left -= 1;
                        found.push(file);
                    }
                }
                if !found.is_empty() && last_told.is_none_or(|told| told.elapsed() >= EVERY) {
                    tell(std::mem::take(&mut found));
                    last_told = Some(Instant::now());
                }
                if left == 0 {
                    break;
                }
            }
            if left == 0 {
                break;
            }
        }
        if !found.is_empty() {
            tell(found);
        }
    }
}

/// What is in `folders`, in their order, read by a few threads. Nothing more once told to `stop`.
fn list_all(
    folders: &[PathBuf],
    list: &(impl Fn(&Path) -> Vec<FsEntryRaw> + Sync),
    stop: &(impl Fn() -> bool + Sync),
) -> Vec<FsEntryRaw> {
    let read = |some: &[PathBuf]| -> Vec<FsEntryRaw> {
        some.iter().take_while(|_| !stop()).flat_map(|folder| list(folder)).collect()
    };
    if folders.len() < HANDS {
        return read(folders);
    }
    thread::scope(|scope| {
        let parts = folders.chunks(folders.len().div_ceil(HANDS));
        let hands: Vec<_> = parts.map(|some| scope.spawn(move || read(some))).collect();
        hands.into_iter().flat_map(|hand| hand.join().unwrap_or_default()).collect()
    })
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const NOW: i64 = 1_798_113_600; // 2026-12-24 12:00 UTC

    fn file(path: &str, size: u64, days_ago: i64) -> FsEntryRaw {
        let name = path.rsplit('/').next().unwrap();
        let extension = name.rsplit_once('.').map(|(_, ext)| ext.to_string()).unwrap_or_default();
        FsEntryRaw {
            name: name.into(),
            path: path.into(),
            is_dir: extension.is_empty(),
            is_hidden: false,
            is_system: false,
            is_symlink: false,
            size_bytes: size,
            modified_unix_secs: NOW - days_ago * DAY,
            created_unix_secs: NOW - days_ago * DAY,
            accessed_unix_secs: 0,
            extension,
        }
    }

    fn terms(query: &str, filter: SearchFilter) -> SearchTerms {
        SearchTerms::new(query, filter, 0, NOW)
    }

    #[test]
    fn a_name_is_found_by_its_words_whatever_the_accents() {
        let any = SearchFilter::default();
        let file = file("a/Relatório de Férias.pdf", 1, 0);
        for query in ["relatorio", "FÉRIAS", "ferias relatorio", "de fer", ".pdf"] {
            assert!(terms(query, any).match_file(&file), "{query}");
        }
        assert!(!terms("relatorio 2025", any).match_file(&file));
        assert!(name_has("Calendário", "calendario") && name_has("README.md", "readme"));
    }

    #[test]
    fn the_filter_keeps_to_a_kind_a_time_and_a_size() {
        let photo = file("a/photo.png", 5 * MB, 3);
        let is = |filter| terms("", filter).match_file(&photo);
        assert!(is(SearchFilter { kind: Some(SearchKind::Images), ..Default::default() }));
        assert!(!is(SearchFilter { kind: Some(SearchKind::Movies), ..Default::default() }));
        assert!(is(SearchFilter { days: Some(7), ..Default::default() }));
        assert!(!is(SearchFilter { days: Some(0), ..Default::default() }));
        assert!(is(SearchFilter { over_mb: Some(1), ..Default::default() }));
        assert!(!is(SearchFilter { over_mb: Some(100), ..Default::default() }));
        assert_eq!(SearchFilter::default().label(), None);
    }

    /// A disk with a file deeper than any limit, a folder to leave out and a link to go round in.
    fn disk() -> HashMap<PathBuf, Vec<FsEntryRaw>> {
        let mut disk = HashMap::new();
        let mut at = String::from("root");
        for depth in 0..12 {
            let deeper = format!("{at}/d{depth}");
            disk.insert(PathBuf::from(&at), vec![file(&deeper, 0, 0), file(&format!("{at}/note{depth}.txt"), 1, 0)]);
            at = deeper;
        }
        let mut round = file("root/round", 0, 0);
        round.is_symlink = true;
        let top = disk.get_mut(Path::new("root")).unwrap();
        top.push(round);
        top.push(file("root/System", 0, 0));
        disk.insert("root/round".into(), vec![file("root/round/note-again.txt", 1, 0)]);
        disk.insert("root/System".into(), vec![file("root/System/note-system.txt", 1, 0)]);
        disk
    }

    #[test]
    fn a_search_goes_all_the_way_down_the_nearest_first() {
        let disk = disk();
        let mut names = Vec::new();
        terms("note", SearchFilter::default()).look_in(
            vec!["root".into()],
            &["ROOT/system".into()],
            |folder| disk.get(folder).cloned().unwrap_or_default(),
            || false,
            |files| names.extend(files.into_iter().map(|file| file.name)),
        );
        let expected: Vec<String> = (0..12).map(|depth| format!("note{depth}.txt")).collect();
        assert_eq!(names, expected);
    }

    #[test]
    fn a_search_that_nobody_waits_for_stops() {
        let disk = disk();
        let looked = AtomicUsize::new(0);
        terms("note", SearchFilter::default()).look_in(
            vec!["root".into()],
            &[],
            |folder| {
                looked.fetch_add(1, Ordering::Relaxed);
                disk.get(folder).cloned().unwrap_or_default()
            },
            || looked.load(Ordering::Relaxed) >= 3,
            |_| {},
        );
        assert!((3..=4).contains(&looked.into_inner()));
    }

    #[test]
    fn folders_read_side_by_side_are_told_in_their_order() {
        let list = |folder: &Path| match folder.to_str() {
            Some("root") => (0..200).map(|n| file(&format!("root/{n}"), 0, 0)).collect(),
            Some(inner) => vec![file(&format!("{inner}/note-{}.txt", &inner[5..]), 1, 0)],
            None => Vec::new(),
        };
        let mut names = Vec::new();
        let tell = |files: Vec<FsEntryRaw>| names.extend(files.into_iter().map(|file| file.name));
        terms("note", SearchFilter::default()).look_in(vec!["root".into()], &[], list, || false, tell);
        let expected: Vec<String> = (0..200).map(|n| format!("note-{n}.txt")).collect();
        assert_eq!(names, expected);
    }
}
