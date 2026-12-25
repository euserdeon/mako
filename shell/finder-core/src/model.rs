//! Core Finder data types: entries, file kinds, locations, sidebar items, and view modes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shell_core::i18n::{fill, finder_strings};
use shell_ports::{DiskKind, DriveVolume, FsEntryRaw, KnownFolderKind};

use crate::search::SearchFilter;
use crate::tags::TagColor;

/// Active view presentation mode in Finder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    Icons,
    #[default]
    List,
    Columns,
    /// One file, large, over a row with all of them.
    Gallery,
}

impl ViewMode {
    /// In the order of the menu.
    pub const ALL: [Self; 4] = [Self::Icons, Self::List, Self::Columns, Self::Gallery];
}

/// Sortable columns in List View and ordering menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortColumn {
    #[default]
    Name,
    Size,
    Kind,
    Modified,
    #[serde(rename = "date_added")]
    DateAdded,
    /// When it was last opened.
    LastOpened,
    Tags,
}

impl SortColumn {
    /// In the order of the menu.
    pub const ALL: [Self; 7] = [
        Self::Name,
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
            Self::Name => t.name,
            Self::Size => t.size,
            Self::Kind => t.kind,
            Self::Modified => t.date_modified,
            Self::DateAdded => t.date_added,
            Self::LastOpened => t.last_opened,
            Self::Tags => t.tags_column,
        }
    }

    pub const fn is_date(self) -> bool {
        matches!(self, Self::Modified | Self::DateAdded | Self::LastOpened)
    }
}

/// Sort direction for the active `SortColumn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

impl SortOrder {
    #[inline]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

/// Semantic file category used for Kind labels, fallback icons, and Quick Look routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    Folder,
    Drive(DiskKind),
    Image,
    Document,
    Pdf,
    Audio,
    Video,
    Code,
    Archive,
    Application,
    Shortcut,
    Text,
    Unknown,
}

/// A kind of file a picture can be made into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureFormat {
    Jpeg,
    Png,
}

impl PictureFormat {
    pub const ALL: [Self; 2] = [Self::Jpeg, Self::Png];

    /// With its dot.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => ".jpg",
            Self::Png => ".png",
        }
    }
}

impl FileKind {
    /// Whether it is a whole disk, of any kind.
    pub fn is_drive(self) -> bool {
        matches!(self, Self::Drive(_))
    }

