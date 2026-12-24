//! What is in the clipboard's formats, byte by byte: what [`take`] reads of a copy, and what
//! [`forms_of`] writes to paste one. [`super::board`] has the calls to Windows.

use shell_core::{ClipContents, ClipKind, kind_of_text};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Shell::DROPFILES;

/// The formats Mako reads or writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Format {
    Text,
    Html,
    Rtf,
    Png,
    Dib,
    Files,
    DropEffect,
    /// Whether Windows' history may have it, and send it to other computers.
    WindowsHistory,
    WindowsCloud,
    /// The two ways a password manager says that nobody is to keep or show what it copied.
    Excluded,
    Ignored,
    /// Mako put it there again from its own list.
    FromMako,
}

/// The most read of each: larger than any of these is no copy to paste twice.
const MOST_TEXT: usize = 8 << 20;
const MOST_PICTURE: usize = 160 << 20;
const MOST_FILES: usize = 4 << 20;

/// The clipboard, open.
pub(crate) trait Board {
    fn has(&self, format: Format) -> bool;
    /// A format's bytes. `None` if it is not there or is larger than `most`.
    fn bytes(&self, format: Format, most: usize) -> Option<Vec<u8>>;
}

/// A copy as read, with its picture as the app gave it.
pub(crate) struct Taken {
    pub kind: ClipKind,
    pub contents: ClipContents,
    /// A picture that came without a PNG.
    pub dib: Option<Vec<u8>>,
}

/// Whether nobody is to keep it.
pub(crate) fn is_private(board: &dyn Board) -> bool {
    board.has(Format::Excluded)
        || board.has(Format::Ignored)
        || board.bytes(Format::WindowsHistory, 64).is_some_and(|number| {
            number.first_chunk::<4>().is_some_and(|number| u32::from_le_bytes(*number) == 0)
        })
}

/// Reads what is to be kept of a copy: files, or a text in all its forms, or a picture. `None`
/// if it is private, Mako's own, or nothing of these.
pub(crate) fn take(board: &dyn Board) -> Option<Taken> {
    if is_private(board) || board.has(Format::FromMako) {
        return None;
    }
    let picture = || -> Option<Taken> {
        let png = board.bytes(Format::Png, MOST_PICTURE);
        let dib = if png.is_none() { board.bytes(Format::Dib, MOST_PICTURE) } else { None };
        (png.is_some() || dib.is_some()).then(|| Taken {
            kind: ClipKind::Image,
            contents: ClipContents { png, ..Default::default() },
            dib,
        })
    };
    if let Some(files) = board.bytes(Format::Files, MOST_FILES).and_then(|bytes| files_of(&bytes)) {
        // What is only in the folder for temporary files is there for the picture's sake: the
        // picture stays when it is gone.
        if files.iter().all(|file| is_temporary(file))
            && let Some(picture) = picture()
        {
            return Some(picture);
        }
        return Some(Taken {
            kind: ClipKind::Files,
            contents: ClipContents { files, ..Default::default() },
            dib: None,
        });
    }
    if let Some(text) = text_of(board) {
        let kind = kind_of_text(&text);
        return Some(Taken {
            kind,
            contents: ClipContents {
                text: Some(text),
                html: board.bytes(Format::Html, MOST_TEXT).filter(|html| !html.is_empty()),
                rtf: board.bytes(Format::Rtf, MOST_TEXT).filter(|rtf| !rtf.is_empty()),
                ..Default::default()
            },
            dib: None,
        });
    }
    picture()
}

/// The text there is, unless there is nothing to see in it.
pub(crate) fn text_of(board: &dyn Board) -> Option<String> {
    let bytes = board.bytes(Format::Text, MOST_TEXT)?;
    let units: Vec<u16> =
        bytes.as_chunks().0.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
    Some(String::from_utf16_lossy(&units[..end])).filter(|text| !text.trim().is_empty())
}

fn is_temporary(path: &str) -> bool {
    let temp = std::env::temp_dir().to_string_lossy().to_lowercase();
    !temp.is_empty() && path.to_lowercase().starts_with(&temp)
}

