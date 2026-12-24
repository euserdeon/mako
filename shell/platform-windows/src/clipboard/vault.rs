//! The copies on the disk, in `%LOCALAPPDATA%\MakoShell\clipboard`: a list, and beside it what
//! each one is and its small picture. Windows encrypts every file for the user's own account
//! (`CryptProtectData`): on another account, or read from another computer, they say nothing.
//!
//! The files are named after the copies' numbers, never after what they are.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use shell_core::ClipShelf;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

const LIST: &str = "list";

/// What there is of each copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Contents,
    Thumb,
}

impl Part {
    const ALL: [Self; 2] = [Self::Contents, Self::Thumb];

    const fn ending(self) -> &'static str {
        match self {
            Self::Contents => "clip",
            Self::Thumb => "thumb",
        }
    }
}

pub(crate) struct Vault {
    folder: PathBuf,
}

impl Vault {
    pub fn at(folder: PathBuf) -> Self {
        Self { folder }
    }

    pub fn of_the_user() -> Option<Self> {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        Some(Self::at(local.join("MakoShell").join("clipboard")))
    }

    fn file(&self, id: u64, part: Part) -> PathBuf {
        self.folder.join(format!("{id:016x}.{}", part.ending()))
    }

    /// The list as saved, with the copies that are whole. `None` if there is none, or none this
    /// account can read.
    pub fn load(&self) -> Option<ClipShelf> {
        let raw = unprotect(&read_when_free(&self.folder.join(LIST))?)?;
        let mut shelf: ClipShelf = serde_json::from_slice(&raw).ok()?;
        shelf.keep_only(|id| self.file(id, Part::Contents).is_file());
        Some(shelf)
    }

    pub fn save(&self, shelf: &ClipShelf) -> bool {
        serde_json::to_vec(shelf).is_ok_and(|raw| self.write(&self.folder.join(LIST), &raw))
    }

    pub fn put(&self, id: u64, part: Part, bytes: &[u8]) -> bool {
        self.write(&self.file(id, part), bytes)
    }

    pub fn get(&self, id: u64, part: Part) -> Option<Vec<u8>> {
        unprotect(&fs::read(self.file(id, part)).ok()?)
    }

    pub fn delete(&self, id: u64) {
        for part in Part::ALL {
            let _ = fs::remove_file(self.file(id, part));
        }
    }

    /// Deletes the files of the copies `shelf` does not have: what a Mako that ended half-way
    /// left behind.
    pub fn sweep(&self, shelf: &ClipShelf) {
        self.delete_where(|path| {
            let id = path.file_stem().and_then(|name| u64::from_str_radix(name.to_str()?, 16).ok());
            path.file_name().is_some_and(|name| name != LIST)
                && id.is_none_or(|id| shelf.get(id).is_none())
        });
    }

    /// Deletes everything.
    pub fn wipe(&self) {
        self.delete_where(|_| true);
        let _ = fs::remove_dir(&self.folder);
    }

