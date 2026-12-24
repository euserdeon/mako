//! Pictures dragged out of a page. A browser has no file of them to give, only its name and what is
//! in it, so they are written to a folder of Mako's own and kept in the tray as any file.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows::Win32::UI::Shell::{FILEDESCRIPTORW, FILEGROUPDESCRIPTORW};
use windows::core::{PCWSTR, w};

/// Only pictures: anything else a page can give may be a program, and would come without Windows'
/// mark of where it is from.
const PICTURES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "avif", "svg"];
const LARGEST: usize = 64 << 20;
const MOST: usize = 12;
/// The tray has forgotten them by then.
const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 3600);

fn format(name: PCWSTR, index: i32, held: i32) -> FORMATETC {
    FORMATETC {
        // SAFETY: The name is a text of the program's own.
        cfFormat: unsafe { RegisterClipboardFormatW(name) } as u16,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: index,
        tymed: held as u32,
    }
}

fn names_format() -> FORMATETC {
    format(w!("FileGroupDescriptorW"), -1, TYMED_HGLOBAL.0)
}

/// The names a browser gives to what it has no files of.
pub(crate) fn file_names(data: &IDataObject) -> Vec<String> {
    names(data).into_iter().map(|(_, name)| name).collect()
}

/// The names of the files in it, each where it is in the list.
fn names(data: &IDataObject) -> Vec<(i32, String)> {
    // SAFETY: What is given is read within its size and let go of.
    unsafe {
        let Ok(mut medium) = data.GetData(&names_format()) else {
            return Vec::new();
        };
        let held = medium.u.hGlobal;
        let (size, at) = (GlobalSize(held), GlobalLock(held).cast::<u8>());
        let before = std::mem::offset_of!(FILEGROUPDESCRIPTORW, fgd);
        let mut names = Vec::new();
        if !at.is_null() && size >= before {
            let count = at.cast::<u32>().read_unaligned() as usize;
            let room = (size - before) / size_of::<FILEDESCRIPTORW>();
            for index in 0..count.min(room).min(MOST) {
                let one = at.add(before).cast::<FILEDESCRIPTORW>().add(index).read_unaligned();
                let name = one.cFileName;
                let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
                names.push((index as i32, String::from_utf16_lossy(&name[..end])));
            }
        }
        let _ = GlobalUnlock(held);
        ReleaseStgMedium(&mut medium);
        names
    }
}

pub(crate) fn has_pictures(data: &IDataObject) -> bool {
    // SAFETY: Only asks.
    unsafe { data.QueryGetData(&names_format()) }.is_ok()
        && names(data).iter().any(|(_, name)| file_name(name).is_some())
}

/// Writes the pictures in it to files. None when it has none, or none could be written.
pub(crate) fn saved_pictures(data: &IDataObject) -> Vec<PathBuf> {
    folder().map(|folder| saved_in(&folder, data)).unwrap_or_default()
}

fn saved_in(folder: &Path, data: &IDataObject) -> Vec<PathBuf> {
    names(data)
        .into_iter()
        .filter_map(|(index, name)| {
            let name = file_name(&name)?;
            let bytes = contents(data, index)?;
            save(folder, &name, &bytes)
        })
        .collect()
}

fn folder() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("MakoShell").join("tray");
    fs::create_dir_all(&folder).ok()?;
    forget_old(&folder, SystemTime::now());
    Some(folder)
}

/// Deletes what was written there long ago. Never anything in a folder in it.
fn forget_old(folder: &Path, now: SystemTime) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = entry.metadata().is_ok_and(|about| {
            about.is_file()
                && about
                    .modified()
                    .is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > KEPT_FOR))
        });
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// A name that stays in its folder, if it is a picture's.
fn file_name(name: &str) -> Option<String> {
    let last = name.rsplit(['\\', '/', ':']).next()?;
    let clean: String = last
        .chars()
        .map(|ch| if ch.is_control() || "<>\"|?*".contains(ch) { '_' } else { ch })
        .collect();
    let clean = clean.trim().trim_end_matches('.');
    let (stem, kind) = clean.rsplit_once('.')?;
    let kind = kind.to_ascii_lowercase();
    if !PICTURES.contains(&kind.as_str()) {
        return None;
    }
    let stem: String = stem.trim().chars().take(80).collect();
    // Never a device's name, nor one that is hidden.
    let stem = stem.trim_start_matches('.');
    Some(format!("{}.{kind}", if stem.is_empty() { "_" } else { stem }))
}

