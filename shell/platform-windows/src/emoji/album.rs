//! The emojis drawn already, in a file: each is drawn once for a font and a size, and read from
//! there ever after. So the picker opens with no font to ask, however slow the PC, and only what is
//! on the card, or about to be, has to be in memory.
//!
//! It is a store of what can be drawn again: whatever is wrong with it, it is as if nothing had been
//! drawn yet.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use shell_core::{SkinTone, emoji_at, emoji_symbols, emojis};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

use super::pen::Face;

/// What the file begins with, and then what it was drawn for. Another one when its form changes.
const MARK: &[u8; 8] = b"MKEMOJI1";
const HEAD: usize = MARK.len() + 32;
/// How many files there may be: two sizes of two sets.
const FILES: usize = 4;
/// The place of one that has no picture of its own: it comes as letters, in the text's colour.
const LETTERS: u32 = u32::MAX;

/// What the album has for an emoji.
pub(super) enum Page {
    /// Nothing yet.
    Empty,
    /// Premultiplied BGRA, a square.
    Picture(Arc<[u32]>),
    /// It is drawn anew each time.
    Letters,
}

/// Where a picture is, counted from 1, and the sum of its pixels.
type Place = (u32, u32);

struct Index {
    places: Vec<Place>,
    /// How many pictures were ever put in.
    count: u32,
    shows: Option<Arc<[bool]>>,
}

pub(super) struct Album {
    file: File,
    symbols: bool,
    side: u32,
    index: Mutex<Index>,
}

/// What a file is for.
type Key = [u8; 32];
static OPEN: Mutex<Vec<(Key, Weak<Album>)>> = Mutex::new(Vec::new());

/// The album of what `face` draws in squares of `side` pixels, `size` large. `None` when there can
/// be no file: everything is then drawn as it is needed.
pub(super) fn album(face: &Face, side: u32, size: u32) -> Option<Arc<Album>> {
    let folder = folder()?;
    let key = key(face, side, size);
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    open.retain(|(_, album)| album.strong_count() > 0);
    let there = open.iter().find(|(of, _)| *of == key);
    if let Some(album) = there.and_then(|(_, album)| album.upgrade()) {
        return Some(album);
    }
    let album = Arc::new(Album::open(&folder, face, side, &key).ok()?);
    open.push((key, Arc::downgrade(&album)));
    Some(album)
}

/// Google's set is gone from this PC, and what was drawn from it goes too.
pub(super) fn forget_pack() {
    let Some(folder) = folder() else { return };
    let of_the_pack = letter(&Face::File(PathBuf::new()));
    for (file, _) in files(&folder) {
        if named(&file).starts_with(of_the_pack) {
            let _ = fs::remove_file(file);
        }
    }
}

/// Tests have none, but where they say.
fn folder() -> Option<PathBuf> {
    if cfg!(test) {
        return std::env::var_os("MAKO_EMOJI_ALBUM").map(PathBuf::from);
    }
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("MakoShell").join("emoji"))
}

/// What the name of a file begins with.
const fn letter(face: &Face) -> &'static str {
    match face {
        Face::Windows => "drawn-windows-",
        Face::File(_) => "drawn-pack-",
        Face::Symbols => "drawn-symbols-",
    }
}

fn named(file: &Path) -> &str {
    file.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

/// The albums in `folder`, the one written to last first.
fn files(folder: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|file| named(&file.path()).starts_with("drawn-"))
        .filter_map(|file| Some((file.path(), file.metadata().ok()?.modified().ok()?)))
        .collect();
    files.sort_by_key(|(_, written)| std::cmp::Reverse(*written));
    files
}

