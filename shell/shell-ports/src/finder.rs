//! Platform-agnostic port traits and transfer models for Mako Finder.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use shell_core::IconBitmap;

use crate::PortError;

/// Raw filesystem entry metadata returned by a platform `FilesystemPort`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsEntryRaw {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_system: bool,
    pub is_symlink: bool,
    pub size_bytes: u64,
    /// Last modification timestamp in Unix seconds (UTC).
    pub modified_unix_secs: i64,
    /// Creation timestamp in Unix seconds (UTC).
    pub created_unix_secs: i64,
    /// When it was last opened, in Unix seconds (UTC); 0 when nobody knows.
    pub accessed_unix_secs: i64,
    /// Lowercase extension without leading dot (e.g. `"png"`, `"rs"`).
    pub extension: String,
}

/// Well-known user and system directories shown in the Finder sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KnownFolderKind {
    Recents,
    Applications,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    Home,
    OneDrive,
    ThisPc,
}

/// What kind of disk a volume is on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DiskKind {
    /// Inside the computer.
    #[default]
    Hard,
    /// On a cable or in a slot, or inside a file.
    External,
    Optical,
    /// A folder of another computer.
    Server,
}

impl DiskKind {
    /// Whether it can be ejected.
    pub const fn ejects(self) -> bool {
        !matches!(self, Self::Hard)
    }
}

/// Whether what is on a disk can be read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DiskState {
    #[default]
    Ready,
    /// It asks for a password first.
    Locked,
    /// It is not formatted, or in a way Windows does not know.
    Unreadable,
}

/// Mounted storage volume / logical drive displayed under Locations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriveVolume {
    pub root_path: PathBuf,
    pub label: String,
    /// Friendly display name such as `"Local Disk (C:)"` or `"Development (D:)"`.
    pub display_name: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub kind: DiskKind,
    /// How it is formatted, as `NTFS`; empty when that is not known.
    pub format: String,
    pub read_only: bool,
    pub state: DiskState,
}

/// File list read from or written to the OS clipboard (`CF_HDROP` on Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardFiles {
    pub paths: Vec<PathBuf>,
    pub is_cut: bool,
}

/// Font family/weight slot requested lazily by `mako_ui::TextEngine`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFaceSlot {
    Regular,
    Semibold,
    Bold,
    Italic,
    BoldItalic,
    Mono,
}

/// On-demand font loader returning the raw TrueType/OpenType bytes of a single [`FontFaceSlot`].
pub type LoadFontFace = fn(FontFaceSlot) -> Cow<'static, [u8]>;

/// Raw TrueType/OpenType font bytes (or a lazy OS face loader) for crisp UI typography.
#[derive(Debug, Clone, Default)]
pub struct SystemFonts {
    pub regular: Vec<u8>,
    pub semibold: Vec<u8>,
    pub bold: Vec<u8>,
    pub italic: Vec<u8>,
    pub bold_italic: Vec<u8>,
    pub mono: Vec<u8>,
    /// Optional lazy loader invoked once per [`FontFaceSlot`] on first use so apps never retain
    /// duplicate raw `.ttf` buffers or parse unused rich-text faces at startup.
    pub load_face: Option<LoadFontFace>,
    /// Makes what draws the characters those have no drawing of, once one is met.
    pub fallback: Option<MakesFallback>,
}

pub type MakesFallback = fn() -> Option<Box<dyn GlyphFallback>>;

/// Pixel payload of a rasterized fallback glyph or color emoji cluster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FallbackPixels {
    /// Single-channel alpha coverage mask (`width * height` bytes, row-major top-down).
    Alpha(Vec<u8>),
    /// Premultiplied `0xAARRGGBB` (BGRA little-endian) color bitmap (`width * height` pixels).
    ColorBgraPremul(Vec<u32>),
}

/// One character or emoji cluster as the system draws it. In pixels, from where the line is written.
#[derive(Debug, Clone, PartialEq)]
pub struct FallbackGlyph {
    pub left: i32,
    /// Above the line, or below it.
    pub bottom: i32,
    pub width: usize,
    pub height: usize,
    pub advance: f32,
    /// Pixel payload, row by row from the top.
    pub pixels: FallbackPixels,
}

/// Draws characters and emoji clusters the interface's own fonts do not have, with whatever font
/// the system has.
pub trait GlyphFallback: Send {
    fn has(&self, ch: char) -> bool;
    fn glyph(&self, ch: char, bold: bool, px: f32) -> Option<FallbackGlyph>;

