//! Stacks: the desktop's files gathered by kind, by date or by tag (`Use Stacks`).

use finder_core::{FileKind, TagColor, unix_secs_to_local_datetime};
use shell_core::i18n::{DesktopStrings, active_language, desktop_strings, fill, ui_strings};
use shell_core::{DesktopPreferences, DesktopSort, DesktopStackBy};

use crate::items::{DesktopItem, sort_places};

/// A pile of files. `members` are places in the list of items, in the order they open in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    /// Tells it from the others, and from itself after the files change.
    pub id: String,
    pub title: String,
    pub members: Vec<usize>,
}

/// What `Use Stacks` makes of the desktop, in the order it is laid out: disks and folders lie
/// by themselves, before the stacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pile {
    Single(usize),
    Stack(Stack),
}

/// Today in the user's own time, for the stacks of dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Today {
    pub unix_secs: i64,
    pub utc_offset_secs: i32,
}

/// The kinds a desktop's files are gathered in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Applications,
    Screenshots,
    Images,
    Movies,
    Music,
    Pdf,
    Documents,
    Spreadsheets,
    Presentations,
    SourceCode,
    Other,
}

impl Group {
    fn of(item: &DesktopItem) -> Self {
        let entry = &item.entry;
        match entry.extension.as_str() {
            "xls" | "xlsx" | "csv" | "ods" => return Self::Spreadsheets,
            "ppt" | "pptx" | "odp" | "key" => return Self::Presentations,
            _ => {}
        }
        match entry.kind {
            FileKind::Application | FileKind::Shortcut => Self::Applications,
            FileKind::Image if is_screenshot(&entry.name) => Self::Screenshots,
            FileKind::Image => Self::Images,
            FileKind::Video => Self::Movies,
            FileKind::Audio => Self::Music,
            FileKind::Pdf => Self::Pdf,
            FileKind::Document | FileKind::Text => Self::Documents,
            FileKind::Code => Self::SourceCode,
            FileKind::Archive | FileKind::Folder | FileKind::Drive(_) | FileKind::Unknown => {
                Self::Other
            }
        }
    }

    const fn title(self, t: &DesktopStrings) -> &'static str {
        match self {
            Self::Applications => t.stack_applications,
            Self::Screenshots => t.stack_screenshots,
            Self::Images => t.stack_images,
            Self::Movies => t.stack_movies,
            Self::Music => t.stack_music,
            Self::Pdf => t.stack_pdf,
            Self::Documents => t.stack_documents,
            Self::Spreadsheets => t.stack_spreadsheets,
            Self::Presentations => t.stack_presentations,
            Self::SourceCode => t.stack_source_code,
            Self::Other => t.stack_other,
        }
    }
}

/// The names Windows, macOS and the usual tools give a picture of the screen.
fn is_screenshot(name: &str) -> bool {
    const STARTS: [&str; 6] = [
        "screenshot",
        "screen shot",
        "captura de tela",
        "captura de ecr\u{e3}",
        "captura da tela",
        "screen_shot",
    ];
    let name = name.to_lowercase();
    STARTS.iter().any(|start| name.starts_with(start))
}

/// Where a date falls: the rank puts the newest first, the id and the title name it.
fn date_stack(at: i64, today: Today) -> (i64, String, String) {
    let t = desktop_strings();
    let day_of = |secs| unix_secs_to_local_datetime(secs, today.utc_offset_secs);
    let (then, now) = (day_of(at), day_of(today.unix_secs));
    let days = now.days_since_epoch() - then.days_since_epoch();
    if days <= 0 {
        return (0, "date:today".into(), t.today.into());
    }
    if days == 1 {
        return (1, "date:yesterday".into(), t.yesterday.into());
    }
    if days <= 7 {
        return (2, "date:7".into(), fill(t.previous_days, &[&7]));
    }
    if days <= 30 {
        return (3, "date:30".into(), fill(t.previous_days, &[&30]));
    }
    let (year, month) = (i64::from(then.year), i64::from(then.month));
    if then.year == now.year {
        let name = ui_strings(active_language()).months_full
            [(then.month as usize).clamp(1, 12) - 1];
        return (100 - month, format!("date:{year}-{month}"), name.into());
    }
    (10_000 - year, format!("date:{year}"), year.to_string())
}

fn tag_stack(item: &DesktopItem) -> (i64, String, String) {
    let first = TagColor::ALL
        .iter()
        .position(|color| item.entry.tags.contains(color));
    match first {
        Some(at) => (at as i64, format!("tag:{at}"), TagColor::ALL[at].label().into()),
        None => (99, "tag:none".into(), desktop_strings().no_tags.into()),
    }
}