    /// Classifies an entry by directory flag and lowercase extension.
    pub fn from_extension(is_dir: bool, ext: &str) -> Self {
        if is_dir {
            return Self::Folder;
        }
        match ext {
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff" | "svg"
            | "avif" | "heic" => Self::Image,
            "pdf" => Self::Pdf,
            "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "csv" | "ppt" | "pptx" => {
                Self::Document
            }
            "mp3" | "wav" | "flac" | "ogg" | "aac" | "m4a" | "wma" | "opus" => Self::Audio,
            _ if Self::is_previewable_film(ext) => Self::Video,
            "rs" | "toml" | "json" | "yaml" | "yml" | "ts" | "tsx" | "js" | "jsx" | "py" | "c"
            | "h" | "cpp" | "hpp" | "cs" | "go" | "java" | "kt" | "swift" | "html" | "css"
            | "scss" | "xml" | "sql" | "sh" | "ps1" | "bat" | "cmd" | "lua" | "zig" => Self::Code,
            "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "zst" | "iso" | "img" | "dmg"
            | "vhd" | "vhdx" => Self::Archive,
            "exe" | "msi" | "appx" | "msix" | "com" => Self::Application,
            "lnk" | "url" => Self::Shortcut,
            "txt" | "md" | "markdown" | "log" | "ini" | "cfg" | "conf" | "env" | "gitignore"
            | "lock" => Self::Text,
            _ => Self::Unknown,
        }
    }

    /// Returns `true` if Finder can decode this entry as a raster image preview/thumbnail.
    #[inline]
    pub fn is_previewable_image(ext: &str) -> bool {
        matches!(
            ext,
            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "ico" | "tif" | "tiff"
        )
    }

    /// Returns `true` if Finder can render page 1 of this entry as a PDF preview/thumbnail.
    #[inline]
    pub fn is_previewable_pdf(ext: &str) -> bool {
        ext.eq_ignore_ascii_case("pdf")
    }

    /// Whether a file with this extension is a film, whose picture is one of its frames.
    #[inline]
    pub fn is_previewable_film(ext: &str) -> bool {
        matches!(
            ext,
            "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp"
        )
    }

    /// Returns `true` if Quick Look can display this entry as UTF-8 text/code.
    #[inline]
    pub fn is_previewable_text(self, ext: &str) -> bool {
        matches!(self, Self::Code | Self::Text)
            || matches!(ext, "svg" | "csv" | "dockerfile" | "makefile" | "license")
    }

    /// macOS Finder "Kind" column label, in the language this process speaks.
    pub fn display_label(self, ext: &str) -> String {
        let t = finder_strings();
        // A format's own name goes into the sentence as its language wants it.
        let of = |text: &str, format: &str| fill(text, &[&format]);
        let plain = match self {
            Self::Folder => t.folder,
            Self::Drive(_) => t.volume,
            Self::Pdf => t.pdf_document,
            Self::Shortcut => t.alias,
            Self::Application => t.application,
            Self::Image => match ext {
                "png" => return of(t.image_of, "PNG"),
                "jpg" | "jpeg" => return of(t.image_of, "JPEG"),
                "webp" => return of(t.image_of, "WebP"),
                "gif" => return of(t.image_of, "GIF"),
                "svg" => return of(t.image_of, "SVG"),
                "bmp" => return of(t.image_of, "BMP"),
                "ico" => t.icon_image,
                _ => t.image,
            },
            Self::Audio => match ext {
                "mp3" => return of(t.audio_of, "MP3"),
                "wav" => return of(t.audio_of, "WAV"),
                "flac" => return of(t.audio_of, "FLAC"),
                _ => t.audio,
            },
            Self::Video => match ext {
                "mp4" => return of(t.movie_of, "MPEG-4"),
                "mov" => return of(t.movie_of, "QuickTime"),
                "mkv" => return of(t.video_of, "MKV"),
                "webm" => return of(t.video_of, "WebM"),
                _ => t.video,
            },
            Self::Code => match ext {
                "rs" => return of(t.source_of, "Rust"),
                "toml" => return of(t.document_of, "TOML"),
                "json" => return of(t.document_of, "JSON"),
                "ts" | "tsx" => return of(t.source_of, "TypeScript"),
                "js" | "jsx" => return of(t.source_of, "JavaScript"),
                "py" => return of(t.script_of, "Python"),
                "c" | "h" => return of(t.source_of, "C"),
                "cpp" | "hpp" => return of(t.source_of, "C++"),
                "html" => return of(t.document_of, "HTML"),
                "css" | "scss" => t.stylesheet,
                "ps1" => return of(t.script_of, "PowerShell"),
                "sh" => return of(t.script_of, "Shell"),
                _ => t.source_code,
            },
            Self::Archive => match ext {
                "zip" => return of(t.archive_of, "ZIP"),
                "7z" => return of(t.archive_of, "7-Zip"),
                "rar" => return of(t.archive_of, "RAR"),
                "tar" | "gz" | "xz" | "zst" => t.compressed_archive,
                "iso" => t.disk_image,
                _ => t.archive,
            },
            Self::Document => match ext {
                "doc" | "docx" => return of(t.document_of, "Word"),
                "xls" | "xlsx" => t.spreadsheet,
                "csv" => return of(t.document_of, "CSV"),
                "ppt" | "pptx" => t.presentation,
                _ => t.document,
            },
            Self::Text => match ext {
                "md" | "markdown" => return of(t.document_of, "Markdown"),
                "log" => t.log_file,
                _ => t.plain_text,
            },
            Self::Unknown if ext.is_empty() => t.document,
            Self::Unknown => return of(t.file_of, &ext.to_ascii_uppercase()),
        };
        plain.to_string()
    }
}

/// Optional embossed icon glyph drawn onto macOS blue folders for recognized system directories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpecialFolderGlyph {
    Generic,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    OneDrive,
    Applications,
    Home,
}

impl SpecialFolderGlyph {
    /// Recognizes standard Windows/macOS folder names for embossed macOS blue folder styling.
    pub fn from_folder_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "desktop" => Self::Desktop,
            "documents" => Self::Documents,
            "downloads" => Self::Downloads,
            "pictures" | "images" => Self::Pictures,
            "music" => Self::Music,
            "videos" | "movies" => Self::Videos,
            "onedrive" => Self::OneDrive,
            "applications" | "program files" | "program files (x86)" => Self::Applications,
            _ => Self::Generic,
        }
    }
}

