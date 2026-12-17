//! The tray: what is dropped on the island, kept at hand until taken out. Files stay where they
//! are; the tray only remembers them, and the texts, while Mako runs.

use std::path::{Path, PathBuf};

use shell_core::IconBitmap;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, MSGFLT_ALLOW, WM_COPYDATA,
};

use crate::elevation::open_as_user;
use crate::icons::extract_path_icon_bitmap;

/// How many it holds; with more, the oldest goes.
pub(super) const ROOM: usize = 7;

/// What is brought to the island.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Brought {
    Files(Vec<PathBuf>),
    Text(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum What {
    File(PathBuf),
    Text(String),
}

#[derive(Clone)]
pub(super) struct Kept {
    pub what: What,
    /// One line of it: a file's name, or how a text begins.
    pub name: String,
    /// A text has none of its own.
    pub icon: Option<IconBitmap>,
}

impl Kept {
    /// The address, when it is the text of one and nothing else.
    pub fn link(&self) -> Option<&str> {
        match &self.what {
            What::Text(text) => address(text),
            What::File(_) => None,
        }
    }
}

/// `text`, if it is the address of a page.
fn address(text: &str) -> Option<&str> {
    let text = text.trim();
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"))?;
    (!rest.is_empty() && !text.contains(char::is_whitespace)).then_some(text)
}

/// One line that tells a text from the others: an address without what all of them begin with.
fn line_of(text: &str) -> String {
    if let Some(link) = address(text) {
        let bare = link.split_once("://").map_or(link, |(_, rest)| rest);
        return bare.strip_prefix("www.").unwrap_or(bare).trim_end_matches('/').to_string();
    }
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    line.chars().take(80).collect()
}

#[derive(Clone, Default)]
pub(super) struct Tray(Vec<Kept>);

impl Tray {
    pub fn all(&self) -> &[Kept] {
        &self.0
    }

    /// Puts it in, the last one first. Returns whether any of it is there now.
    pub fn take(&mut self, brought: Brought) -> bool {
        match brought {
            Brought::Files(paths) => {
                self.take_with(paths, |path| extract_path_icon_bitmap(path, path.is_dir(), 72))
            }
            Brought::Text(text) => {
                let name = line_of(&text);
                !name.is_empty() && {
                    self.put(Kept { what: What::Text(text), name, icon: None });
                    true
                }
            }
        }
    }

    fn put(&mut self, kept: Kept) {
        self.0.retain(|one| one.what != kept.what);
        self.0.insert(0, kept);
        self.0.truncate(ROOM);
    }

    fn take_with(&mut self, paths: Vec<PathBuf>, icon: impl Fn(&Path) -> IconBitmap) -> bool {
        let mut any = false;
        for path in paths {
            let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned())
            else {
                continue;
            };
            self.put(Kept { icon: Some(icon(&path)), name, what: What::File(path) });
            any = true;
        }
        any
    }

    pub fn discard(&mut self, index: usize) {
        if index < self.0.len() {
            self.0.remove(index);
        }
    }

    /// Forgets those that are no longer where they were. Returns whether there was one.
    pub fn forget_gone(&mut self) -> bool {
        let before = self.0.len();
        self.0.retain(|kept| !matches!(&kept.what, What::File(path) if !path.exists()));
        before != self.0.len()
    }
}

/// Opens a file or an address as a double click would.
pub(super) fn open(target: &str) {
    let target = target.to_string();
    let _ = std::thread::Builder::new()
        .name("mako-island-open".into())
        .spawn(move || open_as_user(&target, ""));
}

/// Has `hwnd` take what `carrier` hands over, which comes from a process with fewer rights than an
/// administrator's.
pub(super) fn accept(hwnd: HWND) {
    // SAFETY: This thread's own window.
    let _ = unsafe { ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_dropped_come_first_each_once_and_the_oldest_go() {
        let mut tray = Tray::default();
        let icon = |_: &Path| IconBitmap::new(1, 1, vec![0]);
        let path = |i: usize| PathBuf::from(format!("C:\\nowhere at all\\{i}.txt"));
        assert!(tray.take_with(vec![path(1), path(2)], icon));
        assert!(tray.take_with(vec![path(1)], icon));
        let names: Vec<_> = tray.all().iter().map(|kept| kept.name.as_str()).collect();
        assert_eq!(names, ["1.txt", "2.txt"]);
        tray.take_with((10..30).map(path).collect(), icon);
        assert_eq!((tray.all().len(), tray.all()[0].name.as_str()), (ROOM, "29.txt"));
        tray.discard(0);
        tray.discard(99);
        assert_eq!(tray.all()[0].name, "28.txt");
        assert!(!tray.take_with(vec![PathBuf::from("C:\\")], icon), "a drive has no name to keep");
        assert!(tray.forget_gone() && tray.all().is_empty());
    }

    #[test]
    fn a_text_is_kept_by_how_it_begins_and_a_link_by_where_it_goes() {
        let mut tray = Tray::default();
        let mut put = |text: &str| tray.take(Brought::Text(text.into()));
        assert!(put("\n  A first line \nand another") && put("https://www.example.com/a/page/"));
        assert!(put("\n  A first line \nand another"), "again: it comes first, and once");
        assert!(!put(" \n\t "), "nothing is nothing to keep");
        let kept: Vec<_> = tray.all().iter().map(|kept| (kept.name.as_str(), kept.link())).collect();
        let link = Some("https://www.example.com/a/page/");
        assert_eq!(kept, [("A first line", None), ("example.com/a/page", link)]);
        assert!(!tray.forget_gone(), "texts do not go away");
        for text in ["see https://example.com", "https://", "file:///C:/a", "https://a b"] {
            assert_eq!(address(text), None, "{text}");
        }
    }
}