    /// Whether the fallback can draw `cluster` (a single character or multi-codepoint sequence).
    fn has_cluster(&self, cluster: &str) -> bool {
        let mut chars = cluster.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => self.has(ch),
            _ => false,
        }
    }

    /// Rasterizes `cluster` (a single character or multi-codepoint emoji sequence).
    ///
    /// `ink` is the foreground `(r, g, b)` used when a cluster renders monochrome glyphs (such as
    /// Windows country-flag letter pairs).
    fn cluster(
        &self,
        cluster: &str,
        bold: bool,
        px: f32,
        _ink: (u8, u8, u8),
    ) -> Option<FallbackGlyph> {
        let mut chars = cluster.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => self.glyph(ch, bold, px),
            _ => None,
        }
    }
}

/// OS abstraction for high-performance directory listing, file operations, clipboard, and previews.
pub trait FilesystemPort: Send + Sync {
    /// Lists all entries inside `dir`. When `show_hidden` is `false`, hidden/system files are omitted.
    fn list_dir(&self, dir: &Path, show_hidden: bool) -> Result<Vec<FsEntryRaw>, PortError>;

    /// Enumerates mounted drives / volumes with capacity and free space metadata.
    fn list_drives(&self) -> Result<Vec<DriveVolume>, PortError>;

    /// Returns available disk space in bytes for the volume containing `path`.
    fn disk_free_bytes(&self, path: &Path) -> Option<u64>;

    /// Resolves a well-known user folder path if it exists on the host OS.
    fn known_folder_path(&self, kind: KnownFolderKind) -> Option<PathBuf>;

    /// Returns recently accessed files (e.g. Windows Recent items), up to `limit`.
    fn list_recents(&self, limit: usize) -> Result<Vec<FsEntryRaw>, PortError>;

    /// Returns installed applications / shortcuts shown under the Applications sidebar item.
    fn list_applications(&self) -> Result<Vec<FsEntryRaw>, PortError>;

    /// Opens a file or launches an executable using the OS default handler.
    fn open_item(&self, path: &Path) -> Result<(), PortError>;

    /// Opens a terminal window rooted at `dir`.
    fn open_in_terminal(&self, dir: &Path) -> Result<(), PortError>;

    /// Reveals `path` inside the native OS file manager (e.g. Windows Explorer `/select`).
    fn reveal_in_os_explorer(&self, path: &Path) -> Result<(), PortError>;

    /// Opens the native OS properties / info dialog for `path`.
    fn show_properties(&self, path: &Path) -> Result<(), PortError>;

    /// Creates a new subdirectory under `parent` and returns its resulting path.
    fn create_folder(&self, parent: &Path, name: &str) -> Result<PathBuf, PortError>;

    /// Renames `from` to `new_name` within the same parent directory and returns the new path.
    fn rename_item(&self, from: &Path, new_name: &str) -> Result<PathBuf, PortError>;

    /// Copies `sources` into `dst_dir` (auto-renaming on collision).
    fn copy_items(&self, sources: &[PathBuf], dst_dir: &Path) -> Result<(), PortError>;

    /// Moves `sources` into `dst_dir`.
    fn move_items(&self, sources: &[PathBuf], dst_dir: &Path) -> Result<(), PortError>;

    /// Sends `paths` to the OS Recycle Bin / Trash.
    fn trash_items(&self, paths: &[PathBuf]) -> Result<(), PortError>;

    /// Permanently deletes `paths` without sending them to the Recycle Bin.
    fn delete_permanent(&self, paths: &[PathBuf]) -> Result<(), PortError>;

    /// Places file paths onto the OS clipboard for copy or cut (`is_cut`).
    fn clipboard_set_files(&self, paths: &[PathBuf], is_cut: bool) -> Result<(), PortError>;

    /// Reads file paths from the OS clipboard if present.
    fn clipboard_get_files(&self) -> Result<Option<ClipboardFiles>, PortError>;

    /// Decodes an image file into a premultiplied BGRA bitmap scaled to fit within `(max_w, max_h)`.
    fn load_image_preview(
        &self,
        path: &Path,
        max_w: u32,
        max_h: u32,
    ) -> Result<IconBitmap, PortError>;

    /// Loads a scaled image preview alongside the image's natural `(width, height)` in pixels.
    fn load_image_preview_with_size(
        &self,
        path: &Path,
        max_w: u32,
        max_h: u32,
    ) -> Result<(IconBitmap, u32, u32), PortError> {
        let bitmap = self.load_image_preview(path, max_w, max_h)?;
        let (w, h) = (bitmap.width, bitmap.height);
        Ok((bitmap, w, h))
    }