/// Tells what is drawn from what: the font as it is today, the size, and Mako's own list.
fn key(face: &Face, side: u32, size: u32) -> Key {
    let of_windows = |name: &str| {
        let windows = std::env::var_os("SystemRoot").unwrap_or_default();
        PathBuf::from(windows).join("Fonts").join(name)
    };
    let font = match face {
        Face::Windows => of_windows("seguiemj.ttf"),
        Face::Symbols => of_windows("seguisym.ttf"),
        Face::File(file) => file.clone(),
    };
    let about = fs::metadata(&font).ok();
    let written = about
        .as_ref()
        .and_then(|about| about.modified().ok()?.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    let mut key = Sha256::new();
    for part in [
        letter(face).to_string(),
        font.to_string_lossy().into_owned(),
        about.map_or(0, |about| about.len()).to_string(),
        written.to_string(),
        side.to_string(),
        size.to_string(),
    ] {
        key.update(part.as_bytes());
        key.update([0]);
    }
    key.update(list());
    key.finalize().into()
}

/// Mako's list of emojis and characters, whose order the places go by.
fn list() -> &'static Key {
    static LIST: OnceLock<Key> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut list = Sha256::new();
        for text in emojis().iter().map(|emoji| emoji.text(SkinTone::Yellow)) {
            list.update(text.as_bytes());
            list.update([0]);
        }
        for text in emoji_symbols().iter().flatten() {
            list.update(text.as_bytes());
            list.update([0]);
        }
        list.finalize().into()
    })
}

/// How many places there are.
fn places(symbols: bool) -> usize {
    if symbols {
        emoji_symbols().iter().map(Vec::len).sum()
    } else {
        emojis().len() * SkinTone::ALL.len()
    }
}

/// Which of them is that of `text`.
fn place_of(symbols: bool, text: &str) -> Option<usize> {
    if symbols {
        static PLACES: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
        let places = PLACES.get_or_init(|| {
            let all = emoji_symbols().iter().flatten().enumerate();
            all.map(|(at, text)| (*text, at)).collect()
        });
        return places.get(text).copied();
    }
    let (at, tone) = emoji_at(text)?;
    // Written in another way it may look another way.
    let nth = SkinTone::ALL.iter().position(|of| *of == tone)?;
    (emojis()[at].text(tone) == text).then_some(at * SkinTone::ALL.len() + nth)
}

/// Tells a picture from one half written, or none. Never 0.
fn sum(pixels: &[u32]) -> u32 {
    let mix = |sum: u32, pixel: &u32| (sum ^ pixel).wrapping_mul(0x0100_0193).rotate_left(5);
    pixels.iter().fold(0x811C_9DC5, mix) | 1
}

impl Album {
    #[cfg(test)]
    pub(super) fn within(folder: &Path, face: &Face, side: u32, size: u32) -> Option<Arc<Self>> {
        let album = Self::open(folder, face, side, &key(face, side, size));
        album.ok().map(Arc::new)
    }

