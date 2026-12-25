//! Files under headings, as *Use Groups* shows them: by kind, date, size or tag.

use std::cmp::Reverse;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use shell_core::i18n::{fill, finder_strings};

use crate::format::{format_bytes_short, unix_secs_to_local_datetime};
use crate::model::{FileEntry, FileKind};
use crate::tags::TagColor;

const DAY: i64 = 86_400;
const MB: u64 = 1024 * 1024;

/// What the files of a folder are grouped by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    #[default]
    None,
    Kind,
    LastOpened,
    DateAdded,
    Modified,
    Size,
    Tags,
}

impl GroupBy {
    /// In the order of the menu.
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::Kind,
        Self::LastOpened,
        Self::DateAdded,
        Self::Modified,
        Self::Size,
        Self::Tags,
    ];

    pub fn label(self) -> &'static str {
        let t = finder_strings();
        match self {
            Self::None => t.group_none,
            Self::Kind => t.kind,
            Self::LastOpened => t.last_opened,
            Self::DateAdded => t.date_added,
            Self::Modified => t.date_modified,
            Self::Size => t.size,
            Self::Tags => t.tags_column,
        }
    }
}

/// How the files of a tab are grouped, and the day that *Today* is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Grouping {
    pub by: GroupBy,
    pub utc_offset_secs: i32,
    /// Now, in Unix seconds. `None` asks the clock.
    pub now: Option<i64>,
}

/// Files that lie one after another under a heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileGroup {
    pub title: String,
    /// The first of them, among all that show.
    pub start: usize,
    pub len: usize,
}

/// Where a group comes among the others. Two files are in the same when theirs are equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Place(u8),
    /// The latest year first.
    Year(Reverse<i32>),
    Last,
}

impl Grouping {
    /// Puts `visible`, places in `entries`, group after group, each in the order it had, and says
    /// where each group is.
    pub fn arrange(&self, entries: &[FileEntry], visible: &mut [usize]) -> Vec<FileGroup> {
        if self.by == GroupBy::None {
            return Vec::new();
        }
        let today = self.today();
        let mut ranked: Vec<(Rank, usize)> =
            visible.iter().map(|&at| (self.rank(&entries[at], today), at)).collect();
        ranked.sort_by_key(|&(rank, _)| rank);
        let mut groups: Vec<FileGroup> = Vec::new();
        let mut last = None;
        for (place, &(rank, at)) in ranked.iter().enumerate() {
            visible[place] = at;
            if last != Some(rank) {
                last = Some(rank);
                groups.push(FileGroup { title: self.title(rank), start: place, len: 0 });
            }
            if let Some(group) = groups.last_mut() {
                group.len += 1;
            }
        }
        groups
    }

    fn day_of(&self, unix_secs: i64) -> i64 {
        (unix_secs + i64::from(self.utc_offset_secs)).div_euclid(DAY)
    }

    fn today(&self) -> i64 {
        let now = self.now.unwrap_or_else(|| {
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
        });
        self.day_of(now)
    }

    fn rank(&self, entry: &FileEntry, today: i64) -> Rank {
        match self.by {
            GroupBy::None => Rank::Last,
            GroupBy::Kind => Rank::Place(match entry.kind {
                FileKind::Folder => 0,
                FileKind::Drive(_) => 1,
                FileKind::Application | FileKind::Shortcut => 2,
                FileKind::Document | FileKind::Text => 3,
                FileKind::Pdf => 4,
                FileKind::Image => 5,
                FileKind::Audio => 6,
                FileKind::Video => 7,
                FileKind::Code => 8,
                FileKind::Archive => 9,
                FileKind::Unknown => 10,
            }),
            GroupBy::LastOpened => self.rank_of_day(entry.accessed_unix_secs, today),
            GroupBy::DateAdded => self.rank_of_day(entry.added_unix_secs(), today),
            GroupBy::Modified => self.rank_of_day(entry.modified_unix_secs, today),
            GroupBy::Size if entry.is_dir => Rank::Last,
            GroupBy::Size => Rank::Place(match entry.size_bytes {
                size if size >= 1024 * MB => 0,
                size if size >= 100 * MB => 1,
                size if size >= MB => 2,
                _ => 3,
            }),
            GroupBy::Tags => TagColor::ALL
                .iter()
                .position(|color| entry.tags.contains(color))
                .map_or(Rank::Last, |place| Rank::Place(place as u8)),
        }
    }

    fn rank_of_day(&self, unix_secs: i64, today: i64) -> Rank {
        if unix_secs <= 0 {
            return Rank::Last;
        }
        match today - self.day_of(unix_secs) {
            // A clock that was ahead: it is as new as can be.
            ..=0 => Rank::Place(0),
            1 => Rank::Place(1),
            2..=7 => Rank::Place(2),
            8..=30 => Rank::Place(3),
            _ => Rank::Year(Reverse(unix_secs_to_local_datetime(unix_secs, self.utc_offset_secs).year)),
        }
    }

