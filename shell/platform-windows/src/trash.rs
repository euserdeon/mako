//! What is in the Recycle Bin, and how it goes back to where it was.
//!
//! Each disk keeps its part of the bin in `$Recycle.Bin\<user>`. A file that was thrown away is
//! there as `$R…`, still with its extension, and a note beside it, `$I…`, says where it was, when it
//! was thrown away and how large it is.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

pub use finder_core::TRASH_NAME as NAME;
use shell_core::i18n::finder_strings;
use shell_ports::{FilesystemPort, FsEntryRaw};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_RecycleBinFolder, SHCNE_UPDATEDIR, SHCNF_IDLIST, SHChangeNotify, SHEmptyRecycleBinW, SHERB_NOCONFIRMATION,
    SHGetKnownFolderIDList,
};
use windows::core::PCWSTR;

use crate::desktop::files::{free_name, give_name, move_as, taken};
use crate::finder_fs::Win32Filesystem;
use crate::tracker::ComStaGuard;

/// `DRIVE_FIXED`: the disks that have a bin.
const FIXED: u32 = 3;
/// 1601 to 1970, in seconds.
const TO_UNIX: i64 = 11_644_473_600;

/// What the note of a file says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Note {
    was_at: PathBuf,
    thrown_away: i64,
    bytes: u64,
}

fn read_note(note: &[u8]) -> Option<Note> {
    let number = |at: usize| Some(i64::from_le_bytes(note.get(at..at + 8)?.try_into().ok()?));
    // Up to Windows 8 the name is 260 letters; since Windows 10 its length comes first.
    let name = match number(0)? {
        1 => note.get(24..)?,
        2 => {
            let letters = u32::from_le_bytes(note.get(24..28)?.try_into().ok()?) as usize;
            note.get(28..28 + letters.checked_mul(2)?)?
        }
        _ => return None,
    };
    let letters = name.as_chunks::<2>().0.iter().map(|&pair| u16::from_le_bytes(pair));
    let name = String::from_utf16(&letters.take_while(|&letter| letter != 0).collect::<Vec<_>>()).ok()?;
    let was_at = PathBuf::from(name);
    was_at.file_name()?;
    Some(Note {
        was_at,
        thrown_away: number(16)? / 10_000_000 - TO_UNIX,
        bytes: u64::try_from(number(8)?).unwrap_or(0),
    })
}

/// Where the note of a file of the bin is.
fn note_of(file: &Path) -> Option<PathBuf> {
    let name = file.file_name()?.to_str()?;
    Some(file.with_file_name(format!("$I{}", name.strip_prefix("$R")?)))
}

fn read_note_of(file: &Path) -> Option<Note> {
    read_note(&std::fs::read(note_of(file)?).ok()?)
}