/// The paths in a `CF_HDROP` block: a header that says where they start, then each with a zero
/// after it, and one zero more.
pub(crate) fn files_of(block: &[u8]) -> Option<Vec<String>> {
    let start = u32::from_le_bytes(*block.first_chunk::<4>()?) as usize;
    let wide = u32::from_le_bytes(*block.get(16..)?.first_chunk::<4>()?) != 0;
    let names = block.get(start..)?;
    let files: Vec<String> = if wide {
        let units: Vec<u16> =
            names.as_chunks().0.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
        units
            .split(|unit| *unit == 0)
            .take_while(|name| !name.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    } else {
        names
            .split(|byte| *byte == 0)
            .take_while(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect()
    };
    (!files.is_empty()).then_some(files)
}

fn block_of_files(files: &[String]) -> Vec<u8> {
    let start = size_of::<DROPFILES>();
    let mut block = Vec::with_capacity(start + 64 * files.len());
    block.extend_from_slice(&(start as u32).to_le_bytes());
    block.extend_from_slice(&[0; size_of::<POINT>() + 4]);
    block.extend_from_slice(&1u32.to_le_bytes());
    for unit in files.iter().flat_map(|file| file.encode_utf16().chain([0])).chain([0]) {
        block.extend_from_slice(&unit.to_le_bytes());
    }
    block
}

fn block_of_text(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// What to put on the clipboard to paste `contents`, the richest first; only its text if `plain`.
/// The last ones keep it out of Windows' own history: whoever pastes from Mako's list has it
/// there already.
pub(crate) fn forms_of(contents: &ClipContents, plain: bool) -> Vec<(Format, Vec<u8>)> {
    let mut forms = Vec::new();
    if plain {
        forms.extend(contents.plain().map(|text| (Format::Text, block_of_text(&text))));
    } else {
        if !contents.files.is_empty() {
            const COPY: u32 = 1;
            forms.push((Format::Files, block_of_files(&contents.files)));
            forms.push((Format::DropEffect, COPY.to_le_bytes().to_vec()));
        }
        if let Some(png) = &contents.png {
            forms.push((Format::Png, png.clone()));
            forms.extend(super::picture::to_dib(png).map(|dib| (Format::Dib, dib)));
        }
        for (format, bytes) in [(Format::Html, &contents.html), (Format::Rtf, &contents.rtf)] {
            forms.extend(bytes.as_ref().map(|bytes| (format, bytes.clone())));
        }
        forms.extend(contents.text.as_ref().map(|text| (Format::Text, block_of_text(text))));
    }
    if !forms.is_empty() {
        forms.push((Format::FromMako, vec![1]));
        forms.push((Format::WindowsHistory, vec![0; 4]));
        forms.push((Format::WindowsCloud, vec![0; 4]));
    }
    forms
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::HashMap;

    use super::*;

    /// A clipboard of invented things: the tests never open the real one.
    #[derive(Default)]
    pub(in crate::clipboard) struct Fake(pub HashMap<Format, Vec<u8>>);

    impl Fake {
        pub fn of(forms: impl IntoIterator<Item = (Format, Vec<u8>)>) -> Self {
            Self(forms.into_iter().collect())
        }

        pub fn with(mut self, format: Format, bytes: &[u8]) -> Self {
            self.0.insert(format, bytes.to_vec());
            self
        }

        pub fn text(text: &str) -> Self {
            Self::default().with(Format::Text, &block_of_text(text))
        }
    }

    impl Board for Fake {
        fn has(&self, format: Format) -> bool {
            self.0.contains_key(&format)
        }

        fn bytes(&self, format: Format, most: usize) -> Option<Vec<u8>> {
            self.0.get(&format).filter(|bytes| bytes.len() <= most).cloned()
        }
    }

    fn without_marks(forms: Vec<(Format, Vec<u8>)>) -> Fake {
        Fake::of(forms.into_iter().filter(|(format, _)| {
            !matches!(format, Format::FromMako | Format::WindowsHistory | Format::WindowsCloud)
        }))
    }

    #[test]
    fn what_a_password_manager_marks_is_never_read() {
        for mark in [Format::Excluded, Format::Ignored] {
            assert!(take(&Fake::text("invented secret").with(mark, &[1])).is_none(), "{mark:?}");
            assert!(take(&Fake::text("invented secret").with(mark, &[])).is_none(), "{mark:?}");
        }
        let history = |bytes: &[u8]| {
            take(&Fake::text("invented secret").with(Format::WindowsHistory, bytes)).is_some()
        };
        assert!(!history(&[0, 0, 0, 0]));
        assert!(history(&[1, 0, 0, 0]));
        assert!(history(&[]), "a mark with no number says nothing");
    }

    #[test]
    fn what_mako_pastes_is_not_a_new_copy_nor_one_for_windows_history() {
        let contents = ClipContents { text: Some("again".to_string()), ..Default::default() };
        let board = Fake::of(forms_of(&contents, false));
        assert!(board.has(Format::FromMako) && is_private(&board));
        assert_eq!(board.0[&Format::WindowsCloud], [0; 4]);
        assert!(take(&board).is_none());
        assert!(forms_of(&ClipContents::default(), false).is_empty());
    }

    #[test]
    fn a_text_goes_out_and_comes_back_in_all_its_forms() {
        let contents = ClipContents {
            text: Some("olá\r\n\u{1F600}".to_string()),
            html: Some(b"<b>x</b>".to_vec()),
            rtf: Some(b"{\\rtf1 x}".to_vec()),
            ..Default::default()
        };
        let taken = take(&without_marks(forms_of(&contents, false))).unwrap();
        assert_eq!((taken.kind, &taken.contents), (ClipKind::Text, &contents));

        let taken = take(&without_marks(forms_of(&contents, true))).unwrap();
        assert_eq!(taken.contents, ClipContents { text: contents.text, ..Default::default() });
        assert!(take(&Fake::text(" \r\n\t")).is_none(), "nothing to see in it");
        assert_eq!(take(&Fake::text("https://example.com")).unwrap().kind, ClipKind::Link);
    }

    #[test]
    fn files_go_out_and_come_back_and_paste_as_a_copy() {
        let files = vec![r"C:\Invented\ação.txt".to_string(), r"D:\Folder".to_string()];
        let contents = ClipContents { files, ..Default::default() };
        let forms = without_marks(forms_of(&contents, false));
        assert_eq!(forms.0[&Format::DropEffect], [1, 0, 0, 0]);
        let taken = take(&forms).unwrap();
        assert_eq!((taken.kind, &taken.contents), (ClipKind::Files, &contents));

        let taken = take(&without_marks(forms_of(&contents, true))).unwrap();
        assert_eq!(taken.contents.text.as_deref(), Some("C:\\Invented\\ação.txt\r\nD:\\Folder"));
    }

    #[test]
    fn a_damaged_list_of_files_is_no_list() {
        let whole = block_of_files(&[r"C:\a".to_string()]);
        assert_eq!(files_of(&whole).unwrap(), [r"C:\a"]);
        for cut in [0, 3, 17, 19] {
            assert_eq!(files_of(&whole[..cut]), None, "cut at {cut}");
        }
        let mut far = whole.clone();
        far[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(files_of(&far), None);
        // The older kind, one byte a letter.
        let mut old = whole[..20].to_vec();
        old[16] = 0;
        old.extend_from_slice(b"C:\\a\0C:\\b\0\0");
        assert_eq!(files_of(&old).unwrap(), [r"C:\a", r"C:\b"]);
    }

    #[test]
    fn a_picture_with_a_temporary_file_is_the_picture_and_a_table_is_its_text() {
        let temporary = std::env::temp_dir().join("invented.png").to_string_lossy().into_owned();
        let shot = |file: String| {
            Fake::default().with(Format::Files, &block_of_files(&[file])).with(Format::Png, b"png")
        };
        assert_eq!(take(&shot(temporary)).unwrap().kind, ClipKind::Image);
        assert_eq!(take(&shot(r"C:\Pictures\a.png".to_string())).unwrap().kind, ClipKind::Files);
        let table = Fake::text("1\t2").with(Format::Dib, b"dib").with(Format::Html, b"<table>");
        assert_eq!(take(&table).unwrap().kind, ClipKind::Text);
        let picture = take(&Fake::default().with(Format::Dib, b"dib")).unwrap();
        assert_eq!(picture.dib.as_deref(), Some(b"dib".as_slice()));
    }

    #[test]
    fn a_text_too_large_to_keep_is_left_out() {
        assert!(take(&Fake::default().with(Format::Text, &vec![65; MOST_TEXT + 2])).is_none());
    }
}