    fn open(folder: &Path, face: &Face, side: u32, key: &Key) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let name = key[..8]
            .iter()
            .fold(letter(face).to_string(), |name, byte| {
                format!("{name}{byte:02x}")
            });
        let path = folder.join(name + ".bin");
        // Ours alone to write; it may be deleted under us.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
            .open(&path)?;
        let symbols = *face == Face::Symbols;
        let album = Self {
            file,
            symbols,
            side,
            index: Mutex::new(Index {
                places: vec![(0, 0); places(symbols)],
                count: 0,
                shows: None,
            }),
        };
        if !album.read_index(key) {
            *album.index() = Index {
                places: vec![(0, 0); places(symbols)],
                count: 0,
                shows: None,
            };
            album.file.set_len(0)?;
            let mut head = Vec::with_capacity(HEAD);
            head.extend_from_slice(MARK);
            head.extend_from_slice(key);
            write_all_at(&album.file, &head, 0)?;
            album.file.set_len(album.offset(0))?;
            let others = files(folder).into_iter().filter(|(file, _)| *file != path);
            for (old, _) in others.skip(FILES - 1) {
                let _ = fs::remove_file(old);
            }
        }
        Ok(album)
    }

    fn index(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether what is in the file is for `key`, and where all of it is.
    fn read_index(&self, key: &Key) -> bool {
        let shown = self.shown_bytes();
        let mut index = self.index();
        let mut bytes = vec![0; HEAD + shown + index.places.len() * size_of::<Place>()];
        if read_exact_at(&self.file, &mut bytes, 0).is_err()
            || !bytes.starts_with(MARK)
            || bytes[MARK.len()..HEAD] != key[..]
        {
            return false;
        }
        let shows = &bytes[HEAD..HEAD + shown];
        index.shows = (shown > 0 && shows.iter().all(|byte| matches!(byte, 1 | 2)))
            .then(|| shows.iter().map(|byte| *byte == 1).collect());
        let (words, _) = bytes[HEAD + shown..].as_chunks::<4>();
        let words: Vec<u32> = words.iter().copied().map(u32::from_le_bytes).collect();
        index.places = words.as_chunks().0.iter().map(|&[at, sum]| (at, sum)).collect();
        let numbers = index.places.iter().map(|(at, _)| *at);
        index.count = numbers.filter(|at| *at != LETTERS).max().unwrap_or(0);
        // More than there can be: it was not us who wrote it.
        index.count as usize <= index.places.len() * 2
    }

    /// One for each emoji: not asked, shown, not shown.
    fn shown_bytes(&self) -> usize {
        if self.symbols { 0 } else { emojis().len() }
    }

    /// Where the picture after `count` others is.
    fn offset(&self, count: u32) -> u64 {
        let index = HEAD + self.shown_bytes() + places(self.symbols) * size_of::<Place>();
        let picture = u64::from(self.side * self.side) * 4;
        index.next_multiple_of(4096) as u64 + u64::from(count) * picture
    }

    /// Which emojis the font shows, once it was asked.
    pub(super) fn shows(&self) -> Option<Arc<[bool]>> {
        self.index().shows.clone()
    }

    pub(super) fn keep_shows(&self, shows: &Arc<[bool]>) {
        if shows.len() != self.shown_bytes() {
            return;
        }
        let bytes: Vec<u8> = shows
            .iter()
            .map(|shown| if *shown { 1 } else { 2 })
            .collect();
        if write_all_at(&self.file, &bytes, HEAD as u64).is_ok() {
            self.index().shows = Some(Arc::clone(shows));
        }
    }

    /// Whether `text` could be here and is not yet.
    pub(super) fn lacks(&self, text: &str) -> bool {
        place_of(self.symbols, text).is_some_and(|place| self.index().places[place].0 == 0)
    }

    pub(super) fn page(&self, text: &str) -> Page {
        let Some(place) = place_of(self.symbols, text) else {
            return Page::Empty;
        };
        let (at, expected) = self.index().places[place];
        match at {
            0 => return Page::Empty,
            LETTERS => return Page::Letters,
            _ => {}
        }
        let mut bytes = vec![0; (self.side * self.side * 4) as usize];
        if read_exact_at(&self.file, &mut bytes, self.offset(at - 1)).is_ok() {
            let pixels: Arc<[u32]> = bytes.as_chunks().0.iter().copied().map(u32::from_le_bytes).collect();
            if sum(&pixels) == expected {
                return Page::Picture(pixels);
            }
        }
        // Not what was written: it is drawn again.
        self.index().places[place] = (0, 0);
        Page::Empty
    }

    pub(super) fn keep(&self, text: &str, pixels: &[u32]) {
        if pixels.len() != (self.side * self.side) as usize {
            return;
        }
        let Some(place) = place_of(self.symbols, text) else {
            return;
        };
        let count = {
            let mut index = self.index();
            if index.places[place].0 != 0 {
                return;
            }
            index.count += 1;
            index.count
        };
        let bytes: Vec<u8> = pixels
            .iter()
            .flat_map(|pixel| pixel.to_le_bytes())
            .collect();
        if write_all_at(&self.file, &bytes, self.offset(count - 1)).is_ok() {
            self.write_place(place, (count, sum(pixels)));
        }
    }

    /// `text` has no picture of its own.
    pub(super) fn keep_letters(&self, text: &str) {
        if let Some(place) = place_of(self.symbols, text) {
            self.write_place(place, (LETTERS, 0));
        }
    }

    /// Only once the picture is there: one cut short is as if it had not been drawn.
    fn write_place(&self, place: usize, of: Place) {
        let mut entry = [0; size_of::<Place>()];
        entry[..4].copy_from_slice(&of.0.to_le_bytes());
        entry[4..].copy_from_slice(&of.1.to_le_bytes());
        let at = HEAD + self.shown_bytes() + place * entry.len();
        if write_all_at(&self.file, &entry, at as u64).is_ok() {
            self.index().places[place] = of;
        }
    }
}

fn read_exact_at(file: &File, mut into: &mut [u8], mut at: u64) -> io::Result<()> {
    while !into.is_empty() {
        let read = file.seek_read(into, at)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        into = &mut into[read..];
        at += read as u64;
    }
    Ok(())
}