/// Normalized Finder entry displayed in List, Icon, or Miller Column views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_symlink: bool,
    pub size_bytes: u64,
    pub modified_unix_secs: i64,
    pub created_unix_secs: i64,
    /// When it was last opened; 0 when nobody knows.
    pub accessed_unix_secs: i64,
    pub extension: String,
    pub kind: FileKind,
    pub kind_label: String,
    pub folder_glyph: SpecialFolderGlyph,
    pub tags: Vec<TagColor>,
    /// Populated only for `ThisPc` virtual drive entries.
    pub drive_total_bytes: Option<u64>,
    pub drive_free_bytes: Option<u64>,
}

impl FileEntry {
    /// When it came to its folder: as Windows has it, when it was created there.
    pub fn added_unix_secs(&self) -> i64 {
        if self.created_unix_secs > 0 { self.created_unix_secs } else { self.modified_unix_secs }
    }

    pub fn from_raw(raw: FsEntryRaw, tags: Vec<TagColor>) -> Self {
        let ext = raw.extension.to_ascii_lowercase();
        let kind = FileKind::from_extension(raw.is_dir, &ext);
        let kind_label = kind.display_label(&ext);
        let folder_glyph = if raw.is_dir {
            SpecialFolderGlyph::from_folder_name(&raw.name)
        } else {
            SpecialFolderGlyph::Generic
        };
        Self {
            name: raw.name,
            path: raw.path,
            is_dir: raw.is_dir,
            is_hidden: raw.is_hidden,
            is_symlink: raw.is_symlink,
            size_bytes: raw.size_bytes,
            modified_unix_secs: raw.modified_unix_secs,
            created_unix_secs: raw.created_unix_secs,
            accessed_unix_secs: raw.accessed_unix_secs,
            extension: ext,
            kind,
            kind_label,
            folder_glyph,
            tags,
            drive_total_bytes: None,
            drive_free_bytes: None,
        }
    }

    pub fn from_drive(vol: &DriveVolume) -> Self {
        Self {
            name: vol.display_name.clone(),
            path: vol.root_path.clone(),
            is_dir: true,
            is_hidden: false,
            is_symlink: false,
            size_bytes: vol.total_bytes,
            modified_unix_secs: 0,
            created_unix_secs: 0,
            accessed_unix_secs: 0,
            extension: String::new(),
            kind: FileKind::Drive(vol.kind),
            kind_label: match vol.kind {
                DiskKind::Hard => finder_strings().local_volume,
                DiskKind::External => finder_strings().removable_volume,
                DiskKind::Optical => finder_strings().optical_volume,
                DiskKind::Server => finder_strings().network_volume,
            }
            .to_string(),
            folder_glyph: SpecialFolderGlyph::Generic,
            tags: Vec::new(),
            // A server that was not asked, or a disk that cannot be read, has none to tell.
            drive_total_bytes: (vol.total_bytes > 0).then_some(vol.total_bytes),
            drive_free_bytes: (vol.total_bytes > 0).then_some(vol.free_bytes),
        }
    }

    /// Cache key for live per-file thumbnails (images, PDFs & films), or `None` for non-previewable items.
    /// A file that changed gets another, so that its old picture is not shown for it.
    pub fn thumbnail_cache_key(&self) -> Option<String> {
        if self.is_dir {
            return None;
        }
        if FileKind::is_previewable_image(&self.extension)
            || FileKind::is_previewable_pdf(&self.extension)
            || FileKind::is_previewable_film(&self.extension)
        {
            Some(format!(
                "thumb:{}:{}",
                self.modified_unix_secs,
                self.path.to_string_lossy().to_ascii_lowercase()
            ))
        } else {
            None
        }
    }

    /// Cache key for OS icon lookups: per-path for `.exe`/`.ico`/`.lnk`, per-extension otherwise.
    pub fn icon_cache_key(&self) -> String {
        if self.is_dir {
            format!("dir:{:?}", self.folder_glyph)
        } else if matches!(self.extension.as_str(), "exe" | "ico" | "lnk") {
            format!("path:{}", self.path.to_string_lossy().to_ascii_lowercase())
        } else if !self.extension.is_empty() {
            format!("ext:{}", self.extension)
        } else {
            "ext:_none".to_string()
        }
    }
}

/// Logical destination navigated to by a `FinderTab`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FinderLocation {
    Directory(PathBuf),
    Recents,
    Applications,
    ThisPc,
    Tag(TagColor),
    /// The Recycle Bin, of all disks.
    Trash,
    /// The files in `root`, or in all the disks when it is empty.
    Search { root: PathBuf, query: String, filter: SearchFilter },
}