    /// Only its own files: the folder is the user's.
    fn delete_where(&self, which: impl Fn(&Path) -> bool) {
        let ours = |path: &Path| {
            path.file_name().is_some_and(|name| name == LIST)
                || path.extension().is_some_and(|ending| {
                    ending == NEW || Part::ALL.iter().any(|part| ending == part.ending())
                })
        };
        for entry in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if ours(&path) && which(&path) {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// Writes beside it and then swaps: a file is whole or is not there.
    fn write(&self, path: &Path, bytes: &[u8]) -> bool {
        let Some(sealed) = protect(bytes) else {
            return false;
        };
        let new = path.with_extension(NEW);
        let done = fs::create_dir_all(&self.folder).is_ok()
            && fs::write(&new, sealed).is_ok()
            && fs::rename(&new, path).is_ok();
        if !done {
            let _ = fs::remove_file(&new);
        }
        done
    }
}

const NEW: &str = "new";

/// Something else (an antivirus, a backup) may have the file for a moment: not being let in is
/// no reason to take the list for lost.
fn read_when_free(path: &Path) -> Option<Vec<u8>> {
    for _ in 0..10 {
        match fs::read(path) {
            Ok(bytes) => return Some(bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => return None,
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    None
}

fn protect(bytes: &[u8]) -> Option<Vec<u8>> {
    let input = blob_of(bytes)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` is `bytes`, only read; Windows allocates `output`, which `taken` frees.
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .ok()?;
        Some(taken(output))
    }
}

fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
    let input = blob_of(sealed)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: As above.
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            .ok()?;
        Some(taken(output))
    }
}

fn blob_of(bytes: &[u8]) -> Option<CRYPT_INTEGER_BLOB> {
    Some(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).ok()?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// # Safety
/// `blob` is one Windows allocated, and nobody uses it after.
unsafe fn taken(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    if blob.pbData.is_null() {
        return Vec::new();
    }
    // SAFETY: Windows wrote `cbData` bytes there. They are cleared before the memory goes back.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(blob.pbData, blob.cbData as usize);
        let out = bytes.to_vec();
        bytes.fill(0);
        LocalFree(Some(HLOCAL(blob.pbData.cast())));
        out
    }
}

#[cfg(test)]
pub(super) mod tests {
    use shell_core::{Clip, ClipKind};

    use super::*;

    /// A folder of the test's own, deleted when it ends.
    pub(in crate::clipboard) struct TestFolder(pub PathBuf);

    impl TestFolder {
        pub fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("mako-clips-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            Self(folder)
        }

        pub fn names(&self) -> Vec<String> {
            let files = fs::read_dir(&self.0).into_iter().flatten().flatten();
            let mut names: Vec<String> =
                files.map(|file| file.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn clip(text: &str) -> Clip {
        Clip {
            id: 0,
            kind: ClipKind::Text,
            text: text.to_string(),
            rich: false,
            count: 0,
            size: None,
            app: None,
            at: 0,
            pinned: false,
            loose_at: 0,
            digest: text.to_string(),
            bytes: 1,
        }
    }

    #[test]
    fn nothing_of_a_copy_can_be_read_in_its_files() {
        let folder = TestFolder::new("sealed");
        let vault = Vault::at(folder.0.clone());
        let words = "invented words nobody has";
        let mut shelf = ClipShelf::default();
        let id = shelf.add(clip(words), u64::MAX).id;
        assert!(vault.put(id, Part::Contents, words.as_bytes()) && vault.save(&shelf));
        assert_eq!(folder.names().len(), 2, "no file is left half-way");
        for name in folder.names() {
            let raw = fs::read(folder.0.join(&name)).unwrap();
            let holds = |bytes: &[u8]| raw.windows(bytes.len()).any(|part| part == bytes);
            assert!(!holds(b"invented") && !name.contains("invented"));
            assert!(!holds(&"invented".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()));
        }
        assert_eq!(vault.get(id, Part::Contents).as_deref(), Some(words.as_bytes()));
        assert_eq!(vault.load(), Some(shelf));
    }

    #[test]
    fn a_damaged_file_and_one_that_is_gone_are_no_copy() {
        let folder = TestFolder::new("damaged");
        let vault = Vault::at(folder.0.clone());
        assert!(vault.load().is_none() && vault.get(1, Part::Contents).is_none());
        let mut shelf = ClipShelf::default();
        let one = shelf.add(clip("one"), u64::MAX).id;
        let two = shelf.add(clip("two"), u64::MAX).id;
        vault.put(one, Part::Contents, b"one");
        vault.put(two, Part::Contents, b"");
        vault.save(&shelf);
        assert_eq!(vault.get(two, Part::Contents).as_deref(), Some(b"".as_slice()));

        fs::remove_file(vault.file(one, Part::Contents)).unwrap();
        let left = vault.load().unwrap();
        assert!(left.get(one).is_none() && left.get(two).is_some());
        fs::write(vault.file(two, Part::Contents), b"anything").unwrap();
        assert!(vault.get(two, Part::Contents).is_none());
        fs::write(folder.0.join(LIST), b"{}").unwrap();
        assert!(vault.load().is_none());
    }

    #[test]
    fn what_was_left_behind_is_swept_and_the_users_own_files_are_not() {
        let folder = TestFolder::new("swept");
        let vault = Vault::at(folder.0.clone());
        let mut shelf = ClipShelf::default();
        let id = shelf.add(clip("one"), u64::MAX).id;
        for id in [id, 77] {
            vault.put(id, Part::Contents, b"x");
            vault.put(id, Part::Thumb, b"x");
        }
        vault.save(&shelf);
        fs::write(folder.0.join("half.new"), b"x").unwrap();
        fs::write(folder.0.join("note.txt"), b"x").unwrap();
        vault.sweep(&shelf);
        assert_eq!(
            folder.names(),
            ["0000000000000001.clip", "0000000000000001.thumb", "list", "note.txt"]
        );
        vault.delete(id);
        assert_eq!(folder.names(), ["list", "note.txt"]);
        vault.wipe();
        assert_eq!(folder.names(), ["note.txt"]);
        fs::remove_file(folder.0.join("note.txt")).unwrap();
        vault.wipe();
        assert!(!folder.0.exists());
    }
}