fn write_all_at(file: &File, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        let written = file.seek_write(bytes, at)?;
        if written == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[written..];
        at += written as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: u32 = 8;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("mako-album-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&folder);
            Self(folder)
        }

        fn open(&self, face: &Face, size: u32) -> io::Result<Album> {
            Album::open(&self.0, face, SIDE, &key(face, SIDE, size))
        }

        fn album(&self, face: &Face, size: u32) -> Album {
            self.open(face, size).unwrap()
        }

        fn only_file(&self) -> PathBuf {
            let files = files(&self.0);
            assert_eq!(files.len(), 1);
            files[0].0.clone()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn drawing(of: u32) -> Vec<u32> {
        (0..SIDE * SIDE).map(|pixel| pixel * 7919 + of).collect()
    }

    fn picture(album: &Album, text: &str) -> Option<Vec<u32>> {
        match album.page(text) {
            Page::Picture(pixels) => Some(pixels.to_vec()),
            Page::Empty | Page::Letters => None,
        }
    }

    #[test]
    fn what_was_drawn_is_there_the_next_time() {
        let folder = Folder::new("again");
        let album = folder.album(&Face::Windows, 6);
        assert!(album.lacks("😀") && album.shows().is_none());
        album.keep("😀", &drawing(1));
        album.keep("👍🏽", &drawing(2));
        // The first stays; what is no emoji, or of another size, is not taken.
        album.keep("😀", &drawing(3));
        album.keep("a", &drawing(4));
        album.keep("💀", &[1, 2, 3]);
        album.keep_letters("🇧🇷");
        let shows: Arc<[bool]> = (0..emojis().len()).map(|at| at % 3 != 0).collect();
        album.keep_shows(&shows);
        let check = |album: &Album| {
            assert_eq!(picture(album, "😀"), Some(drawing(1)));
            assert_eq!(picture(album, "👍🏽"), Some(drawing(2)));
            assert!(matches!(album.page("👍"), Page::Empty) && album.lacks("👍"));
            assert!(matches!(album.page("🇧🇷"), Page::Letters) && !album.lacks("🇧🇷"));
            assert!(matches!(album.page("a"), Page::Empty) && !album.lacks("a"));
            assert!(album.lacks("💀"));
            assert_eq!(album.shows().as_deref(), Some(&*shows));
            // Another program finds it taken, and does without.
            assert!(folder.open(&Face::Windows, 6).is_err());
        };
        check(&album);
        drop(album);
        check(&folder.album(&Face::Windows, 6));
    }

    #[test]
    fn what_is_broken_is_drawn_again() {
        let folder = Folder::new("broken");
        let album = folder.album(&Face::Windows, 6);
        album.keep("😀", &drawing(1));
        album.keep("💀", &drawing(2));
        let second = album.offset(1);
        drop(album);
        let path = folder.only_file();
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        file.seek_write(&[9; 5], second + 3).unwrap();
        drop(file);
        let album = folder.album(&Face::Windows, 6);
        assert_eq!(picture(&album, "😀"), Some(drawing(1)));
        assert!(!album.lacks("💀"));
        assert!(matches!(album.page("💀"), Page::Empty) && album.lacks("💀"));
        album.keep("💀", &drawing(5));
        drop(album);
        let again = folder.album(&Face::Windows, 6);
        assert_eq!(picture(&again, "💀"), Some(drawing(5)));
        drop(again);
        // Cut short, or no album at all, it begins anew.
        let cut = fs::read(&path).unwrap()[..300].to_vec();
        for bytes in [cut, vec![255; 200_000], Vec::new()] {
            fs::write(&path, bytes).unwrap();
            let album = folder.album(&Face::Windows, 6);
            assert!(album.lacks("😀") && album.shows().is_none());
            album.keep("😀", &drawing(7));
            assert_eq!(picture(&album, "😀"), Some(drawing(7)));
        }
    }

    #[test]
    fn each_font_and_size_has_its_own_and_the_oldest_go() {
        let folder = Folder::new("sizes");
        let symbol = emoji_symbols()[1][2];
        let album = folder.album(&Face::Symbols, 6);
        album.keep(symbol, &drawing(1));
        assert_eq!(picture(&album, symbol), Some(drawing(1)));
        assert!(!album.lacks("😀"));
        drop(album);
        for size in 1..9 {
            assert!(folder.album(&Face::Windows, size).lacks("😀"));
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let left = files(&folder.0);
        assert_eq!(left.len(), FILES);
        let of_windows = letter(&Face::Windows);
        assert!(left.iter().all(|(file, _)| named(file).starts_with(of_windows)));
    }
}