/// The folders of the bin that are this user's, one for each disk that has any.
pub fn folders() -> Vec<PathBuf> {
    let Some(user) = crate::settings::user_profile::current_user_sid_string() else {
        return Vec::new();
    };
    ('A'..='Z')
        .filter(|letter| {
            crate::disks::drive_type(Path::new(&format!(r"{letter}:\"))) == FIXED
        })
        .map(|letter| PathBuf::from(format!(r"{letter}:\$Recycle.Bin")).join(&user))
        .filter(|folder| folder.is_dir())
        .collect()
}

/// Whether what is thrown away at `path` goes to a bin: a pen drive and a server have none, and what
/// is deleted there is gone.
pub fn has_bin(path: &Path) -> bool {
    path.ancestors().last().is_some_and(|root| crate::disks::drive_type(root) == FIXED)
}

/// Everything in the bin, by the names it had. The date of its creation is that of when it was
/// thrown away.
pub fn list() -> Vec<FsEntryRaw> {
    folders().iter().flat_map(|folder| list_in(folder)).collect()
}

fn list_in(folder: &Path) -> Vec<FsEntryRaw> {
    let Ok(files) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    files
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let note = read_note_of(&path)?;
            let about = file.metadata().ok()?;
            let is_dir = about.is_dir();
            let extension = note.was_at.extension().filter(|_| !is_dir);
            let modified = about.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
            Some(FsEntryRaw {
                name: note.was_at.file_name()?.to_string_lossy().into_owned(),
                path,
                is_dir,
                is_hidden: false,
                is_system: false,
                is_symlink: about.file_type().is_symlink(),
                size_bytes: note.bytes,
                modified_unix_secs: modified.map_or(0, |since| since.as_secs() as i64),
                created_unix_secs: note.thrown_away,
                accessed_unix_secs: 0,
                extension: extension.map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default(),
            })
        })
        .collect()
}

/// Puts files of the bin back where they were, or into a folder, beside whatever has their name by
/// now, and tells where each is.
pub fn put_back(files: &[PathBuf], into: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let mut there = Vec::with_capacity(files.len());
    let mut failed = None;
    for file in files {
        match put_one_back(file, into) {
            Ok(path) => there.push(path),
            Err(why) => failed = failed.or(Some(why)),
        }
    }
    tell_windows();
    failed.map_or(Ok(there), Err)
}

fn put_one_back(file: &Path, into: Option<&Path>) -> Result<PathBuf, String> {
    let gone = || finder_strings().not_in_trash.to_string();
    let note = read_note_of(file).ok_or_else(gone)?;
    let folder = into.or_else(|| note.was_at.parent()).ok_or_else(gone)?;
    std::fs::create_dir_all(folder).map_err(|why| why.to_string())?;
    let stem = if file.is_dir() { note.was_at.file_name() } else { note.was_at.file_stem() };
    let stem = stem.ok_or_else(gone)?.to_string_lossy().into_owned();
    let name = note.was_at.file_name().ok_or_else(gone)?.to_string_lossy().into_owned();
    let to = free_name(folder, &stem, &name[stem.len()..]);
    if give_name(file, &to).is_err() {
        // To another disk, perhaps, or to where the user has to say that it may go.
        move_as(file, &to)?;
    }
    if let Some(note) = note_of(file) {
        let _ = std::fs::remove_file(note);
    }
    Ok(to)
}

/// Undoes having thrown away what was at `paths`: of those thrown away from each, the last. It does
/// nothing if one of the places is taken by now, so that doing it again throws away the same files.
pub fn put_back_from(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    if let Some(there) = paths.iter().find(|path| path.symlink_metadata().is_ok()) {
        return Err(taken(there));
    }
    let files = last_from(&folders(), paths);
    if files.len() < paths.len() {
        let there = if files.is_empty() { Ok(Vec::new()) } else { put_back(&files, None) };
        return there.and_then(|_| Err(finder_strings().not_in_trash.to_string()));
    }
    put_back(&files, None)
}

fn last_from(folders: &[PathBuf], paths: &[PathBuf]) -> Vec<PathBuf> {
    let thrown: Vec<(PathBuf, Note)> = folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flat_map(|files| files.flatten().map(|file| file.path()))
        .filter_map(|file| read_note_of(&file).map(|note| (file, note)))
        .filter(|(file, _)| file.symlink_metadata().is_ok())
        .collect();
    let is_from = |note: &Note, path: &PathBuf| note.was_at.as_os_str().eq_ignore_ascii_case(path.as_os_str());
    paths
        .iter()
        .filter_map(|path| {
            let from_there = thrown.iter().filter(|(_, note)| is_from(note, path));
            from_there.max_by_key(|(_, note)| note.thrown_away).map(|(file, _)| file.clone())
        })
        .collect()
}

/// Deletes files of the bin for good.
pub fn delete(files: &[PathBuf]) -> Result<(), String> {
    let known: Vec<PathBuf> = files.iter().filter(|file| read_note_of(file).is_some()).cloned().collect();
    let done = Win32Filesystem.delete_permanent(&known).map_err(|why| why.to_string());
    for file in known.iter().filter(|file| file.symlink_metadata().is_err()) {
        if let Some(note) = note_of(file) {
            let _ = std::fs::remove_file(note);
        }
    }
    tell_windows();
    done
}

/// Deletes everything in the bin for good, of all disks. Whoever calls it asked before.
pub fn empty() {
    let _com = ComStaGuard::init();
    // SAFETY: with no folder it is the bin of every disk; Windows shows how far it is.
    let _ = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION) };
    tell_windows();
}

