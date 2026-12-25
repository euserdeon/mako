#![forbid(unsafe_code)]
//! Pure platform-agnostic domain model for Mako Finder.
//!
//! Contains file models, natural sorting, macOS English date/size formatters,
//! tag storage, tabs, navigation history, Miller columns, Quick Look, Drag & Drop,
//! Dark/Light visual themes, and persistent configuration.

pub mod config;
pub mod format;
pub mod group;
pub mod model;
pub mod picker;
pub mod search;
pub mod sort;
pub mod state;
pub mod tags;
pub mod theme;
pub mod undo;

pub use config::{FinderConfig, FolderSortPref, SavedSearch, TEXT_SIZES};
pub use format::{
    LocalDateTime, format_bytes_short, format_file_size, format_macos_date, format_status_bar,
    unix_secs_to_local_datetime,
};
pub use group::{FileGroup, GroupBy, Grouping};
pub use model::{
    FileEntry, FileKind, FinderLocation, SidebarIconKind, SidebarItem, SidebarSection, SortColumn,
    SortOrder, SpecialFolderGlyph, TRASH_NAME, ViewMode, is_in_the_trash,
    PictureFormat,
};
pub use picker::{
    PickerError, PickerFilter, PickerMode, PickerRequest, PickerResult, PickerRule, PickerState,
    is_valid_windows_filename,
};
pub use search::{SearchFilter, SearchKind, SearchTerms, name_has};
pub use sort::{compare_natural, sort_entries};
pub use state::{
    DragState, DriveConnectionState, DropTarget, FinderModel, FinderTab, FolderMeasure, GoToFolderState,
    MillerColumn, PathSegment, QuickLookContent, QuickLookState, RenameState, SelectionState,
    expand_folder_input, path_breadcrumbs,
};
pub use tags::{TagColor, TagStore};
pub use theme::{FinderTheme, FinderThemeMode};
pub use undo::{
    BatchRenameField, BatchRenameMode, BatchRenamePlan, BatchRenamePosition, BatchRenameState,
    MAX_UNDO_HISTORY, UndoAction, UndoStack, compute_duplicate_name, split_stem_ext,
};