/// Gathers `items`. Inside a stack the files are in the order the desktop is sorted by, or the
/// newest first when it is not sorted.
pub fn gather(items: &[DesktopItem], prefs: &DesktopPreferences, today: Today) -> Vec<Pile> {
    let inside = if prefs.sort_by.is_free() {
        match prefs.stack_by {
            DesktopStackBy::LastOpened => DesktopSort::LastOpened,
            DesktopStackBy::Modified => DesktopSort::Modified,
            DesktopStackBy::Created => DesktopSort::Created,
            DesktopStackBy::Kind | DesktopStackBy::Added | DesktopStackBy::Tags => {
                DesktopSort::Added
            }
        }
    } else {
        prefs.sort_by
    };
    let mut order: Vec<usize> = (0..items.len()).collect();
    sort_places(items, &mut order, inside);

    let t = desktop_strings();
    let mut singles: Vec<usize> = Vec::new();
    let mut stacks: Vec<(i64, Stack)> = Vec::new();
    for at in order {
        let item = &items[at];
        if item.entry.is_dir {
            singles.push(at);
            continue;
        }
        let (rank, id, title) = match prefs.stack_by {
            DesktopStackBy::Kind => {
                let group = Group::of(item);
                let name = format!("{group:?}").to_lowercase();
                (group as i64, format!("kind:{name}"), group.title(t).into())
            }
            DesktopStackBy::LastOpened => date_stack(item.opened, today),
            DesktopStackBy::Added => date_stack(item.added(), today),
            DesktopStackBy::Modified => date_stack(item.entry.modified_unix_secs, today),
            DesktopStackBy::Created => date_stack(item.entry.created_unix_secs, today),
            DesktopStackBy::Tags => tag_stack(item),
        };
        match stacks.iter_mut().find(|(_, stack)| stack.id == id) {
            Some((_, stack)) => stack.members.push(at),
            None => stacks.push((
                rank,
                Stack {
                    id,
                    title,
                    members: vec![at],
                },
            )),
        }
    }
    // By kind the stacks go by their names; by date and by tag, from the first one.
    match prefs.stack_by {
        DesktopStackBy::Kind => {
            stacks.sort_by(|(_, a), (_, b)| finder_core::compare_natural(&a.title, &b.title));
        }
        _ => stacks.sort_by_key(|(rank, _)| *rank),
    }
    // Folders keep to their names whatever the files are sorted by.
    sort_places(items, &mut singles, DesktopSort::Name);
    singles
        .into_iter()
        .map(Pile::Single)
        .chain(stacks.into_iter().map(|(_, stack)| {
            // One file is no pile.
            if stack.members.len() == 1 {
                Pile::Single(stack.members[0])
            } else {
                Pile::Stack(stack)
            }
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::DiskKind;
    use crate::items::testing::{disk, item};

    const DAY: i64 = 86_400;
    /// 15 December 2026, noon.
    const TODAY: Today = Today {
        unix_secs: 1_797_336_000,
        utc_offset_secs: 0,
    };

    fn named(items: &[DesktopItem], piles: &[Pile]) -> Vec<(String, usize)> {
        piles
            .iter()
            .map(|pile| match pile {
                Pile::Single(at) => (items[*at].label.clone(), 1),
                Pile::Stack(stack) => (stack.title.clone(), stack.members.len()),
            })
            .collect()
    }

    #[test]
    fn by_kind_folders_and_disks_lie_by_themselves_and_one_file_is_no_pile() {
        let items = [
            item("b.png", false, 1),
            item("a.png", false, 3),
            item("Screenshot 2026.png", false, 2),
            item("Captura de tela 2.png", false, 2),
            item("notes.txt", false, 1),
            item("Work", true, 1),
            disk("E", DiskKind::External),
        ];
        let piles = gather(&items, &DesktopPreferences::default(), TODAY);
        assert_eq!(
            named(&items, &piles),
            [
                ("E".into(), 1),
                ("Work".into(), 1),
                ("notes.txt".into(), 1),
                ("Images".into(), 2),
                ("Screenshots".into(), 2),
            ]
        );
        let Pile::Stack(images) = &piles[3] else {
            panic!("a stack of images");
        };
        assert_eq!(images.members, [1, 0], "the newest is on top");
    }

    #[test]
    fn by_date_the_stacks_go_back_in_time() {
        let now = TODAY.unix_secs;
        let at = [0, 0, 1, 1, 5, 6, 20, 25, 60, 61, 400, 420];
        let items: Vec<DesktopItem> = at
            .iter()
            .enumerate()
            .map(|(n, days)| item(&format!("{n}.txt"), false, now - days * DAY))
            .collect();
        let prefs = DesktopPreferences {
            stack_by: DesktopStackBy::Modified,
            ..DesktopPreferences::default()
        };
        let titles: Vec<String> = named(&items, &gather(&items, &prefs, TODAY))
            .into_iter()
            .map(|(title, count)| format!("{title} {count}"))
            .collect();
        assert_eq!(
            titles,
            [
                "Today 2",
                "Yesterday 2",
                "Previous 7 Days 2",
                "Previous 30 Days 2",
                "October 2",
                "2025 2"
            ]
        );
    }
}