    fn title(&self, rank: Rank) -> String {
        let t = finder_strings();
        let place = match rank {
            Rank::Place(place) => usize::from(place),
            Rank::Year(Reverse(year)) => return year.to_string(),
            Rank::Last => usize::MAX,
        };
        match self.by {
            GroupBy::None => String::new(),
            GroupBy::Kind => [
                t.group_folders,
                t.group_volumes,
                t.group_applications,
                t.group_documents,
                t.group_pdfs,
                t.group_images,
                t.group_music,
                t.group_movies,
                t.group_code,
                t.group_archives,
            ]
            .get(place)
            .unwrap_or(&t.group_other)
            .to_string(),
            GroupBy::LastOpened | GroupBy::DateAdded | GroupBy::Modified => {
                [t.group_today, t.group_yesterday, t.group_last_7_days, t.group_last_30_days]
                    .get(place)
                    .unwrap_or(&t.group_no_date)
                    .to_string()
            }
            GroupBy::Size => {
                let sizes = [1024 * MB, 100 * MB, MB].map(format_bytes_short);
                match place {
                    0 => fill(t.group_over, &[&sizes[0]]),
                    1 => fill(t.group_between, &[&sizes[1], &sizes[0]]),
                    2 => fill(t.group_between, &[&sizes[2], &sizes[1]]),
                    3 => fill(t.group_under, &[&sizes[2]]),
                    _ => t.group_folders.to_string(),
                }
            }
            GroupBy::Tags => {
                TagColor::ALL.get(place).map_or(t.group_no_tags, |color| color.label()).to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use shell_core::i18n::{Language, with_language};

    use super::*;

    const NOW: i64 = 1_798_113_600; // 2026-12-24 12:00 UTC

    fn file(name: &str, size: u64, days_ago: i64) -> FileEntry {
        let extension = name.rsplit_once('.').map(|(_, ext)| ext.to_string()).unwrap_or_default();
        let raw = shell_ports::FsEntryRaw {
            name: name.into(),
            path: name.into(),
            is_dir: extension.is_empty(),
            is_hidden: false,
            is_system: false,
            is_symlink: false,
            size_bytes: size,
            modified_unix_secs: NOW - days_ago * DAY,
            created_unix_secs: NOW - days_ago * DAY,
            accessed_unix_secs: 0,
            extension,
        };
        FileEntry::from_raw(raw, Vec::new())
    }

    fn grouped(by: GroupBy, files: &[FileEntry]) -> Vec<(String, Vec<String>)> {
        let mut visible: Vec<usize> = (0..files.len()).collect();
        let grouping = Grouping { by, utc_offset_secs: 0, now: Some(NOW) };
        let groups = grouping.arrange(files, &mut visible);
        assert_eq!(groups.iter().map(|group| group.len).sum::<usize>(), if groups.is_empty() { 0 } else { files.len() });
        groups
            .into_iter()
            .map(|group| {
                let inside = &visible[group.start..group.start + group.len];
                (group.title, inside.iter().map(|&at| files[at].name.clone()).collect())
            })
            .collect()
    }

    fn said(groups: &[(String, Vec<String>)]) -> Vec<(&str, Vec<&str>)> {
        groups.iter().map(|(title, names)| (title.as_str(), names.iter().map(String::as_str).collect())).collect()
    }

    #[test]
    fn files_lie_under_their_kind_in_the_order_they_had() {
        with_language(Language::EnUs, || {
            let files = [file("b.png", 1, 0), file("a.pdf", 1, 0), file("Work", 0, 0), file("a.png", 1, 0)];
            assert_eq!(
                said(&grouped(GroupBy::Kind, &files)),
                [("Folders", vec!["Work"]), ("PDF Documents", vec!["a.pdf"]), ("Images", vec!["b.png", "a.png"])]
            );
            assert!(grouped(GroupBy::None, &files).is_empty());
        });
    }

    #[test]
    fn dates_go_from_today_back_to_the_years() {
        with_language(Language::EnUs, || {
            let files = [
                file("old.txt", 1, 800),
                file("now.txt", 1, 0),
                file("week.txt", 1, 7),
                file("day.txt", 1, 1),
                file("month.txt", 1, 30),
                file("year.txt", 1, 400),
            ];
            assert_eq!(
                said(&grouped(GroupBy::Modified, &files)),
                [
                    ("Today", vec!["now.txt"]),
                    ("Yesterday", vec!["day.txt"]),
                    ("Previous 7 Days", vec!["week.txt"]),
                    ("Previous 30 Days", vec!["month.txt"]),
                    ("2025", vec!["year.txt"]),
                    ("2024", vec!["old.txt"]),
                ]
            );
            assert_eq!(said(&grouped(GroupBy::LastOpened, &files[..1])), [("No Date", vec!["old.txt"])]);
        });
    }

    #[test]
    fn sizes_and_tags_have_their_own() {
        with_language(Language::EnUs, || {
            let mut files = [file("s.txt", 10, 0), file("l.mov", 3 * 1024 * MB, 0), file("Work", 0, 0)];
            let titles = |groups: Vec<(String, Vec<String>)>| -> Vec<String> {
                groups.into_iter().map(|(title, _)| title).collect()
            };
            let sizes = titles(grouped(GroupBy::Size, &files));
            assert!(sizes[0].starts_with("Over 1") && sizes[1].starts_with("Under 1") && sizes[2] == "Folders");
            files[1].tags.push(TagColor::Red);
            assert_eq!(titles(grouped(GroupBy::Tags, &files)), [TagColor::Red.label(), "No Tags"]);
        });
    }
}