    /// Renders page 1 of a PDF file into a premultiplied BGRA bitmap scaled to fit `(max_w, max_h)`.
    fn load_pdf_preview(
        &self,
        path: &Path,
        max_w: u32,
        max_h: u32,
    ) -> Result<IconBitmap, PortError> {
        self.load_pdf_page_preview(path, 0, max_w, max_h)
            .map(|(bmp, _)| bmp)
    }

    /// Renders a specific 0-based `page_index` of a PDF file, returning `(bitmap, total_page_count)`.
    fn load_pdf_page_preview(
        &self,
        _path: &Path,
        _page_index: u32,
        _max_w: u32,
        _max_h: u32,
    ) -> Result<(IconBitmap, u32), PortError> {
        Err(PortError::Unsupported("load_pdf_page_preview"))
    }

    /// Loads a lightweight thumbnail for an image file, preferring the OS thumbnail cache when available.
    fn load_image_thumbnail(&self, path: &Path, max_side: u32) -> Result<IconBitmap, PortError> {
        self.load_image_preview(path, max_side, max_side)
    }

    /// The frame that tells best what a film is, scaled to fit `(max_w, max_h)`, and the film's own
    /// `(width, height)`.
    fn load_film_still(
        &self,
        _path: &Path,
        _max_w: u32,
        _max_h: u32,
    ) -> Result<(IconBitmap, u32, u32), PortError> {
        Err(PortError::Unsupported("load_film_still"))
    }

    /// Reads a UTF-8 (or lossy UTF-8) text preview bounded by `max_bytes` and `max_lines`.
    fn load_text_preview(
        &self,
        path: &Path,
        max_bytes: usize,
        max_lines: usize,
    ) -> Result<(Vec<String>, bool), PortError> {
        use std::io::Read;
        let file = std::fs::File::open(path).map_err(|e| PortError::OsError {
            op: "File::open",
            message: e.to_string(),
        })?;
        let mut buf = Vec::with_capacity(max_bytes.min(65_536));
        let mut handle = file.take((max_bytes as u64) + 1);
        handle
            .read_to_end(&mut buf)
            .map_err(|e| PortError::OsError {
                op: "File::read",
                message: e.to_string(),
            })?;
        let truncated_bytes = buf.len() > max_bytes;
        if truncated_bytes {
            buf.truncate(max_bytes);
        }
        // Reject obvious binary files containing NUL bytes in the sampled header.
        if buf.iter().take(4096).any(|&b| b == 0) {
            return Err(PortError::Unsupported("binary file"));
        }
        let text = String::from_utf8_lossy(&buf);
        let mut lines = Vec::with_capacity(max_lines.min(256));
        let mut truncated_lines = false;
        for line in text.lines() {
            if lines.len() >= max_lines {
                truncated_lines = true;
                break;
            }
            lines.push(line.replace('\t', "    "));
        }
        Ok((lines, truncated_bytes || truncated_lines))
    }
}

/// Resolves cached native OS file and extension icons for Finder rows and grids.
pub trait FileIconPort: Send {
    /// Extracts an OS icon associated with `extension` (e.g. `"pdf"`, `"rs"`).
    fn get_extension_icon(&mut self, extension: &str, desired_size: u32) -> Option<IconBitmap>;

    /// Extracts an OS icon directly from `path` (useful for `.exe`, `.ico`, `.lnk`).
    fn get_path_icon(&mut self, path: &Path, desired_size: u32) -> Option<IconBitmap>;
}

/// Loads host OS UI font bytes for the platform-agnostic TrueType text renderer.
pub trait FontSourcePort {
    /// Loads Regular and Semibold UI fonts needed for initial window paint.
    fn load_ui_fonts(&self) -> SystemFonts;

    /// Lazily loads the monospace font only when a Quick Look text preview is opened.
    fn load_mono_font(&self) -> Vec<u8> {
        Vec::new()
    }

    /// Lazily loads the bold UI font (used by rich-text editors such as Mako Notes).
    fn load_bold_font(&self) -> Vec<u8> {
        Vec::new()
    }

    /// Lazily loads the italic UI font (used by rich-text editors such as Mako Notes).
    fn load_italic_font(&self) -> Vec<u8> {
        Vec::new()
    }

    /// Lazily loads the bold-italic UI font (used by rich-text editors such as Mako Notes).
    fn load_bold_italic_font(&self) -> Vec<u8> {
        Vec::new()
    }
}