/// Writes it beside those of the same name, of which none is written over.
fn save(folder: &Path, name: &str, bytes: &[u8]) -> Option<PathBuf> {
    let (stem, kind) = name.rsplit_once('.')?;
    let mut path = folder.join(name);
    for again in 2..1000 {
        let made = fs::OpenOptions::new().write(true).create_new(true).open(&path);
        match made {
            Ok(mut file) => {
                let written = std::io::Write::write_all(&mut file, bytes);
                return written.is_ok().then_some(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                path = folder.join(format!("{stem} {again}.{kind}"));
            }
            Err(_) => return None,
        }
    }
    None
}

fn contents(data: &IDataObject, index: i32) -> Option<Vec<u8>> {
    let held = TYMED_ISTREAM.0 | TYMED_HGLOBAL.0;
    // SAFETY: What is given is read within its size and let go of.
    unsafe {
        let mut medium = data.GetData(&format(w!("FileContents"), index, held)).ok()?;
        let bytes = read(&medium);
        ReleaseStgMedium(&mut medium);
        bytes.filter(|bytes| !bytes.is_empty())
    }
}

/// # Safety
/// `medium` is as it was given, with what it says it holds.
unsafe fn read(medium: &STGMEDIUM) -> Option<Vec<u8>> {
    // SAFETY: As the caller promises.
    unsafe {
        if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let held = medium.u.hGlobal;
            let (size, at) = (GlobalSize(held), GlobalLock(held).cast::<u8>());
            let bytes = (!at.is_null() && size <= LARGEST)
                .then(|| std::slice::from_raw_parts(at, size).to_vec());
            let _ = GlobalUnlock(held);
            return bytes;
        }
        if medium.tymed != TYMED_ISTREAM.0 as u32 {
            return None;
        }
        let stream = medium.u.pstm.as_ref()?;
        let (mut bytes, mut part) = (Vec::new(), vec![0u8; 64 << 10]);
        loop {
            let mut got = 0u32;
            let into = part.as_mut_ptr().cast();
            if stream.Read(into, part.len() as u32, Some(&mut got)).is_err() || got == 0 {
                return Some(bytes);
            }
            bytes.extend_from_slice(&part[..got as usize]);
            if bytes.len() > LARGEST {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_name_and_stays_in_its_folder() {
        for (name, file) in [
            ("A cat.PNG", Some("A cat.png")),
            ("..\\..\\Windows\\cat.jpg", Some("cat.jpg")),
            ("C:/a/b/cat?size=2.webp", Some("cat_size=2.webp")),
            ("cat.png:hidden.gif", Some("hidden.gif")),
            (".png", Some("_.png")),
            ("setup.exe", None),
            ("cat.png.lnk", None),
            ("cat", None),
        ] {
            assert_eq!(file_name(name).as_deref(), file, "{name}");
        }
    }

    #[test]
    fn a_picture_of_a_page_becomes_a_file_and_a_shortcut_does_not() {
        let _ole = crate::ole_drag::OleInitGuard::init();
        let folder = std::env::temp_dir().join(format!("mako-page-picture-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let picture = crate::ole_drag::file_data("a cat.png", b"the picture").unwrap();
        assert!(has_pictures(&picture));
        assert_eq!(file_names(&picture), ["a cat.png"]);
        let saved = saved_in(&folder, &picture);
        assert_eq!(saved, [folder.join("a cat.png")]);
        assert_eq!(fs::read(&saved[0]).unwrap(), b"the picture");
        let shortcut = crate::ole_drag::file_data("a page.url", b"[InternetShortcut]").unwrap();
        assert!(!has_pictures(&shortcut) && saved_in(&folder, &shortcut).is_empty());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn none_is_written_over_and_old_ones_go() {
        let folder = std::env::temp_dir().join(format!("mako-tray-test-{}", std::process::id()));
        fs::create_dir_all(folder.join("inside")).unwrap();
        fs::write(folder.join("inside/kept.png"), b"0").unwrap();
        let first = save(&folder, "cat.png", b"1").unwrap();
        let second = save(&folder, "cat.png", b"2").unwrap();
        assert_eq!(second.file_name().unwrap(), "cat 2.png");
        assert_eq!((fs::read(&first).unwrap(), fs::read(&second).unwrap()), (vec![b'1'], vec![b'2']));
        forget_old(&folder, SystemTime::now());
        assert!(first.exists(), "of today");
        forget_old(&folder, SystemTime::now() + KEPT_FOR + Duration::from_secs(60));
        assert!(!first.exists() && !second.exists() && folder.join("inside/kept.png").exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