/// What the Recycle Bin is called to Windows, which is how others name it to the Finder.
pub const TRASH_NAME: &str = "shell:RecycleBinFolder";

/// Whether a file is in the Recycle Bin. There it has a name of Windows' own, and nothing is done to
/// it but to look at it, put it back or delete it.
pub fn is_in_the_trash(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str().eq_ignore_ascii_case("$Recycle.Bin"))
}

impl FinderLocation {
    /// The place somebody else asks for by its path.
    pub fn of_path(path: PathBuf) -> Self {
        if path.as_os_str().eq_ignore_ascii_case(TRASH_NAME) { Self::Trash } else { Self::Directory(path) }
    }

    /// Human-readable toolbar/tab title for this location.
    pub fn title(&self) -> String {
        match self {
            Self::Directory(path) => directory_display_title(path),
            Self::Recents => finder_strings().recents.to_string(),
            Self::Applications => finder_strings().applications.to_string(),
            Self::ThisPc => finder_strings().this_pc.to_string(),
            Self::Tag(color) => color.label().to_string(),
            Self::Trash => finder_strings().recycle_bin.to_string(),
            Self::Search { query, .. } => fill(finder_strings().search_title, &[query]),
        }
    }

    /// Returns the underlying filesystem directory path if this location represents one.
    pub fn as_dir_path(&self) -> Option<&Path> {
        match self {
            Self::Directory(p) => Some(p.as_path()),
            _ => None,
        }
    }

    /// Returns `true` if mutations like Paste or New Folder can target this location directly.
    pub fn is_writable_directory(&self) -> bool {
        matches!(self, Self::Directory(_))
    }
}

/// Derives a clean Finder title for a filesystem path (e.g. `C:\Users\Deon` -> `"Deon"`, `C:\` -> `"Local Disk (C:)"`).
pub fn directory_display_title(path: &Path) -> String {
    if let Some(name) = path.file_name().and_then(|n| n.to_str())
        && !name.is_empty()
    {
        return name.to_string();
    }
    let s = path.to_string_lossy();
    let trimmed = s.trim_end_matches(['\\', '/']);
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return fill(finder_strings().drive_title, &[&trimmed]);
    }
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Vector icon type shown next to each sidebar row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SidebarIconKind {
    Recents,
    Applications,
    Desktop,
    Documents,
    /// A folder the user keeps in Favorites.
    Folder,
    /// A search kept in Favorites.
    SmartFolder,
    Downloads,
    Pictures,
    Music,
    Videos,
    Home,
    OneDrive,
    ThisPc,
    Drive,
    ExternalDrive,
    OpticalDrive,
    Server,
    Trash,
    /// The button that ejects a disk.
    Eject,
    TagDot(TagColor),
}

impl SidebarIconKind {
    /// Whether a row with this icon has the button that ejects a disk.
    pub const fn has_eject(self) -> bool {
        matches!(self, Self::ExternalDrive | Self::OpticalDrive | Self::Server)
    }
}

impl From<DiskKind> for SidebarIconKind {
    fn from(kind: DiskKind) -> Self {
        match kind {
            DiskKind::Hard => Self::Drive,
            DiskKind::External => Self::ExternalDrive,
            DiskKind::Optical => Self::OpticalDrive,
            DiskKind::Server => Self::Server,
        }
    }
}

impl From<KnownFolderKind> for SidebarIconKind {
    fn from(kind: KnownFolderKind) -> Self {
        match kind {
            KnownFolderKind::Recents => Self::Recents,
            KnownFolderKind::Applications => Self::Applications,
            KnownFolderKind::Desktop => Self::Desktop,
            KnownFolderKind::Documents => Self::Documents,
            KnownFolderKind::Downloads => Self::Downloads,
            KnownFolderKind::Pictures => Self::Pictures,
            KnownFolderKind::Music => Self::Music,
            KnownFolderKind::Videos => Self::Videos,
            KnownFolderKind::Home => Self::Home,
            KnownFolderKind::OneDrive => Self::OneDrive,
            KnownFolderKind::ThisPc => Self::ThisPc,
        }
    }
}

/// Sidebar entry belonging to Favorites, OneDrive, Locations, or Tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarItem {
    pub id: String,
    pub label: String,
    pub icon: SidebarIconKind,
    pub location: FinderLocation,
}

/// Collapsible/grouped section rendered in the floating sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarSection {
    /// What it is called in the settings, whatever the language.
    pub key: &'static str,
    pub title: String,
    pub items: Vec<SidebarItem>,
}
