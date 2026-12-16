//! The files opened last as the launcher shows them: where each shortcut of Windows' Recent
//! folder leads, its thumbnail and when it was opened. Read on a thread of their own, as any of
//! it can take its time (a drive asleep, a large picture).

use std::collections::HashMap;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use shell_core::IconBitmap;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SIIGBF_RESIZETOFIT,
    SIIGBF_THUMBNAILONLY, ShellLink,
};
use windows::core::{Interface, PCWSTR};

use super::PanelWake;
use crate::icons::extract_path_icon_bitmap;
use crate::tracker::{ComStaGuard, to_wide_null};

/// The most kept between openings.
const KEPT: usize = 120;

/// What there is to show of one file.
#[derive(Clone)]
pub(super) struct FileLook {
    pub folder: bool,
    /// When it was opened, in milliseconds since 1970.
    pub opened_ms: u64,
    pub picture: Arc<IconBitmap>,
    /// `picture` is what is in the file, not its icon.
    pub thumbnail: bool,
    /// Of a folder: the newest files in it, at most four.
    pub inside: Vec<Inside>,
}

/// A file in a folder: what is in it, or else its icon.
#[derive(Clone)]
pub(super) struct Inside {
    pub picture: Arc<IconBitmap>,
    pub thumbnail: bool,
}

/// The newest files of `folder`, those with something to show first. Not all of a very large one is
/// looked through, and no file is opened for more than its thumbnail.
pub(super) fn newest_in(folder: &Path, side: u32) -> Vec<Inside> {
    const READ: usize = 600;
    const TRIED: usize = 8;
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .take(READ)
        .filter_map(|entry| {
            let data = entry.metadata().ok()?;
            let hidden = data.file_attributes() & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0;
            (data.is_file() && !hidden).then(|| (data.modified().unwrap_or(UNIX_EPOCH), entry.path()))
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    files.truncate(TRIED);
    let (mut seen, mut plain) = (Vec::new(), Vec::new());
    for (_, path) in &files {
        match thumbnail(path, side) {
            Some(picture) => seen.push(Inside { picture: Arc::new(picture), thumbnail: true }),
            None => plain.push(path),
        }
        if seen.len() == 4 {
            break;
        }
    }
    let left = 4 - seen.len();
    seen.extend(plain.into_iter().take(left).map(|path| Inside {
        picture: Arc::new(extract_path_icon_bitmap(path, false, side.min(64))),
        thumbnail: false,
    }));
    seen
}

static LOOKS: LazyLock<Mutex<HashMap<(String, u32), FileLook>>> = LazyLock::new(Mutex::default);

/// The look of the shortcut `link`, if it was read before at that size.
pub(super) fn kept(link: &str, side: u32) -> Option<FileLook> {
    let looks = LOOKS.lock().unwrap_or_else(PoisonError::into_inner);
    looks.get(&(link.to_owned(), side)).cloned()
}

pub(super) struct FileReader {
    ask: Sender<(String, u32)>,
    pub(super) read: Receiver<(String, FileLook)>,
}

impl FileReader {
    pub(super) fn start(wake: PanelWake) -> Self {
        let (ask, asked) = mpsc::channel::<(String, u32)>();
        let (done, read) = mpsc::channel();
        // It ends when the panel goes, its end of the channel with it.
        let _ = std::thread::Builder::new()
            .name("mako-launcher-files".into())
            .spawn(move || {
                let _com = ComStaGuard::init();
                while let Ok((link, side)) = asked.recv() {
                    let look = look_at(&link, side);
                    let mut looks = LOOKS.lock().unwrap_or_else(PoisonError::into_inner);
                    if looks.len() >= KEPT {
                        looks.clear();
                    }
                    looks.insert((link.clone(), side), look.clone());
                    drop(looks);
                    if done.send((link, look)).is_err() {
                        break;
                    }
                    wake.wake();
                }
            });
        Self { ask, read }
    }

    /// Has the file behind `link` read, its thumbnail at most `side` pixels wide.
    pub(super) fn ask(&self, link: &str, side: u32) {
        let _ = self.ask.send((link.to_owned(), side));
    }
}

fn look_at(link: &str, side: u32) -> FileLook {
    let path = Path::new(link);
    let opened_ms = std::fs::metadata(path)
        .and_then(|data| data.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    let target = where_to(path);
    let shown = target.as_deref().unwrap_or(path);
    let folder = shown.is_dir();
    let picture = (!folder).then(|| thumbnail(shown, side)).flatten();
    let inside = if folder { newest_in(shown, side) } else { Vec::new() };
    FileLook {
        folder,
        opened_ms,
        inside,
        thumbnail: picture.is_some(),
        picture: Arc::new(
            picture.unwrap_or_else(|| extract_path_icon_bitmap(shown, folder, side.min(96))),
        ),
    }
}

/// Where the shortcut at `link` leads, as it says itself: nothing is looked for.
fn where_to(link: &Path) -> Option<PathBuf> {
    let wide = to_wide_null(&link.to_string_lossy());
    let mut path = [0u16; 1024];
    // SAFETY: COM is started on this thread, and both buffers outlive their calls.
    unsafe {
        let shortcut: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = shortcut.cast().ok()?;
        file.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
        shortcut.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
    }
    let len = path.iter().position(|&unit| unit == 0)?;
    (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&path[..len])))
}

/// What is in the file, as Explorer pictures it; `None` when it only has an icon.
fn thumbnail(path: &Path, side: u32) -> Option<IconBitmap> {
    let wide = to_wide_null(&path.to_string_lossy());
    let size = SIZE {
        cx: side as i32,
        cy: side as i32,
    };
    // SAFETY: COM is started on this thread; the bitmap is taken over (and freed) when read.
    let bitmap = unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        factory
            .GetImage(size, SIIGBF_THUMBNAILONLY | SIIGBF_RESIZETOFIT)
            .ok()?
    };
    crate::finder_fs::hbitmap_to_icon_bitmap(bitmap)
}

/// The kinds the files page sorts into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FileKind {
    All,
    Images,
    Documents,
    Folders,
}

impl FileKind {
    pub(super) const ALL: [Self; 4] = [Self::All, Self::Images, Self::Documents, Self::Folders];

    /// Whether the file called `name` is one of these; `folder` as far as it is known.
    pub(super) fn has(self, name: &str, folder: Option<bool>) -> bool {
        const IMAGES: [&str; 12] = [
            "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "avif", "svg", "tif", "tiff", "psd",
        ];
        const DOCUMENTS: [&str; 20] = [
            "pdf", "doc", "docx", "odt", "rtf", "txt", "md", "xls", "xlsx", "ods", "csv", "ppt",
            "pptx", "odp", "epub", "pages", "numbers", "key", "tex", "log",
        ];
        let ending = Path::new(name)
            .extension()
            .map(|end| end.to_string_lossy().to_lowercase());
        let one_of = |all: &[&str]| ending.as_deref().is_some_and(|end| all.contains(&end));
        match self {
            Self::All => true,
            Self::Images => folder != Some(true) && one_of(&IMAGES),
            Self::Documents => folder != Some(true) && one_of(&DOCUMENTS),
            Self::Folders => folder.unwrap_or(ending.is_none()),
        }
    }
}