/// Has the Dock, the desktop and the Explorer look at the bin again.
fn tell_windows() {
    if cfg!(test) {
        return;
    }
    // SAFETY: the list is Windows' own, given back once it was told of.
    unsafe {
        if let Ok(bin) = SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None) {
            SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_IDLIST, Some(bin.cast::<c_void>()), None);
            CoTaskMemFree(Some(bin.cast::<c_void>()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(version: i64, was_at: &Path, thrown_away: i64, bytes: i64) -> Vec<u8> {
        let mut name: Vec<u16> = was_at.to_string_lossy().encode_utf16().chain([0]).collect();
        let mut out = Vec::new();
        for number in [version, bytes, (thrown_away + TO_UNIX) * 10_000_000] {
            out.extend(number.to_le_bytes());
        }
        if version == 1 {
            name.resize(260, 0);
        } else {
            out.extend((name.len() as u32).to_le_bytes());
        }
        out.extend(name.iter().flat_map(|letter| letter.to_le_bytes()));
        out
    }

    /// A folder of its own that goes with the test, with a bin and a place where files were.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("mako-trash-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(folder.join("bin")).unwrap();
            Self(folder)
        }

        fn bin(&self) -> PathBuf {
            self.0.join("bin")
        }

        fn throw(&self, code: &str, was_at: &Path, when: i64, text: &str) -> PathBuf {
            let file = self.bin().join(format!("$R{code}"));
            std::fs::write(&file, text).unwrap();
            std::fs::write(note_of(&file).unwrap(), note(2, was_at, when, text.len() as i64)).unwrap();
            file
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn both_kinds_of_note_are_read_and_broken_ones_are_not() {
        let was_at = PathBuf::from(r"D:\Fotos\férias.jpg");
        let says = Note { was_at: was_at.clone(), thrown_away: 1_796_397_960, bytes: 42 };
        for version in [1, 2] {
            assert_eq!(read_note(&note(version, &was_at, says.thrown_away, 42)), Some(says.clone()));
        }
        let whole = note(2, &was_at, says.thrown_away, 42);
        for len in 0..whole.len() - 2 {
            assert_eq!(read_note(&whole[..len]), None, "{len}");
        }
        assert_eq!(read_note(&note(3, &was_at, 0, 0)), None);
        assert_eq!(read_note(&note(2, Path::new(r"C:\"), 0, 0)), None);
        let mut endless = whole;
        endless[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read_note(&endless), None);
    }

    #[test]
    fn what_is_in_the_bin_has_the_name_it_had() {
        let place = Place::new("list");
        place.throw("ABC123.txt", Path::new(r"C:\Notas\Lista.TXT"), 1000, "leite");
        std::fs::write(place.bin().join("desktop.ini"), "").unwrap();
        std::fs::write(place.bin().join("$RLOST.txt"), "").unwrap();
        let found = list_in(&place.bin());
        assert_eq!(found.len(), 1);
        let file = &found[0];
        assert_eq!((file.name.as_str(), file.extension.as_str()), ("Lista.TXT", "txt"));
        assert_eq!((file.size_bytes, file.created_unix_secs, file.is_dir), (5, 1000, false));
        assert_eq!(file.path, place.bin().join("$RABC123.txt"));
    }

    #[test]
    fn a_file_goes_back_and_never_over_another() {
        let place = Place::new("back");
        // Its folder is gone too: it is made again.
        let was_at = place.0.join("casa").join("a.tar.gz");
        let first = place.throw("1.gz", &was_at, 10, "one");
        assert_eq!(put_back(std::slice::from_ref(&first), None), Ok(vec![was_at.clone()]));
        assert_eq!(std::fs::read_to_string(&was_at).unwrap(), "one");
        assert!(!first.exists() && !note_of(&first).unwrap().exists());

        let second = place.throw("2.gz", &was_at, 20, "two");
        let there = put_back(&[second], None).unwrap();
        assert_ne!(there[0], was_at);
        assert_eq!(std::fs::read_to_string(&was_at).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(&there[0]).unwrap(), "two");

        // Into a folder, by the name it had.
        let third = place.throw("3.gz", &was_at, 30, "three");
        assert_eq!(put_back(&[third], Some(&place.0)), Ok(vec![place.0.join("a.tar.gz")]));

        // One that is not of the bin is left alone.
        assert!(put_back(std::slice::from_ref(&was_at), None).is_err());
        assert!(was_at.exists());
    }

    #[test]
    fn undoing_takes_the_last_one_thrown_away_from_there() {
        let place = Place::new("undo");
        let (a, b) = (place.0.join("a.txt"), place.0.join("b.txt"));
        place.throw("OLD.txt", &a, 10, "old");
        let new = place.throw("NEW.txt", &a, 20, "new");
        let other = place.throw("B.txt", &b, 5, "b");
        let upper = PathBuf::from(a.to_string_lossy().to_uppercase());
        assert_eq!(last_from(&[place.bin()], &[upper, b]), [new.clone(), other]);
        assert!(last_from(&[place.bin()], &[place.0.join("c.txt")]).is_empty());
        // Another file has the name by now.
        std::fs::write(&a, "newer").unwrap();
        assert!(put_back_from(std::slice::from_ref(&a)).is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "newer");
        assert!(new.exists());
    }

    #[test]
    fn deleting_takes_the_note_too_and_nothing_that_is_not_of_the_bin() {
        let place = Place::new("delete");
        let file = place.throw("X.txt", &place.0.join("x.txt"), 1, "x");
        let mine = place.0.join("mine.txt");
        std::fs::write(&mine, "mine").unwrap();
        delete(&[file.clone(), mine.clone()]).unwrap();
        assert!(!file.exists() && !note_of(&file).unwrap().exists());
        assert!(mine.exists());
    }
}
