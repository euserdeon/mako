//! Platform-agnostic interaction state machine for Mako Finder.
//!
//! Converts raw pointer and keyboard inputs into state updates, dirty-region hints,
//! and asynchronous OS side effects (`FinderEffect`) without touching Win32/Wayland.

mod commands;

use std::path::PathBuf;
use std::time::Instant;

use finder_core::{
    PictureFormat,
    BatchRenameField, BatchRenameState, DragState, DriveConnectionState, DropTarget, FileEntry,
    FinderLocation, FinderModel, GoToFolderState, PickerMode, QuickLookContent, QuickLookState,
    RenameState, SavedSearch, SearchFilter, TagColor, UndoAction, ViewMode, is_in_the_trash,
    path_breadcrumbs,
};
use shell_ports::{DiskKind, DiskState};
use mako_chrome::{
    ChromeAction, ChromeAnimation, ChromeHitTarget, WindowCapabilities, WindowChromeState,
};
use mako_ui::widgets::scrollbar::overlay_scrollbar_offset_at;
use mako_ui::widgets::segmented::PillGlide;
use mako_ui::widgets::sidebar::{SidebarMotion, SidebarPhysics, SidebarRows};
use mako_ui::widgets::state::{
    Key as UiKey, Modifiers as UiModifiers,
};
use mako_ui::widgets::text_field::{Clipboard, FieldEvent, TextField};
use mako_ui::geom::inflate;
use shell_core::i18n::{fill, finder_strings};
use shell_ui::RectF;

use crate::hit_test::{FinderHitTarget, InspectorActionKind, hit_test};
use crate::layout::{FinderLayout, ListRowLayout, StripDeed};
use crate::repaint::{FilesRepaint, overlap};
use crate::scroll::SmoothScroller;

pub use commands::{FinderCommand, MenuFacts, Place, Spacing};

/// Dirty-region bitmask guiding partial CPU repaints and partial `BitBlt` presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirtyRegion(u8);

impl DirtyRegion {
    pub const NONE: Self = Self(0);
    pub const SIDEBAR: Self = Self(1 << 0);
    pub const TOOLBAR: Self = Self(1 << 1);
    pub const CONTENT: Self = Self(1 << 2);
    pub const STATUS: Self = Self(1 << 3);
    pub const TRAFFIC_LIGHTS: Self = Self(1 << 4);
    pub const PATH_BAR: Self = Self(1 << 5);
    /// The film that Quick Look plays is at another frame.
    pub const FILM: Self = Self(1 << 6);
    pub const FULL: Self = Self(0x7F);

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    #[inline]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// A film to play, and where its picture is.
#[derive(Debug, Clone, Copy)]
pub struct FilmPlace<'a> {
    pub entry: &'a FileEntry,
    pub rect: RectF,
    /// It fills `rect` as it is, rather than be the picture of a file.
    pub is_large: bool,
}

/// Modifier key state attached to pointer and keyboard events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Mouse button identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// Platform-neutral virtual key codes used by `FinderController`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Escape,
    Backspace,
    Delete,
    Space,
    Tab,
    F2,
    F5,
    BrowserBack,
    BrowserForward,
    Char(char),
}

/// Desired mouse cursor shape reported back to the OS window adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Arrow,
    ResizeEw,
    Text,
}

/// Input events fed into `FinderController::handle_input`.
#[derive(Debug, Clone, Copy)]
pub enum UiInput {
    PointerMove {
        x: f32,
        y: f32,
        mods: Modifiers,
    },
    PointerLeave,
    CaptureLost,
    PointerDown {
        x: f32,
        y: f32,
        button: MouseButton,
        mods: Modifiers,
    },
    PointerUp {
        x: f32,
        y: f32,
        button: MouseButton,
        mods: Modifiers,
    },
    DoubleClick {
        x: f32,
        y: f32,
        mods: Modifiers,
    },
    Wheel {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        mods: Modifiers,
    },
    KeyDown {
        key: KeyCode,
        mods: Modifiers,
    },
    CharInput(char),
    FocusChanged(bool),
    Resized {
        width: f32,
        height: f32,
        dpi_scale: f32,
    },
}

/// Context menu variant requested by right-clicking or clicking toolbar action pills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextMenuKind {
    Item {
        paths: Vec<PathBuf>,
        is_single_dir: bool,
        active_tags: Vec<TagColor>,
    },
    Background {
        dir: Option<PathBuf>,
    },
    ToolbarTags {
        paths: Vec<PathBuf>,
        active_tags: Vec<TagColor>,
    },
    /// The toolbar's "…": for the files that are chosen or, where none is, for the folder on show.
    ToolbarMore {
        paths: Vec<PathBuf>,
        is_single_dir: bool,
        is_the_folder_on_show: bool,
    },
    PathBarSegment {
        dir: PathBuf,
    },
    SidebarFavorite {
        path: PathBuf,
    },
    /// One of the searches kept in the sidebar.
    SavedSearch {
        at: u8,
    },
    /// The Recycle Bin in the sidebar.
    SidebarTrash,
    /// What the files of a search are.
    SearchFilter,
    /// The kinds of file a picker lets one choose from.
    PickerFilters,
}

/// Asynchronous OS/worker effects emitted by `FinderController`.
#[derive(Debug, Clone, PartialEq)]
pub enum FinderEffect {
    LoadLocation {
        tab_id: u64,
        location: FinderLocation,
    },
    LoadMillerColumn {
        tab_id: u64,
        col_idx: usize,
        dir: PathBuf,
    },
    OpenPath(PathBuf),
    CreateFolder {
        parent: PathBuf,
    },
    /// A new folder with these files in it.
    CreateFolderWith {
        parent: PathBuf,
        paths: Vec<PathBuf>,
    },
    /// Another window, at this folder or at the user's own.
    OpenNewWindow(Option<PathBuf>),
    OpenWith {
        paths: Vec<PathBuf>,
        program: String,
    },
    OpenWithOther(PathBuf),
    Print(Vec<PathBuf>),
    Compress(Vec<PathBuf>),
    Extract(PathBuf),
    MakeAliases(Vec<PathBuf>),
    /// Turns pictures a quarter, where they are.
    TurnPictures { paths: Vec<PathBuf>, right: bool },
    /// Puts pictures in a PDF next to the first.
    MakePdf(Vec<PathBuf>),
    /// Makes files of another kind of pictures, next to them.
    ConvertPictures { paths: Vec<PathBuf>, to: PictureFormat },
    /// Puts a folder in the Dock.
    AddToDock(PathBuf),
    /// Opens the list of what was copied, which the Dock has.
    ShowClipboard,
    ShowOriginal(PathBuf),
    Eject(PathBuf),
    /// Has Windows ask for the password of a locked disk, and goes there once it is open.
    UnlockDisk(PathBuf),
    /// Opens Windows' own window to erase a disk.
    EraseDisk(PathBuf),
    RenameDisk { root: PathBuf, name: String },
    /// Does what the menu or a key asks, once the program has said what it knows of it.
    Run(FinderCommand),
    RenamePath {
        from: PathBuf,
        new_name: String,
    },
    BatchRename {
        pairs: Vec<(PathBuf, String)>,
    },
    DuplicateItems {
        sources: Vec<PathBuf>,
    },
    PerformUndo(UndoAction),
    PerformRedo(UndoAction),
    CopyToClipboard(Vec<PathBuf>),
    CutToClipboard(Vec<PathBuf>),
    PasteFromClipboard {
        dst_dir: PathBuf,
    },
    /// Moves the files of the clipboard here, copied or cut.
    MoveFromClipboard {
        dst_dir: PathBuf,
    },
    CopyItems {
        sources: Vec<PathBuf>,
        dst_dir: PathBuf,
    },
    MoveItems {
        sources: Vec<PathBuf>,
        dst_dir: PathBuf,
    },
    TrashItems(Vec<PathBuf>),
    /// Deletes files for good, once the user says so.
    DeletePermanent(Vec<PathBuf>),
    /// Takes files out of the Recycle Bin: to where they were, or into a folder.
    PutBack { files: Vec<PathBuf>, into: Option<PathBuf> },
    /// Deletes everything in the Recycle Bin for good, once the user says so.
    EmptyTrash,
    LoadQuickLook(FileEntry),
    /// *Quick Look* of the folder on show, which is not among the files it has.
    QuickLookFolder(PathBuf),
    LoadQuickLookPdfPage {
        path: PathBuf,
        page_index: u32,
    },
    QueryPathCompletions {
        input: String,
    },
    SubmitGoToFolder {
        input: String,
    },
    CopyTextToClipboard {
        text: String,
        notice: String,
    },
    /// Writes plain text to the system clipboard without touching the Finder status bar.
    SetClipboardText(String),
    /// Reads the system clipboard and pastes its first line into the active text field.
    PasteClipboardText,
    ShowContextMenu {
        kind: ContextMenuKind,
        window_x: f32,
        window_y: f32,
    },
    OpenInTerminal(PathBuf),
    RevealInExplorer(PathBuf),
    /// A window with what is known of each of them, or one for all.
    GetInfo { paths: Vec<PathBuf>, together: bool },
    StartExternalDrag {
        paths: Vec<PathBuf>,
        copy_mode: bool,
    },
    MinimizeWindow,
    ToggleMaximizeWindow,
    CloseWindow,
    /// User confirmed a file or folder path in modal Picker mode.
    /// What was chosen: one path, or more when who asked takes several files.
    PickerConfirm(Vec<PathBuf>),
    /// User cancelled modal Picker mode.
    PickerCancel,
    SaveConfig,
    SaveTags,
}

#[derive(Debug, Clone, Copy)]
enum ResizeDrag {
    Sidebar { start_x: f32, start_width: f32 },
    ListColumn { col_idx: usize, start_x: f32, start_width: f32 },
    MillerColumn { start_x: f32, start_width: f32 },
    Scrollbar { grab_offset_y: f32 },
    MillerScrollbar { col_idx: usize, grab_offset_y: f32 },
    IconSize,
}

/// How long a file is held over a folder before it opens.
const SPRING_DELAY: f32 = 0.5;
/// How long after a click on a name it can be written in: a second click would open the file.
const RENAME_DELAY: f32 = 0.5;

/// What happens when nothing else does for a while.
#[derive(Debug, Clone, PartialEq)]
enum Later {
    Rename(PathBuf),
    Open(DropTarget),
}

#[derive(Debug, Clone)]
struct Wait {
    then: Later,
    left: f32,
}

#[derive(Debug, Clone, Copy)]
struct MarqueeDrag {
    origin: (f32, f32),
    current: (f32, f32),
}

/// Result of routing a key press through a `mako-ui` [`TextField`].
enum FieldKeyOutcome {
    Ignored,
    Kept,
    Moved,
    Edited,
    Copy(String),
    Paste,
}

impl From<FieldEvent> for FieldKeyOutcome {
    fn from(event: FieldEvent) -> Self {
        match event {
            FieldEvent::Ignored => Self::Ignored,
            FieldEvent::Kept => Self::Kept,
            FieldEvent::Moved => Self::Moved,
            FieldEvent::Edited => Self::Edited,
        }
    }
}

#[derive(Default)]
struct CaptureClipboard {
    copied: Option<String>,
}

impl Clipboard for CaptureClipboard {
    fn text(&mut self) -> Option<String> {
        None
    }

    fn set_text(&mut self, text: &str) {
        self.copied = Some(text.to_string());
    }
}

fn route_field_key(field: &mut TextField, key: KeyCode, mods: Modifiers) -> FieldKeyOutcome {
    let ui_mods = UiModifiers {
        ctrl: mods.ctrl,
        shift: mods.shift,
        alt: mods.alt,
    };
    let ui_key = match key {
        KeyCode::Left => UiKey::Left,
        KeyCode::Right => UiKey::Right,
        KeyCode::Home => UiKey::Home,
        KeyCode::End => UiKey::End,
        KeyCode::Backspace => UiKey::Backspace,
        KeyCode::Delete => UiKey::Delete,
        KeyCode::Char('a') | KeyCode::Char('A') if mods.ctrl => UiKey::A,
        KeyCode::Char('c') | KeyCode::Char('C') if mods.ctrl => UiKey::C,
        KeyCode::Char('x') | KeyCode::Char('X') if mods.ctrl => UiKey::X,
        KeyCode::Char('v') | KeyCode::Char('V') if mods.ctrl => return FieldKeyOutcome::Paste,
        _ => return FieldKeyOutcome::Ignored,
    };
    let mut clipboard = CaptureClipboard::default();
    let event = field.key(ui_key, ui_mods, &mut clipboard);
    if let Some(copied) = clipboard.copied {
        return FieldKeyOutcome::Copy(copied);
    }
    event.into()
}

fn is_release_activated(hit: FinderHitTarget) -> bool {
    matches!(
        hit,
        FinderHitTarget::BatchRenameScrim
            | FinderHitTarget::BatchRenameCancel
            | FinderHitTarget::BatchRenameConfirm
            | FinderHitTarget::BatchRenameMode(_)
            | FinderHitTarget::BatchRenamePosition(_)
            | FinderHitTarget::PathBarSegment(_)
            | FinderHitTarget::SidebarItem { .. }
            | FinderHitTarget::SidebarEject { .. }
            | FinderHitTarget::SidebarSection(_)
            | FinderHitTarget::GoToFolderScrim
            | FinderHitTarget::GoToFolderGoButton
            | FinderHitTarget::GoToFolderSuggestion(_)
            | FinderHitTarget::QuickLookClose
            | FinderHitTarget::QuickLookScrim
            | FinderHitTarget::QuickLookOpen
            | FinderHitTarget::QuickLookCopyPath
            | FinderHitTarget::QuickLookPrevPage
            | FinderHitTarget::QuickLookNextPage
            | FinderHitTarget::InspectorTagDot(_)
            | FinderHitTarget::InspectorAction(_)
            | FinderHitTarget::ToolbarBack
            | FinderHitTarget::ToolbarForward
            | FinderHitTarget::ToolbarViewIcons
            | FinderHitTarget::ToolbarViewList
            | FinderHitTarget::ToolbarViewColumns
            | FinderHitTarget::ToolbarViewGallery
            | FinderHitTarget::ToolbarActionShare
            | FinderHitTarget::ToolbarActionTag
            | FinderHitTarget::ToolbarActionMore
            | FinderHitTarget::ToolbarSearch
            | FinderHitTarget::ToolbarSearchClear
            | FinderHitTarget::TabItem(_)
            | FinderHitTarget::TabClose(_)
            | FinderHitTarget::StripButton(_)
            | FinderHitTarget::NewTabButton
            | FinderHitTarget::PickerNewFolder
            | FinderHitTarget::PickerFilter
            | FinderHitTarget::PickerCancel
            | FinderHitTarget::PickerConfirm
            | FinderHitTarget::ListColumnHeader(_)
            | FinderHitTarget::StatusActionButton
    )
}

/// Adapter exposing Finder's sidebar rows to `mako_ui::widgets::sidebar::SidebarPhysics`.
struct FinderSidebarRows<'a> {
    layout: &'a FinderLayout,
    active: Option<(usize, usize)>,
}

impl SidebarRows<Option<(usize, usize)>> for FinderSidebarRows<'_> {
    fn current(&self) -> Option<(usize, usize)> {
        self.active
    }

    fn row_center(&self, page: Option<(usize, usize)>) -> Option<f32> {
        let (sec_idx, item_idx) = page?;
        self.layout
            .sidebar_sections
            .iter()
            .find(|s| s.section_idx == sec_idx)
            .and_then(|s| s.items.iter().find(|it| it.item_idx == item_idx))
            .map(|it| it.rect.center_y())
    }
}

/// Complete Finder UI controller combining `FinderModel`, `FinderLayout`, smooth scrollers,
/// hover states, drag/resize gestures, and dirty-region invalidation.
/// Keyboard focus target inside the Finder window (Tab order across toolbar, sidebar, and content).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FinderFocus {
    #[default]
    Content,
    ToolbarBack,
    ToolbarForward,
    ToolbarViewIcons,
    ToolbarViewList,
    ToolbarViewColumns,
    ToolbarViewGallery,
    ToolbarActionShare,
    ToolbarActionTag,
    ToolbarActionMore,
    ToolbarSearch,
    Sidebar,
}

impl FinderFocus {
    const ORDER: [Self; 12] = [
        Self::Content,
        Self::ToolbarBack,
        Self::ToolbarForward,
        Self::ToolbarViewIcons,
        Self::ToolbarViewList,
        Self::ToolbarViewColumns,
        Self::ToolbarViewGallery,
        Self::ToolbarActionShare,
        Self::ToolbarActionTag,
        Self::ToolbarActionMore,
        Self::ToolbarSearch,
        Self::Sidebar,
    ];
}

pub struct FinderController {
    pub model: FinderModel,
    pub layout: FinderLayout,
    pub sidebar_scroll: SmoothScroller,
    pub content_scroll: SmoothScroller,
    pub miller_scroll_x: SmoothScroller,
    pub hovered: FinderHitTarget,
    pub pressed: FinderHitTarget,
    pub focus: FinderFocus,
    /// Flat index into visible sidebar items while `focus == FinderFocus::Sidebar`.
    pub sidebar_focus_idx: usize,
    pub sidebar_physics: SidebarPhysics<Option<(usize, usize)>>,
    pub view_glide: PillGlide<ViewMode>,
    pub chrome: WindowChromeState,
    pub chrome_anim: ChromeAnimation,
    pub cursor_shape: CursorShape,
    pub marquee_rect: Option<RectF>,
    /// Smooth continuous animation phase (radians) for loading/connecting spinners.
    pub spinner_phase: f32,
    reduced_motion: bool,
    resize_drag: Option<ResizeDrag>,
    marquee_drag: Option<MarqueeDrag>,
    pending_scroll_restore: Option<f32>,
    pending_selection_restore: Option<Vec<PathBuf>>,
    viewport_width: f32,
    viewport_height: f32,
    dpi_scale: f32,
    dirty: DirtyRegion,
    /// What of the files has to be drawn again, when `dirty` has `CONTENT`.
    files_repaint: FilesRepaint,
    taken_repaint: FilesRepaint,
    perf_trace: bool,
    layout_samples_us: Vec<u64>,
    typeahead_buf: String,
    typeahead_last: Option<Instant>,
    wait: Option<Wait>,
    /// The chosen file whose name the button went down on.
    pressed_name: Option<PathBuf>,
    /// When the window came to the front: the click that brings it there renames nothing.
    in_front_since: Option<Instant>,
}

impl FinderController {
    pub fn new(model: FinderModel, width: f32, height: f32, dpi_scale: f32) -> Self {
        let initial_reduced = model.appearance.reduce_motion;
        let layout = FinderLayout::compute(&model, width, height, dpi_scale, 0.0, 0.0, 0.0);
        let mut ctrl = Self {
            model,
            layout,
            sidebar_scroll: SmoothScroller::new(),
            content_scroll: SmoothScroller::new(),
            miller_scroll_x: SmoothScroller::new(),
            hovered: FinderHitTarget::None,
            pressed: FinderHitTarget::None,
            focus: FinderFocus::Content,
            sidebar_focus_idx: 0,
            sidebar_physics: SidebarPhysics::default(),
            view_glide: PillGlide::default(),
            chrome: WindowChromeState::new(WindowCapabilities::STANDARD),
            chrome_anim: ChromeAnimation::from_state(&WindowChromeState::new(
                WindowCapabilities::STANDARD,
            )),
            cursor_shape: CursorShape::Arrow,
            marquee_rect: None,
            spinner_phase: 0.0,
            reduced_motion: initial_reduced,
            resize_drag: None,
            marquee_drag: None,
            pending_scroll_restore: None,
            pending_selection_restore: None,
            viewport_width: width,
            viewport_height: height,
            dpi_scale,
            dirty: DirtyRegion::FULL,
            files_repaint: FilesRepaint::all(),
            taken_repaint: FilesRepaint::all(),
            perf_trace: false,
            layout_samples_us: Vec::new(),
            typeahead_buf: String::new(),
            typeahead_last: None,
            wait: None,
            pressed_name: None,
            in_front_since: None,
        };
        ctrl.set_reduced_motion(initial_reduced);
        ctrl.recompute_layout();
        ctrl.snap_sidebar_physics();
        ctrl
    }

    /// Propagates the reduced-motion preference to all Finder springs and scrollers.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        self.sidebar_scroll.set_reduced_motion(reduced);
        self.content_scroll.set_reduced_motion(reduced);
        self.miller_scroll_x.set_reduced_motion(reduced);
        for tab in &mut self.model.tabs {
            for col in &mut tab.miller_columns {
                col.scroll.set_reduced_motion(reduced);
            }
        }
        self.sidebar_physics.set_reduced_motion(reduced);
        self.view_glide.set_reduced_motion(reduced);
    }

    fn view_mode_rect(&self, mode: ViewMode) -> RectF {
        let tb = &self.layout.toolbar;
        match mode {
            ViewMode::Icons => tb.view_icons_btn,
            ViewMode::List => tb.view_list_btn,
            ViewMode::Columns => tb.view_columns_btn,
            ViewMode::Gallery => tb.view_gallery_btn,
        }
    }

    /// Flat list of `(section_idx, item_idx)` for keyboard focus inside the sidebar.
    pub fn focused_sidebar_item(&self) -> Option<(usize, usize)> {
        if self.focus != FinderFocus::Sidebar {
            return None;
        }
        let mut flat = 0usize;
        for sec in &self.layout.sidebar_sections {
            for item in &sec.items {
                if flat == self.sidebar_focus_idx {
                    return Some((item.section_idx, item.item_idx));
                }
                flat += 1;
            }
        }
        None
    }

    fn sidebar_item_count(&self) -> usize {
        self.layout
            .sidebar_sections
            .iter()
            .map(|s| s.items.len())
            .sum()
    }

    fn is_focus_enabled(&self, target: FinderFocus) -> bool {
        match target {
            FinderFocus::ToolbarBack => self.model.active_tab().can_go_back(),
            FinderFocus::ToolbarForward => self.model.active_tab().can_go_forward(),
            FinderFocus::Sidebar => self.sidebar_item_count() > 0,
            _ => true,
        }
    }

    fn step_focus(&mut self, reverse: bool) {
        let len = FinderFocus::ORDER.len() as isize;
        let cur = FinderFocus::ORDER
            .iter()
            .position(|&f| f == self.focus)
            .unwrap_or(0) as isize;
        let step = if reverse { -1 } else { 1 };
        let mut next = cur;
        for _ in 0..len {
            next = (next + step).rem_euclid(len);
            let candidate = FinderFocus::ORDER[next as usize];
            if self.is_focus_enabled(candidate) {
                self.focus = candidate;
                if candidate == FinderFocus::Sidebar {
                    let count = self.sidebar_item_count();
                    if count > 0 {
                        // Sync initial sidebar focus with the active location when entering Sidebar.
                        if let Some((sec_i, item_i)) = Self::active_sidebar_index(&self.model) {
                            let mut flat = 0usize;
                            'outer: for sec in &self.layout.sidebar_sections {
                                for it in &sec.items {
                                    if it.section_idx == sec_i && it.item_idx == item_i {
                                        self.sidebar_focus_idx = flat;
                                        break 'outer;
                                    }
                                    flat += 1;
                                }
                            }
                        }
                        self.sidebar_focus_idx = self.sidebar_focus_idx.min(count - 1);
                    }
                }
                self.mark_dirty(DirtyRegion::TOOLBAR.union(DirtyRegion::SIDEBAR));
                return;
            }
        }
    }

    fn activate_focused_control(&mut self, effects: &mut Vec<FinderEffect>) {
        let tb = self.layout.toolbar;
        match self.focus {
            FinderFocus::Content => {}
            FinderFocus::ToolbarBack => self.navigate_back(effects),
            FinderFocus::ToolbarForward => self.navigate_forward(effects),
            FinderFocus::ToolbarViewIcons => self.switch_view_mode(ViewMode::Icons, effects),
            FinderFocus::ToolbarViewList => self.switch_view_mode(ViewMode::List, effects),
            FinderFocus::ToolbarViewColumns => self.switch_view_mode(ViewMode::Columns, effects),
            FinderFocus::ToolbarViewGallery => self.switch_view_mode(ViewMode::Gallery, effects),
            FinderFocus::ToolbarActionShare => {
                self.activate_release_target(
                    FinderHitTarget::ToolbarActionShare,
                    tb.action_share_btn.center_x(),
                    tb.action_share_btn.center_y(),
                    effects,
                );
            }
            FinderFocus::ToolbarActionTag => {
                self.activate_release_target(
                    FinderHitTarget::ToolbarActionTag,
                    tb.action_tag_btn.center_x(),
                    tb.action_tag_btn.center_y(),
                    effects,
                );
            }
            FinderFocus::ToolbarActionMore => {
                self.activate_release_target(
                    FinderHitTarget::ToolbarActionMore,
                    tb.action_more_btn.center_x(),
                    tb.action_more_btn.center_y(),
                    effects,
                );
            }
            FinderFocus::ToolbarSearch => {
                self.model.active_tab_mut().search_active = true;
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::TOOLBAR);
            }
            FinderFocus::Sidebar => {
                if let Some((section_idx, item_idx)) = self.focused_sidebar_item() {
                    self.activate_release_target(
                        FinderHitTarget::SidebarItem {
                            section_idx,
                            item_idx,
                        },
                        0.0,
                        0.0,
                        effects,
                    );
                }
            }
        }
    }

    fn active_sidebar_index(model: &FinderModel) -> Option<(usize, usize)> {
        let active_loc = &model.active_tab().location;
        for (sec_idx, section) in model.sidebar_sections.iter().enumerate() {
            for (item_idx, item) in section.items.iter().enumerate() {
                if item.location == *active_loc {
                    return Some((sec_idx, item_idx));
                }
            }
        }
        None
    }

    fn sidebar_rows_view(&self) -> FinderSidebarRows<'_> {
        FinderSidebarRows {
            layout: &self.layout,
            active: Self::active_sidebar_index(&self.model),
        }
    }

    fn snap_sidebar_physics(&mut self) {
        let rows = FinderSidebarRows {
            layout: &self.layout,
            active: Self::active_sidebar_index(&self.model),
        };
        self.sidebar_physics.snap(&rows);
    }

    /// Current gliding sidebar pill motion for `FinderRenderer`.
    pub fn sidebar_motion(&self) -> SidebarMotion {
        self.sidebar_physics.motion()
    }

    pub fn set_perf_trace(&mut self, enabled: bool) {
        self.perf_trace = enabled;
        if !enabled {
            self.layout_samples_us.clear();
        }
    }

    pub fn drain_layout_samples_us(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.layout_samples_us)
    }

    pub fn mark_dirty(&mut self, region: DirtyRegion) {
        self.dirty = self.dirty.union(region);
        if region.contains(DirtyRegion::CONTENT) {
            self.files_repaint = FilesRepaint::all();
        }
    }

    /// Only `part` of the files looks different.
    fn mark_content_part(&mut self, part: RectF) {
        self.dirty = self.dirty.union(DirtyRegion::CONTENT);
        self.files_repaint.mark(part);
    }

    pub fn take_dirty(&mut self) -> DirtyRegion {
        let repaint = std::mem::take(&mut self.files_repaint);
        let dirty = std::mem::replace(&mut self.dirty, DirtyRegion::NONE);
        self.taken_repaint = if dirty.contains(DirtyRegion::CONTENT) { repaint } else { FilesRepaint::all() };
        dirty
    }

    /// What of the files the `CONTENT` of the last `take_dirty` is about.
    pub fn taken_repaint(&self) -> &FilesRepaint {
        &self.taken_repaint
    }

    /// Puts the files where the scrolls are. What was on the screen only goes somewhere else, and
    /// the rest is drawn.
    fn scroll_files(&mut self) {
        let (down, across) = (self.content_scroll.offset(), self.miller_scroll_x.offset());
        let slides = self.layout.scroll_content(&self.model, down, across);
        // These stay where they are over the files that go by.
        let tab = self.model.active_tab();
        let is_covered = self.marquee_rect.is_some() || self.model.drag.is_some() || tab.load_error.is_some();
        let Some(slides) = slides.filter(|_| !is_covered) else {
            return self.mark_dirty(DirtyRegion::CONTENT);
        };
        let across = self.bar_across();
        for slide in slides {
            self.dirty = self.dirty.union(DirtyRegion::CONTENT);
            // So do the scrollbars: they are drawn again there, and the files where they went to.
            let down = (slide.dy != 0).then(|| scrollbar_strip(slide.area, self.layout.scale));
            let bars = || down.into_iter().chain(across);
            bars().for_each(|bar| self.files_repaint.mark(bar));
            self.files_repaint.slide(slide);
            bars().for_each(|bar| self.files_repaint.mark(bar));
        }
    }

    /// Where the scrollbar that goes across is drawn, under the columns or the gallery's row.
    fn bar_across(&self) -> Option<RectF> {
        let files = self.layout.gallery.map_or(self.layout.content_viewport, |gallery| gallery.strip);
        (self.miller_scroll_x.max_offset > 0.5).then(|| scrollbar_strip_below(files, self.layout.scale))
    }

    /// Where `hit` looks different under the pointer, for what lies among the files.
    fn hover_part(&self, hit: FinderHitTarget) -> Option<RectF> {
        let layout = &self.layout;
        match hit {
            FinderHitTarget::ListRow(idx) => {
                layout.list_rows.iter().find(|row| row.visible_idx == idx).map(|row| row.rect)
            }
            FinderHitTarget::IconCell(idx) => {
                let cell = layout.icon_cells.iter().find(|cell| cell.visible_idx == idx)?;
                let around = 10.0 * layout.scale;
                Some(inflate(cell.icon_rect, around))
            }
            FinderHitTarget::MillerRow { col_idx, entry_idx } => layout
                .miller_columns
                .iter()
                .find(|column| column.col_idx == col_idx)?
                .rows
                .iter()
                .find(|row| row.visible_idx == entry_idx)
                .map(|row| row.rect),
            FinderHitTarget::ScrollbarThumb => Some(scrollbar_strip(layout.content_viewport, layout.scale)),
            FinderHitTarget::MillerScrollbarThumb(col_idx) => layout
                .miller_columns
                .iter()
                .find(|column| column.col_idx == col_idx)
                .map(|column| scrollbar_strip(column.rect, layout.scale)),
            _ => None,
        }
    }

    /// The film that plays now, if one does: the one under the pointer, where its picture is large
    /// enough to be watched, or the one Quick Look shows.
    pub fn film_to_play(&self) -> Option<FilmPlace<'_>> {
        /// Points: the pictures of a list are smaller, and stay still.
        const LEAST: f32 = 32.0;
        let (model, layout) = (&self.model, &self.layout);
        if self.reduced_motion || !model.window_focused {
            return None;
        }
        let place = |entry, rect, is_large| Some(FilmPlace { entry, rect, is_large });
        let shows = |shown: &QuickLookState| matches!(shown.content, QuickLookContent::Image { .. });
        let found = if let Some(looked_at) = model.quick_look.as_ref() {
            let body = layout.quick_look.as_ref().filter(|_| shows(looked_at))?.body_rect;
            place(&looked_at.entry, body, true)
        } else {
            let is_busy = model.go_to_folder.is_some()
                || model.batch_rename.is_some()
                || model.rename.is_some()
                || model.drag.is_some()
                || self.marquee_drag.is_some()
                || self.resize_drag.is_some();
            if is_busy {
                return None;
            }
            let tab = model.active_tab();
            match self.hovered {
                FinderHitTarget::IconCell(idx) => {
                    let cell = layout.icon_cells.iter().find(|cell| cell.visible_idx == idx)?;
                    place(tab.visible_entry(idx)?, cell.icon_rect, false)
                }
                FinderHitTarget::GalleryStage => {
                    let shown = model.gallery.as_ref().filter(|shown| shows(shown))?;
                    place(&shown.entry, layout.gallery?.stage, true)
                }
                FinderHitTarget::InspectorPreview => match (layout.miller_inspector, layout.preview_inspector.as_ref()) {
                    (Some(column), _) => place(tab.active_entry_for_view(ViewMode::Columns)?, column.preview_rect, false),
                    (None, Some(panel)) => match tab.selected_entries().as_slice() {
                        [entry] => place(entry, panel.preview_rect, false),
                        _ => None,
                    },
                    (None, None) => None,
                },
                _ => None,
            }
        };
        found.filter(|film| {
            !film.entry.is_dir
                && finder_core::FileKind::is_previewable_film(&film.entry.extension)
                && film.rect.width >= LEAST * layout.scale
                && !model.is_network_path(&film.entry.path)
        })
    }

    /// What is at `rect`, where a film plays or just did, shows something else.
    pub fn mark_film(&mut self, rect: RectF) {
        if self.model.quick_look.is_some() {
            self.mark_dirty(DirtyRegion::FILM);
        } else {
            // A frame on the screen went with the files since then.
            self.mark_content_part(self.files_repaint.place_now(rect));
            self.mark_content_part(rect);
        }
    }

    /// Another thing is under the pointer: only the two of them look different.
    fn mark_hover(&mut self, before: FinderHitTarget, now: FinderHitTarget) {
        for hit in [before, now] {
            match hit {
                // These look the same under the pointer.
                FinderHitTarget::ListColumnHeader(_)
                | FinderHitTarget::ListColumnDivider(_)
                | FinderHitTarget::MillerColumnBg(_)
                | FinderHitTarget::MillerColumnDivider(_)
                | FinderHitTarget::ScrollbarTrack
                | FinderHitTarget::ContentEmpty
                | FinderHitTarget::InspectorPreview
                | FinderHitTarget::InspectorBackground
                | FinderHitTarget::PathBarBackground => {}
                _ => match self.hover_part(hit) {
                    Some(part) => self.mark_content_part(part),
                    None => self.mark_dirty(region_for_hit(hit)),
                },
            }
        }
    }

    /// All that the selection changes in the look of a file, if it is on screen.
    fn selected_part(&self, idx: usize) -> Option<RectF> {
        let row = self.layout.list_rows.iter().find(|row| row.visible_idx == idx).map(|row| row.rect);
        row.or_else(|| {
            let cell = self.layout.icon_cells.iter().find(|cell| cell.visible_idx == idx)?;
            Some(inflate(cell.rect, 4.0 * self.layout.scale))
        })
    }

    /// Has the files that `looks_new` is true for drawn again, wherever they are on the screen:
    /// their pictures came.
    pub fn mark_files(&mut self, looks_new: impl Fn(&FileEntry) -> bool) {
        let (model, layout) = (&self.model, &self.layout);
        let (tab, view, around) = (model.active_tab(), layout.content_viewport, 2.0 * layout.scale);
        let is_new = |idx: usize| tab.visible_entry(idx).is_some_and(&looks_new);
        let rows = layout.list_rows.iter().filter(|row| is_new(row.visible_idx)).map(|row| row.rect);
        let cells = layout.icon_cells.iter().filter(|cell| is_new(cell.visible_idx));
        let in_columns = layout.miller_columns.iter().flat_map(|column| {
            let files = tab.miller_columns.get(column.col_idx).map_or(&[][..], |col| &col.entries);
            let new = |row: &&ListRowLayout| files.get(row.visible_idx).is_some_and(&looks_new);
            column.rows.iter().filter(new).map(|row| row.rect)
        });
        let of_files = rows.chain(cells.map(|cell| inflate(cell.icon_rect, around))).chain(in_columns);
        let mut parts: Vec<RectF> = of_files.filter_map(|part| overlap(part, view)).collect();
        // And those that are shown large, while there is no more than the picture of them.
        let is_chosen = |view| tab.active_entry_for_view(view).is_some_and(&looks_new);
        let is_read = model.gallery.as_ref().is_some_and(|shown| {
            matches!(shown.content, QuickLookContent::Image { .. } | QuickLookContent::PdfPage { .. } | QuickLookContent::Text { .. })
        });
        parts.extend(layout.gallery.filter(|_| !is_read && is_chosen(ViewMode::Gallery)).map(|gallery| gallery.stage));
        parts.extend(layout.miller_inspector.filter(|_| is_chosen(ViewMode::Columns)).map(|panel| inflate(panel.preview_rect, around)));
        if let Some(panel) = &layout.preview_inspector
            && tab.selected_entries().into_iter().any(&looks_new)
        {
            parts.push(panel.rect);
        }
        let is_looked_at = model.quick_look.as_ref().is_some_and(|shown| looks_new(&shown.entry));
        for part in parts {
            self.mark_content_part(part);
        }
        if is_looked_at {
            self.mark_dirty(DirtyRegion::FULL);
        }
    }

    /// Whether files are going by: the wheel turned, or the scrollbar is held.
    pub fn is_scrolling(&self) -> bool {
        self.content_scroll.is_scrolling()
            || self.miller_scroll_x.is_scrolling()
            || self.model.active_tab().miller_columns.iter().any(|col| col.scroll.is_scrolling())
            || matches!(self.resize_drag, Some(ResizeDrag::Scrollbar { .. } | ResizeDrag::MillerScrollbar { .. }))
    }

    pub fn is_animating(&self) -> bool {
        self.sidebar_scroll.is_animating()
            || self.content_scroll.is_animating()
            || self.miller_scroll_x.is_animating()
            || self
                .model
                .active_tab()
                .miller_columns
                .iter()
                .any(|c| c.scroll.is_animating())
            || self.chrome_anim.is_animating()
            || self.sidebar_physics.is_moving(&self.sidebar_rows_view())
            || self.view_glide.is_moving()
            || self.model.active_tab().is_loading
            || self.model.any_drive_connecting()
            || self.model.folding.is_some()
            || self.wait.is_some()
            || self.drag_at_an_edge().is_some()
    }

    /// Advances smooth scroll springs, Liquid Glass traffic light springs, sidebar pills, and spinners.
    pub fn step_animations(&mut self, dt: f32) -> bool {
        let mut moving = self.wait.is_some() || self.drag_at_an_edge().is_some();
        let mut sidebar_scrolled = self.step_folding(dt);
        if sidebar_scrolled {
            moving = true;
            self.dirty = self.dirty.union(DirtyRegion::SIDEBAR);
        }
        if self.sidebar_scroll.step(dt) {
            moving = true;
            sidebar_scrolled = true;
            self.dirty = self.dirty.union(DirtyRegion::SIDEBAR);
        }
        // Files that stay where they are are not drawn again while the scrollbar fades over them.
        let scale = self.layout.scale;
        let mut faded = Vec::new();
        let alpha = self.content_scroll.scrollbar_alpha;
        moving |= self.content_scroll.step(dt);
        if self.content_scroll.scrollbar_alpha != alpha {
            faded.push(scrollbar_strip(self.layout.content_viewport, scale));
        }
        let alpha = self.miller_scroll_x.scrollbar_alpha;
        moving |= self.miller_scroll_x.step(dt);
        if self.miller_scroll_x.scrollbar_alpha != alpha {
            faded.extend(self.bar_across());
        }
        for (idx, col) in self.model.active_tab_mut().miller_columns.iter_mut().enumerate() {
            let alpha = col.scroll.scrollbar_alpha;
            moving |= col.scroll.step(dt);
            if col.scroll.scrollbar_alpha != alpha {
                let column = self.layout.miller_columns.iter().find(|column| column.col_idx == idx);
                faded.extend(column.map(|column| scrollbar_strip(column.rect, scale)));
            }
        }
        let content_scrolled = !self.layout.is_placed_at(
            &self.model,
            self.content_scroll.offset(),
            self.miller_scroll_x.offset(),
        );
        if content_scrolled {
            self.scroll_files();
        }
        for strip in faded {
            self.mark_content_part(strip);
        }
        if self.chrome_anim.step(dt) {
            moving = true;
            self.dirty = self.dirty.union(DirtyRegion::TRAFFIC_LIGHTS);
        }
        if sidebar_scrolled {
            self.recompute_layout();
            self.snap_sidebar_physics();
        }
        let rows = FinderSidebarRows {
            layout: &self.layout,
            active: Self::active_sidebar_index(&self.model),
        };
        if self.sidebar_physics.step_dt(dt, &rows) {
            moving = true;
            self.dirty = self.dirty.union(DirtyRegion::SIDEBAR);
        }
        if self.view_glide.step_dt(dt) {
            moving = true;
            self.dirty = self.dirty.union(DirtyRegion::TOOLBAR);
        }
        let tab_loading = self.model.active_tab().is_loading;
        let drive_connecting = self.model.any_drive_connecting();
        if tab_loading || drive_connecting {
            self.spinner_phase = (self.spinner_phase + dt * 5.2) % std::f32::consts::TAU;
            moving = true;
            if tab_loading {
                self.mark_dirty(DirtyRegion::CONTENT);
            }
            if drive_connecting {
                self.dirty = self.dirty.union(DirtyRegion::SIDEBAR);
            }
        }
        moving
    }

    /// Display DPI scale used by window chrome (sidebar, toolbar, traffic lights, status bar).
    pub fn effective_scale(&self) -> f32 {
        self.dpi_scale.clamp(0.75, 4.0)
    }

    /// Content zoom scale (`dpi_scale * user_zoom_scale`) applied strictly to files/folders.
    pub fn content_scale(&self) -> f32 {
        self.layout.content_scale
    }

    fn set_user_zoom_scale(&mut self, next: f32, effects: &mut Vec<FinderEffect>) {
        let clamped = (next.clamp(0.75, 2.0) * 100.0).round() / 100.0;
        if (clamped - self.model.config.user_zoom_scale).abs() > 1e-4 {
            self.model.config.user_zoom_scale = clamped;
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::CONTENT);
            effects.push(FinderEffect::SaveConfig);
        }
    }

    /// The size the pointer is at on the track of the status bar.
    fn size_icons_at(&mut self, x: f32) {
        let Some(track) = self.layout.icon_size_track else {
            return;
        };
        let at = ((x - track.x) / track.width.max(1.0)).clamp(0.0, 1.0);
        let zoom = ((0.75 + at * 1.25) * 100.0).round() / 100.0;
        if (zoom - self.model.config.user_zoom_scale).abs() < 1e-4 {
            return;
        }
        // What is in the middle stays there.
        let half = self.layout.content_viewport.height * 0.5;
        let middle = (self.content_scroll.offset() + half) / self.layout.content_total_height.max(1.0);
        self.model.config.user_zoom_scale = zoom;
        self.recompute_layout();
        if self.content_scroll.max_offset > 0.0 {
            self.content_scroll.jump_to(middle * self.layout.content_total_height - half);
            self.recompute_layout();
        }
        self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
    }

    /// Shows only the title of a section of the sidebar, or all of it again.
    fn fold_section(&mut self, section_idx: usize, effects: &mut Vec<FinderEffect>) {
        let key = self.model.sidebar_sections.get(section_idx).map(|section| section.key);
        let Some(key) = key.filter(|key| !key.is_empty()) else {
            return;
        };
        let open = self.model.section_open(key);
        let folded = &mut self.model.config.folded_sections;
        match folded.iter().position(|folded| folded == key) {
            Some(at) => _ = folded.remove(at),
            None => folded.push(key.to_string()),
        }
        self.model.folding = (!self.reduced_motion).then_some((key, open));
        self.recompute_layout();
        self.snap_sidebar_physics();
        self.mark_dirty(DirtyRegion::SIDEBAR);
        effects.push(FinderEffect::SaveConfig);
    }

    /// Moves the section that opens or folds. Returns whether one did.
    fn step_folding(&mut self, dt: f32) -> bool {
        let Some((key, open)) = self.model.folding else {
            return false;
        };
        let folds = self.model.config.folded_sections.iter().any(|folded| folded == key);
        let end = if folds { 0.0 } else { 1.0 };
        let next = open + (end - open) * (1.0 - (-dt * 20.0).exp());
        self.model.folding = ((end - next).abs() > 0.004).then_some((key, next));
        true
    }

    /// Whether the pointer is on the name of a file, and not only on its row.
    fn is_on_a_name(&self, hit: FinderHitTarget, x: f32, y: f32) -> bool {
        // As wide as the name is, more or less: the rest of the row only chooses the file.
        let is_in_row = |left: f32, right: f32, name: &str| {
            let start = left + self.layout.row_height * 1.1;
            let width = name.chars().count() as f32 * 7.5 * self.layout.content_scale;
            x >= start && x < (start + width).min(right)
        };
        let tab = self.model.active_tab();
        match hit {
            FinderHitTarget::IconCell(idx) => {
                let cell = self.layout.icon_cells.iter().find(|cell| cell.visible_idx == idx);
                cell.is_some_and(|cell| cell.label_rect.contains(x, y))
            }
            FinderHitTarget::ListRow(idx) => {
                let column = self.layout.list_columns.first().map(|column| column.rect);
                column.zip(tab.visible_entry(idx)).is_some_and(|(column, entry)| {
                    is_in_row(column.x, column.right(), &entry.name)
                })
            }
            FinderHitTarget::MillerRow { col_idx, entry_idx } => {
                let rect = self.layout.miller_columns.iter().find(|column| column.col_idx == col_idx);
                let entry = tab.miller_columns.get(col_idx).and_then(|column| column.entries.get(entry_idx));
                rect.zip(entry).is_some_and(|(column, entry)| {
                    is_in_row(column.rect.x, column.rect.right() - 20.0 * self.layout.scale, &entry.name)
                })
            }
            _ => false,
        }
    }

    /// The file whose name was clicked, if it was already the only one chosen.
    fn name_to_write(&self, hit: FinderHitTarget, x: f32, y: f32, mods: Modifiers) -> Option<PathBuf> {
        let came_now = self.in_front_since.is_some_and(|since| since.elapsed().as_millis() < 200);
        if came_now || mods.ctrl || mods.shift || mods.alt || !self.is_on_a_name(hit, x, y) {
            return None;
        }
        let tab = self.model.active_tab();
        match hit {
            FinderHitTarget::MillerRow { col_idx, entry_idx } => {
                let column = tab.miller_columns.get(col_idx)?;
                let is_chosen = tab.active_miller_col == col_idx && column.selected_index == Some(entry_idx);
                is_chosen.then(|| column.entries.get(entry_idx).map(|entry| entry.path.clone()))?
            }
            FinderHitTarget::ListRow(idx) | FinderHitTarget::IconCell(idx) => {
                let is_chosen = tab.selection.len() == 1 && tab.selection.is_selected(idx);
                is_chosen.then(|| tab.visible_entry(idx).map(|entry| entry.path.clone()))?
            }
            _ => None,
        }
    }

    /// Files are held over a folder: it opens if they stay.
    fn spring_over(&mut self, target: Option<&DropTarget>) {
        let tab = self.model.active_tab();
        let opens = target.filter(|target| {
            let dir = target.destination_dir();
            let is_ready = self.model.drive_for_path(dir).is_none_or(|disk| disk.state == DiskState::Ready);
            is_ready
                && match target {
                    DropTarget::SidebarItem { .. }
                    | DropTarget::EntryFolder { .. }
                    | DropTarget::PathBarSegment { .. } => {
                        tab.location.as_dir_path() != Some(dir)
                            && !(target.is_the_trash() && tab.location == FinderLocation::Trash)
                    }
                    DropTarget::MillerFolder { col_idx, entry_idx, .. } => {
                        tab.miller_columns.get(*col_idx).is_some_and(|col| col.selected_index != Some(*entry_idx))
                    }
                    DropTarget::MillerColumnBackground { .. } | DropTarget::Here { .. } => false,
                }
        });
        let waits = match &self.wait {
            Some(Wait { then: Later::Open(waits), .. }) => Some(waits),
            _ => None,
        };
        if waits != opens {
            self.wait = opens.map(|target| Wait { then: Later::Open(target.clone()), left: SPRING_DELAY });
        }
    }

    /// The column whose edge files are held at (none is the list), and how fast it goes, in
    /// pixels a second.
    fn drag_at_an_edge(&self) -> Option<(Option<usize>, f32)> {
        let drag = self.model.drag.as_ref().filter(|drag| drag.active)?;
        let (x, y) = drag.cursor;
        let view = self.layout.content_viewport;
        if !view.contains(x, y) || self.layout.gallery.is_some() {
            return None;
        }
        let reach = 30.0 * self.layout.scale;
        let depth = if y < view.y + reach {
            (y - view.y) / reach - 1.0
        } else if y > view.bottom() - reach {
            1.0 - (view.bottom() - y) / reach
        } else {
            return None;
        };
        let speed = depth * 900.0 * self.layout.scale;
        let can_go = |offset: f32, most: f32| if speed < 0.0 { offset > 0.5 } else { offset < most - 0.5 };
        if self.model.config.view_mode != ViewMode::Columns {
            let scroll = &self.content_scroll;
            return can_go(scroll.offset(), scroll.max_offset).then_some((None, speed));
        }
        let col_idx = self.layout.miller_columns.iter().find(|column| column.rect.contains(x, y))?.col_idx;
        let scroll = &self.model.active_tab().miller_columns.get(col_idx)?.scroll;
        can_go(scroll.offset(), scroll.max_offset).then_some((Some(col_idx), speed))
    }

    /// Lets time go by for what waits for it: the folder under what is dragged, the name that was
    /// clicked, the list whose edge files are held at.
    pub fn after_a_while(&mut self, dt: f32) -> Vec<FinderEffect> {
        let mut effects = Vec::new();
        if let Some((column, speed)) = self.drag_at_an_edge() {
            let scroll = match column {
                Some(col_idx) => self.model.active_tab_mut().miller_columns.get_mut(col_idx).map(|col| &mut col.scroll),
                None => Some(&mut self.content_scroll),
            };
            if let Some(scroll) = scroll {
                let to = scroll.offset() + speed * dt;
                scroll.jump_to(to);
                scroll.scrollbar_alpha = 1.0;
            }
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::CONTENT);
        }
        let Some(wait) = &mut self.wait else {
            return effects;
        };
        wait.left -= dt;
        if wait.left > 0.0 {
            return effects;
        }
        match self.wait.take().map(|wait| wait.then) {
            Some(Later::Rename(path)) => {
                let is_still = self.selected_paths_for_active_view() == [path];
                if is_still && self.model.rename.is_none() && self.model.window_focused {
                    self.start_inline_rename();
                }
            }
            Some(Later::Open(DropTarget::MillerFolder { col_idx, entry_idx, .. })) => {
                self.choose_in_column(col_idx, entry_idx, &mut effects);
            }
            Some(Later::Open(target)) => {
                let is_the_trash = target.is_the_trash();
                let dir = target.destination_dir().to_path_buf();
                if let Some(drag) = &mut self.model.drag {
                    drag.drop_target = None;
                }
                let to = if is_the_trash { FinderLocation::Trash } else { FinderLocation::Directory(dir) };
                self.navigate_to(to, &mut effects);
                self.mark_dirty(DirtyRegion::FULL);
            }
            None => {}
        }
        effects
    }

    /// Files of another window are held at a point of this one, or are no longer.
    pub fn files_over(&mut self, at: Option<(f32, f32)>) {
        let Some((x, y)) = at else {
            if self.model.drag.take_if(|drag| drag.from_outside).is_some() {
                self.wait = None;
                self.mark_dirty(DirtyRegion::FULL);
            }
            return;
        };
        let drop_target = self.resolve_drop_target(x, y, &[]);
        self.spring_over(drop_target.as_ref());
        if self.model.drag.as_ref().is_none_or(|drag| drag.drop_target != drop_target) {
            self.mark_dirty(DirtyRegion::FULL);
        }
        self.model.drag = Some(DragState {
            origin: (x, y),
            cursor: (x, y),
            active: true,
            paths: Vec::new(),
            source_dir: None,
            label: String::new(),
            copy_mode: true,
            drop_target,
            from_outside: true,
        });
    }

    /// Whether what is let go of over the window goes to the Recycle Bin.
    pub fn drops_go_to_the_trash(&self) -> bool {
        let target = self.model.drag.as_ref().and_then(|drag| drag.drop_target.as_ref());
        target.is_some_and(DropTarget::is_the_trash)
    }

    /// Where what is let go of over the window goes: the folder under it, or the one on show.
    /// None of either is the Recycle Bin, which [`Self::drops_go_to_the_trash`] tells.
    pub fn folder_for_a_drop(&self) -> Option<PathBuf> {
        if self.drops_go_to_the_trash() {
            return None;
        }
        let target = self.model.drag.as_ref().and_then(|drag| drag.drop_target.as_ref());
        target.map(|target| target.destination_dir().to_path_buf()).or_else(|| self.current_writable_dir())
    }

    /// The folder on show, for `dragged` that comes from somewhere else.
    fn here(&self, dragged: &[PathBuf]) -> Option<DropTarget> {
        if self.model.config.view_mode == ViewMode::Columns {
            return None;
        }
        let dir = self.current_writable_dir()?;
        let stays = dragged.iter().any(|path| path.parent() == Some(&dir) || dir.starts_with(path));
        (!stays).then_some(DropTarget::Here { dir })
    }

    fn adjust_user_zoom(&mut self, delta: f32, effects: &mut Vec<FinderEffect>) {
        let next = self.model.config.user_zoom_scale + delta;
        self.set_user_zoom_scale(next, effects);
    }

    pub fn recompute_layout(&mut self) {
        let t0 = self.perf_trace.then(Instant::now);
        let prev_sidebar = self.sidebar_scroll.offset();
        let prev_content = self.content_scroll.offset();
        let prev_miller_x = self.miller_scroll_x.offset();
        let placed_at = std::mem::take(&mut self.layout.placed_at);
        self.model.sync_grouping();
        self.layout = FinderLayout::compute(
            &self.model,
            self.viewport_width,
            self.viewport_height,
            self.dpi_scale,
            prev_sidebar,
            prev_content,
            prev_miller_x,
        );
        self.layout.chrome.maximized = self.chrome.maximized;
        self.sidebar_scroll.set_bounds(
            self.layout.sidebar_content_height,
            self.layout.sidebar_scroll_viewport.height,
        );
        self.content_scroll.set_bounds(
            self.layout.content_total_height,
            self.layout.content_viewport.height,
        );
        self.miller_scroll_x.set_bounds(
            self.layout.content_total_width,
            self.layout.content_viewport.width,
        );
        let column_bounds: Vec<(usize, f32, f32)> = self
            .layout
            .miller_columns
            .iter()
            .map(|c| (c.col_idx, c.content_height, c.rect.height))
            .collect();
        let mut columns_clamped = false;
        for (col_idx, content_h, viewport_h) in column_bounds {
            if let Some(col) = self.model.active_tab_mut().miller_columns.get_mut(col_idx) {
                let before = col.scroll.offset();
                col.scroll.set_bounds(content_h, viewport_h);
                columns_clamped |= (col.scroll.offset() - before).abs() > 0.5;
            }
        }
        if columns_clamped
            || (self.sidebar_scroll.offset() - prev_sidebar).abs() > 0.5
            || (self.content_scroll.offset() - prev_content).abs() > 0.5
            || (self.miller_scroll_x.offset() - prev_miller_x).abs() > 0.5
        {
            self.layout = FinderLayout::compute(
                &self.model,
                self.viewport_width,
                self.viewport_height,
                self.dpi_scale,
                self.sidebar_scroll.offset(),
                self.content_scroll.offset(),
                self.miller_scroll_x.offset(),
            );
            self.layout.chrome.maximized = self.chrome.maximized;
        }
        if self.layout.placed_at != placed_at {
            self.mark_dirty(DirtyRegion::CONTENT);
        }
        let active_view_rect = self.view_mode_rect(self.model.config.view_mode);
        self.view_glide
            .aim(self.model.config.view_mode, active_view_rect);
        if let Some(start) = t0 {
            self.layout_samples_us
                .push(start.elapsed().as_micros() as u64);
        }
    }

    /// Updates window maximized state so resize borders and the green traffic light glyph stay in sync.
    pub fn set_maximized(&mut self, maximized: bool) {
        if self.chrome.on_maximized_changed(maximized) {
            self.layout.chrome.maximized = maximized;
            self.chrome_anim.sync_targets(&self.chrome);
            self.mark_dirty(DirtyRegion::TRAFFIC_LIGHTS);
        }
    }

    /// Standardized chrome hit-test for Win32 `WM_NCHITTEST` (8-edge resize, traffic lights, drag area).
    pub fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        if let Some(edge) = self.layout.chrome.hit_test_resize_edge(x, y) {
            return ChromeHitTarget::Resize(edge);
        }
        match hit_test(&self.layout, x, y) {
            FinderHitTarget::ToolbarDragArea => ChromeHitTarget::DragArea,
            FinderHitTarget::TrafficLight(kind) => ChromeHitTarget::TrafficLight(kind),
            FinderHitTarget::None => ChromeHitTarget::None,
            _ => ChromeHitTarget::Client,
        }
    }


    pub fn is_window_drag_area(&self, x: f32, y: f32) -> bool {
        matches!(self.chrome_hit_test(x, y), ChromeHitTarget::DragArea)
    }

    pub fn handle_input(&mut self, input: UiInput) -> Vec<FinderEffect> {
        let mut effects = Vec::new();
        let lets_wait = matches!(
            input,
            UiInput::PointerMove { .. } | UiInput::PointerUp { .. } | UiInput::PointerLeave | UiInput::Resized { .. }
        );
        if !lets_wait {
            self.wait = None;
        }
        match input {
            UiInput::Resized {
                width,
                height,
                dpi_scale,
            } => {
                self.viewport_width = width;
                self.viewport_height = height;
                self.dpi_scale = dpi_scale;
                self.recompute_layout();
                self.snap_sidebar_physics();
                self.mark_dirty(DirtyRegion::FULL);
            }
            UiInput::FocusChanged(focused) => {
                self.in_front_since = focused.then(Instant::now);
                let chrome_dirty = self.chrome.on_focus_changed(focused);
                if chrome_dirty {
                    self.chrome_anim.sync_targets(&self.chrome);
                }
                if self.model.window_focused != focused || chrome_dirty {
                    self.model.window_focused = focused;
                    self.mark_dirty(DirtyRegion::FULL);
                }
            }
            UiInput::CaptureLost => {
                let mut dirty = DirtyRegion::NONE;
                if self.chrome.on_pointer_leave() {
                    self.chrome_anim.sync_targets(&self.chrome);
                    dirty = dirty.union(DirtyRegion::TRAFFIC_LIGHTS);
                }
                if self.resize_drag.take().is_some() {
                    dirty = dirty.union(DirtyRegion::FULL);
                }
                if self.marquee_drag.take().is_some() {
                    self.marquee_rect = None;
                    dirty = dirty.union(DirtyRegion::CONTENT);
                }
                if self.model.drag.take().is_some() {
                    dirty = dirty.union(DirtyRegion::FULL);
                }
                if self.pressed != FinderHitTarget::None {
                    dirty = dirty.union(region_for_hit(self.pressed));
                    self.pressed = FinderHitTarget::None;
                }
                if self.view_glide.set_held(false) {
                    dirty = dirty.union(DirtyRegion::TOOLBAR);
                }
                if !dirty.is_empty() {
                    self.mark_dirty(dirty);
                }
            }
            UiInput::PointerLeave => {
                let chrome_dirty = self.chrome.on_pointer_leave();
                if chrome_dirty {
                    self.chrome_anim.sync_targets(&self.chrome);
                }
                if self.hovered != FinderHitTarget::None || chrome_dirty {
                    let before = std::mem::replace(&mut self.hovered, FinderHitTarget::None);
                    let pressed = std::mem::replace(&mut self.pressed, FinderHitTarget::None);
                    self.sidebar_physics.set_hovered(None);
                    self.cursor_shape = CursorShape::Arrow;
                    self.mark_hover(before, pressed);
                    if chrome_dirty {
                        self.mark_dirty(DirtyRegion::TRAFFIC_LIGHTS);
                    }
                }
            }
            UiInput::PointerMove { x, y, mods } => {
                self.handle_pointer_move(x, y, mods, &mut effects);
            }
            UiInput::PointerDown { x, y, button, mods } => {
                self.handle_pointer_down(x, y, button, mods, &mut effects);
            }
            UiInput::PointerUp { x, y, button, mods } => {
                self.handle_pointer_up(x, y, button, mods, &mut effects);
            }
            UiInput::DoubleClick { x, y, mods } => {
                self.handle_double_click(x, y, mods, &mut effects);
            }
            UiInput::Wheel {
                x,
                y,
                delta_x,
                delta_y,
                mods,
            } => {
                self.handle_wheel(x, y, delta_x, delta_y, mods, &mut effects);
            }
            UiInput::KeyDown { key, mods } => {
                self.handle_key_down(key, mods, &mut effects);
            }
            UiInput::CharInput(ch) => {
                self.handle_char_input(ch, &mut effects);
            }
        }
        keep_out_of_the_trash(&mut effects);
        effects
    }

    fn handle_pointer_move(
        &mut self,
        x: f32,
        y: f32,
        mods: Modifiers,
        effects: &mut Vec<FinderEffect>,
    ) {
        // 1. Active divider / scrollbar resize drag
        if let Some(drag) = self.resize_drag {
            let eff_scale = self.effective_scale();
            match drag {
                ResizeDrag::Sidebar {
                    start_x,
                    start_width,
                } => {
                    let delta = (x - start_x) / eff_scale;
                    self.model.config.sidebar_width = (start_width + delta).clamp(168.0, 340.0);
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::FULL);
                }
                ResizeDrag::ListColumn {
                    col_idx,
                    start_x,
                    start_width,
                } => {
                    let delta = (x - start_x) / eff_scale;
                    // The name has what the others leave: its own divider takes from the next.
                    let (at, width) = if col_idx == 0 { (1, start_width - delta) } else { (col_idx, start_width + delta) };
                    if let Some(column) = self.layout.list_columns.get(at).map(|column| column.column) {
                        self.model.config.set_list_column_width(column, width.clamp(64.0, 360.0));
                    }
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::CONTENT);
                }
                ResizeDrag::MillerColumn {
                    start_x,
                    start_width,
                } => {
                    let delta = (x - start_x) / eff_scale;
                    self.model.config.miller_column_width = (start_width + delta).clamp(180.0, 420.0);
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::CONTENT);
                }
                ResizeDrag::IconSize => self.size_icons_at(x),
                ResizeDrag::Scrollbar { grab_offset_y } => {
                    if let Some(thumb) = self.layout.scrollbar_thumb {
                        let track = self.layout.scrollbar_track;
                        let usable = (track.height - thumb.height).max(1.0);
                        let rel = ((y - grab_offset_y - track.y) / usable).clamp(0.0, 1.0);
                        let target = rel * self.content_scroll.max_offset;
                        self.content_scroll.jump_to(target);
                        self.content_scroll.scrollbar_alpha = 1.0;
                        self.scroll_files();
                    }
                }
                ResizeDrag::MillerScrollbar {
                    col_idx,
                    grab_offset_y,
                } => {
                    let s = self.layout.scale;
                    let Some((rect, content_h)) = self
                        .layout
                        .miller_columns
                        .iter()
                        .find(|c| c.col_idx == col_idx)
                        .map(|c| (c.rect, c.content_height))
                    else {
                        return;
                    };
                    if let Some(col) = self.model.active_tab_mut().miller_columns.get_mut(col_idx) {
                        let max = (content_h - rect.height).max(0.0);
                        let target = overlay_scrollbar_offset_at(rect.height, max, y - rect.y, grab_offset_y, s);
                        col.scroll.jump_to(target);
                        col.scroll.scrollbar_alpha = 1.0;
                    }
                    self.scroll_files();
                }
            }
            return;
        }

        // 2. Active rubber-band marquee selection
        if let Some(mut m) = self.marquee_drag {
            m.current = (x, y);
            self.marquee_drag = Some(m);
            let rx = m.origin.0.min(m.current.0);
            let ry = m.origin.1.min(m.current.1);
            let rw = (m.origin.0 - m.current.0).abs();
            let rh = (m.origin.1 - m.current.1).abs();
            let rect = RectF::new(rx, ry, rw, rh);
            self.marquee_rect = Some(rect);
            self.update_marquee_selection(rect);
            self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
            return;
        }

        // 3. Internal Drag & Drop of files/folders (transitions to external OLE drag on exit)
        if let Some(mut drag) = self.model.drag.take() {
            drag.cursor = (x, y);
            drag.copy_mode = mods.ctrl;
            let dx = x - drag.origin.0;
            let dy = y - drag.origin.1;
            if !drag.active && (dx * dx + dy * dy) >= 25.0 {
                drag.active = true;
            }
            if drag.active {
                let outside_window =
                    x < 0.0 || y < 0.0 || x > self.viewport_width || y > self.viewport_height;
                if outside_window {
                    // Cancel internal ghost & drop target, handing off to OS OLE drag-out.
                    self.mark_dirty(DirtyRegion::FULL);
                    effects.push(FinderEffect::StartExternalDrag {
                        paths: drag.paths,
                        copy_mode: drag.copy_mode,
                    });
                    return;
                }
                drag.drop_target = self.resolve_drop_target(x, y, &drag.paths);
                self.pressed_name = None;
                self.spring_over(drag.drop_target.as_ref());
                // To another disk it is a copy, which Shift makes a move.
                let leaves = drag.drop_target.as_ref().is_some_and(|target| {
                    !target.is_the_trash()
                        && drag.paths.iter().any(|path| is_another_disk(path, target.destination_dir()))
                });
                drag.copy_mode |= leaves && !mods.shift;
                self.mark_dirty(DirtyRegion::FULL);
            }
            self.model.drag = Some(drag);
            return;
        }

        // 4. Normal hover state, chrome state machine & cursor shape
        let next_hover = hit_test(&self.layout, x, y);
        let chrome_dirty = self.chrome.on_pointer_move(&self.layout.traffic_lights, x, y)
            | self.chrome.on_alt_changed(mods.alt);
        if chrome_dirty {
            self.chrome_anim.sync_targets(&self.chrome);
        }
        self.cursor_shape = match next_hover {
            FinderHitTarget::SidebarResizeHandle
            | FinderHitTarget::ListColumnDivider(_)
            | FinderHitTarget::MillerColumnDivider(_) => CursorShape::ResizeEw,
            FinderHitTarget::ToolbarSearch
            | FinderHitTarget::GoToFolderInput
            | FinderHitTarget::BatchRenamePrimaryInput
            | FinderHitTarget::BatchRenameSecondaryInput
            | FinderHitTarget::PickerNameInput => CursorShape::Text,
            _ => CursorShape::Arrow,
        };

        if next_hover != self.hovered || chrome_dirty {
            let before = std::mem::replace(&mut self.hovered, next_hover);
            let sb_hover = match next_hover {
                FinderHitTarget::SidebarItem { section_idx, item_idx }
                | FinderHitTarget::SidebarEject { section_idx, item_idx } => {
                    Some(Some((section_idx, item_idx)))
                }
                _ => None,
            };
            self.sidebar_physics.set_hovered(sb_hover);
            self.mark_hover(before, next_hover);
            if chrome_dirty {
                self.mark_dirty(DirtyRegion::TRAFFIC_LIGHTS);
            }
        }
    }

    fn handle_pointer_down(
        &mut self,
        x: f32,
        y: f32,
        button: MouseButton,
        mods: Modifiers,
        effects: &mut Vec<FinderEffect>,
    ) {
        // Mouse Back / Forward side buttons
        if button == MouseButton::Back {
            self.navigate_back(effects);
            return;
        }
        if button == MouseButton::Forward {
            self.navigate_forward(effects);
            return;
        }

        let hit = hit_test(&self.layout, x, y);
        if button == MouseButton::Left {
            self.pressed = hit;
            self.mark_dirty(region_for_hit(hit));
            if matches!(
                hit,
                FinderHitTarget::ToolbarViewIcons
                    | FinderHitTarget::ToolbarViewList
                    | FinderHitTarget::ToolbarViewColumns
                    | FinderHitTarget::ToolbarViewGallery
            ) {
                self.view_glide.set_held(true);
            }
            if self.focus != FinderFocus::Content {
                self.focus = FinderFocus::Content;
                self.mark_dirty(DirtyRegion::TOOLBAR.union(DirtyRegion::SIDEBAR));
            }
        }

        let hit = self.through_the_stage(hit);

        // Keep inline rename active when clicking inside the item being renamed; commit when
        // clicking anywhere outside it.
        if let Some(ref rename) = self.model.rename {
            let target_path = &rename.target_path;
            let inside_rename = match hit {
                FinderHitTarget::ListRow(idx) | FinderHitTarget::IconCell(idx) => self
                    .model
                    .active_tab()
                    .visible_entry(idx)
                    .is_some_and(|e| &e.path == target_path),
                FinderHitTarget::MillerRow { col_idx, entry_idx } => self
                    .model
                    .active_tab()
                    .miller_columns
                    .get(col_idx)
                    .and_then(|c| c.entries.get(entry_idx))
                    .is_some_and(|e| &e.path == target_path),
                _ => false,
            };
            if inside_rename && button == MouseButton::Left {
                return;
            }
            if !inside_rename {
                self.commit_rename(effects);
            }
        }

        // Unfocus search bar when clicking elsewhere
        if !matches!(hit, FinderHitTarget::ToolbarSearch | FinderHitTarget::ToolbarSearchClear)
            && self.model.active_tab().search_active
        {
            self.model.active_tab_mut().search_active = false;
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::TOOLBAR);
        }

        // Manage Save filename field focus in modal Picker mode
        if let Some(ref mut picker) = self.model.picker {
            if hit == FinderHitTarget::PickerNameInput && button == MouseButton::Left {
                picker.name_focused = true;
                picker.validation_error = None;
                self.mark_dirty(DirtyRegion::STATUS);
                return;
            }
            if !matches!(
                hit,
                FinderHitTarget::PickerNameInput | FinderHitTarget::PickerConfirm
            ) && picker.name_focused
            {
                picker.name_focused = false;
                self.mark_dirty(DirtyRegion::STATUS);
            }
        }

        if button == MouseButton::Right {
            self.handle_right_click(hit, x, y, effects);
            return;
        }

        if button == MouseButton::Middle {
            if let FinderHitTarget::TabItem(idx) = hit
                && self.model.close_tab(idx)
            {
                self.recompute_layout();
                self.snap_sidebar_physics();
                self.mark_dirty(DirtyRegion::FULL);
            } else if let FinderHitTarget::PathBarSegment(seg_idx) = hit
                && let Some(seg) =
                    path_breadcrumbs(&self.model.active_tab().location, &self.model.drives)
                        .into_iter()
                        .nth(seg_idx)
            {
                let loc = seg.location;
                let tab_idx = self.model.open_new_tab(loc.clone());
                let tab_id = self.model.tabs[tab_idx].id;
                effects.push(FinderEffect::LoadLocation {
                    tab_id,
                    location: loc,
                });
                self.recompute_layout();
                self.snap_sidebar_physics();
                self.mark_dirty(DirtyRegion::FULL);
            }
            return;
        }

        // Left button: controls with click feedback activate on release (release-to-confirm);
        // rows, inputs, drag handles and scrollbars react on press so drag gestures can begin.
        if is_release_activated(hit) {
            return;
        }
        self.pressed_name = self.name_to_write(hit, x, y, mods);
        match hit {
            FinderHitTarget::BatchRenamePrimaryInput => {
                if let Some(br) = self.model.batch_rename.as_mut() {
                    br.set_active_field(BatchRenameField::Primary);
                    self.mark_dirty(DirtyRegion::FULL);
                }
            }
            FinderHitTarget::BatchRenameSecondaryInput => {
                if let Some(br) = self.model.batch_rename.as_mut() {
                    br.set_active_field(BatchRenameField::Secondary);
                    self.mark_dirty(DirtyRegion::FULL);
                }
            }
            FinderHitTarget::BatchRenameSheet => {}
            FinderHitTarget::GoToFolderInput | FinderHitTarget::GoToFolderSheet => {}
            FinderHitTarget::InspectorPreview | FinderHitTarget::InspectorBackground => {}
            FinderHitTarget::TrafficLight(_)
                if self.chrome.on_pointer_down(&self.layout.traffic_lights, x, y) =>
            {
                self.chrome_anim.sync_targets(&self.chrome);
                self.mark_dirty(DirtyRegion::TRAFFIC_LIGHTS);
            }
            FinderHitTarget::TrafficLight(_) => {}
            FinderHitTarget::SidebarResizeHandle => {
                self.resize_drag = Some(ResizeDrag::Sidebar {
                    start_x: x,
                    start_width: self.model.config.sidebar_width,
                });
            }
            FinderHitTarget::ListColumnDivider(col_idx) => {
                let column = self.layout.list_columns.get(col_idx.max(1)).map(|column| column.column);
                self.resize_drag = column.map(|column| ResizeDrag::ListColumn {
                    col_idx,
                    start_x: x,
                    start_width: self.model.config.list_column_width(column),
                });
            }
            FinderHitTarget::MillerColumnDivider(_) => {
                self.resize_drag = Some(ResizeDrag::MillerColumn {
                    start_x: x,
                    start_width: self.model.config.miller_column_width,
                });
            }
            FinderHitTarget::ScrollbarThumb => {
                if let Some(thumb) = self.layout.scrollbar_thumb {
                    self.resize_drag = Some(ResizeDrag::Scrollbar {
                        grab_offset_y: y - thumb.y,
                    });
                }
            }
            FinderHitTarget::MillerScrollbarThumb(col_idx) => {
                if let Some(thumb) = self
                    .layout
                    .miller_columns
                    .iter()
                    .find(|c| c.col_idx == col_idx)
                    .and_then(|c| c.scrollbar_thumb)
                {
                    self.resize_drag = Some(ResizeDrag::MillerScrollbar {
                        col_idx,
                        grab_offset_y: y - thumb.y,
                    });
                }
            }
            FinderHitTarget::ScrollbarTrack => {
                let track = self.layout.scrollbar_track;
                let rel = ((y - track.y) / track.height.max(1.0)).clamp(0.0, 1.0);
                self.content_scroll.jump_to(rel * self.content_scroll.max_offset);
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::CONTENT);
            }
            FinderHitTarget::IconSizeTrack => {
                self.resize_drag = Some(ResizeDrag::IconSize);
                self.size_icons_at(x);
            }
            FinderHitTarget::ToolbarDragArea => {}
            FinderHitTarget::ListRow(vis_idx) | FinderHitTarget::IconCell(vis_idx) => {
                let total = self.model.active_tab().visible_len();
                if vis_idx < total {
                    let already_selected = self.model.active_tab().selection.is_selected(vis_idx);
                    if mods.ctrl {
                        self.model.active_tab_mut().selection.toggle(vis_idx);
                    } else if mods.shift {
                        self.model
                            .active_tab_mut()
                            .selection
                            .select_range_to(vis_idx, total);
                    } else if !already_selected {
                        self.model.active_tab_mut().selection.select_only(vis_idx);
                    }
                    // Arm Drag & Drop payload (activates once pointer moves >= 5px)
                    if self.model.picker.is_some() {
                        let sel = self.model.active_tab().visible_entry(vis_idx).cloned();
                        if let Some(ref mut picker) = self.model.picker {
                            picker.sync_selection_to_name(sel.as_ref());
                        }
                    } else {
                        let paths = self.selected_paths_for_active_view();
                        if !paths.is_empty() {
                            let label = self
                                .model
                                .active_tab()
                                .visible_entry(vis_idx)
                                .map(|e| e.name.clone())
                                .unwrap_or_default();
                            let source_dir = self
                                .model
                                .active_tab()
                                .location
                                .as_dir_path()
                                .map(PathBuf::from);
                            self.model.drag = Some(DragState {
                                origin: (x, y),
                                cursor: (x, y),
                                active: false,
                                paths,
                                source_dir,
                                label,
                                copy_mode: mods.ctrl,
                                drop_target: None,
                                from_outside: false,
                            });
                        }
                    }
                    self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
                }
            }
            FinderHitTarget::MillerRow { col_idx, entry_idx } => {
                self.choose_in_column(col_idx, entry_idx, effects);
                // Arm drag for Miller column entry
                if let Some(entry) = self
                    .model
                    .active_tab()
                    .miller_columns
                    .get(col_idx)
                    .and_then(|c| c.entries.get(entry_idx))
                    .cloned()
                {
                    let source_dir = self
                        .model
                        .active_tab()
                        .miller_columns
                        .get(col_idx)
                        .map(|c| c.path.clone());
                    self.model.drag = Some(DragState {
                        origin: (x, y),
                        cursor: (x, y),
                        active: false,
                        paths: vec![entry.path],
                        source_dir,
                        label: entry.name,
                        copy_mode: mods.ctrl,
                        drop_target: None,
                        from_outside: false,
                    });
                }
            }
            FinderHitTarget::StatusActionButton => {
                self.activate_status_action(effects);
            }
            // The gallery always has a file to show.
            FinderHitTarget::ContentEmpty | FinderHitTarget::GalleryStage if self.layout.gallery.is_some() => {}
            FinderHitTarget::ContentEmpty | FinderHitTarget::MillerColumnBg(_) => {
                self.model.active_tab_mut().selection.clear();
                if matches!(self.model.config.view_mode, ViewMode::List | ViewMode::Icons) {
                    self.marquee_drag = Some(MarqueeDrag {
                        origin: (x, y),
                        current: (x, y),
                    });
                }
                self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
            }
            _ => {}
        }
    }

    fn activate_status_action(&mut self, effects: &mut Vec<FinderEffect>) {
        if self.model.active_tab().load_error.is_some() {
            self.reload_active_tab(effects);
        } else if self.model.active_tab().is_loading {
            // Cancel active connecting view immediately without freezing anything.
            if self.model.active_tab().can_go_back() {
                self.navigate_back(effects);
            } else {
                let tab = self.model.active_tab_mut();
                tab.is_loading = false;
                tab.loading_message = None;
                tab.load_error = Some(finder_strings().connection_canceled.to_string());
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
            }
        }
    }

    /// Runs the action for a button/control that confirms on pointer release when the pointer
    /// is still over the pressed control.
    fn activate_release_target(
        &mut self,
        hit: FinderHitTarget,
        x: f32,
        _y: f32,
        effects: &mut Vec<FinderEffect>,
    ) {
        match hit {
            FinderHitTarget::BatchRenameScrim | FinderHitTarget::BatchRenameCancel => {
                self.close_batch_rename();
            }
            FinderHitTarget::BatchRenameConfirm => {
                self.commit_batch_rename(effects);
            }
            FinderHitTarget::BatchRenameMode(mode) => {
                if let Some(br) = self.model.batch_rename.as_mut() {
                    br.set_mode(mode);
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::FULL);
                }
            }
            FinderHitTarget::BatchRenamePosition(pos) => {
                if let Some(br) = self.model.batch_rename.as_mut() {
                    br.position = pos;
                    self.mark_dirty(DirtyRegion::FULL);
                }
            }
            FinderHitTarget::GoToFolderScrim => {
                self.close_go_to_folder();
            }
            FinderHitTarget::GoToFolderGoButton => {
                self.submit_go_to_folder(effects);
            }
            FinderHitTarget::GoToFolderSuggestion(idx) => {
                if let Some(path) = self
                    .model
                    .go_to_folder
                    .as_ref()
                    .and_then(|g| g.suggestions.get(idx))
                    .cloned()
                {
                    let input = path.to_string_lossy().to_string();
                    effects.push(FinderEffect::SubmitGoToFolder { input });
                }
            }
            FinderHitTarget::PathBarSegment(seg_idx) => {
                if let Some(seg) =
                    path_breadcrumbs(&self.model.active_tab().location, &self.model.drives)
                        .into_iter()
                        .nth(seg_idx)
                {
                    self.navigate_to(seg.location, effects);
                }
            }
            FinderHitTarget::QuickLookClose | FinderHitTarget::QuickLookScrim => {
                self.model.quick_look = None;
                self.recompute_layout();
                self.snap_sidebar_physics();
                self.mark_dirty(DirtyRegion::FULL);
            }
            FinderHitTarget::QuickLookOpen => {
                if let Some(ql) = self.model.quick_look.take() {
                    if self.model.picker.is_some() {
                        self.activate_entry(&ql.entry, effects);
                    } else {
                        effects.push(FinderEffect::OpenPath(ql.entry.path));
                    }
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::FULL);
                }
            }
            FinderHitTarget::QuickLookCopyPath => {
                if let Some(ref ql) = self.model.quick_look {
                    let text = ql.entry.path.to_string_lossy().into_owned();
                    let notice = finder_strings().path_copied.to_string();
                    self.model.active_tab_mut().status_notice = Some(notice.clone());
                    effects.push(FinderEffect::CopyTextToClipboard { text, notice });
                    self.mark_dirty(DirtyRegion::FULL);
                }
            }
            FinderHitTarget::QuickLookPrevPage => {
                self.step_quick_look_pdf_page(-1, effects);
            }
            FinderHitTarget::QuickLookNextPage => {
                self.step_quick_look_pdf_page(1, effects);
            }
            FinderHitTarget::InspectorTagDot(idx) => {
                if let Some(&color) = TagColor::ALL.get(idx) {
                    let paths = self.selected_paths_for_active_view();
                    if !paths.is_empty() && !has_trash(&paths) {
                        for p in &paths {
                            self.model.tag_store.toggle_tag(p, color);
                        }
                        self.model.refresh_entry_tags();
                        self.mark_dirty(DirtyRegion::CONTENT);
                        effects.push(FinderEffect::SaveTags);
                    }
                }
            }
            FinderHitTarget::InspectorAction(kind) => {
                self.trigger_inspector_action(kind, effects);
            }
            FinderHitTarget::SidebarItem {
                section_idx,
                item_idx,
            } => {
                if let Some(loc) = self
                    .model
                    .sidebar_sections
                    .get(section_idx)
                    .and_then(|s| s.items.get(item_idx))
                    .map(|it| it.location.clone())
                {
                    self.navigate_to(loc, effects);
                }
            }
            FinderHitTarget::SidebarSection(section_idx) => self.fold_section(section_idx, effects),
            FinderHitTarget::SidebarEject { section_idx, item_idx } => {
                let sections = &self.model.sidebar_sections;
                let item = sections.get(section_idx).and_then(|section| section.items.get(item_idx));
                if let Some(root) = item.and_then(|item| item.location.as_dir_path()).map(PathBuf::from) {
                    self.eject(root, effects);
                }
            }
            FinderHitTarget::ToolbarBack => {
                self.navigate_back(effects);
            }
            FinderHitTarget::ToolbarForward => {
                self.navigate_forward(effects);
            }
            FinderHitTarget::ToolbarViewIcons => {
                self.switch_view_mode(ViewMode::Icons, effects);
            }
            FinderHitTarget::ToolbarViewList => {
                self.switch_view_mode(ViewMode::List, effects);
            }
            FinderHitTarget::ToolbarViewColumns => {
                self.switch_view_mode(ViewMode::Columns, effects);
            }
            FinderHitTarget::ToolbarViewGallery => {
                self.switch_view_mode(ViewMode::Gallery, effects);
            }
            FinderHitTarget::ToolbarActionShare => {
                if let Some(entry) = self
                    .model
                    .active_tab()
                    .active_entry_for_view(self.model.config.view_mode)
                {
                    effects.push(FinderEffect::OpenPath(entry.path.clone()));
                }
            }
            FinderHitTarget::ToolbarActionTag => {
                let selected = self.selected_paths_for_active_view();
                let active_tags = selected
                    .first()
                    .map(|p| self.model.tag_store.tags_for(p))
                    .unwrap_or_default();
                effects.push(FinderEffect::ShowContextMenu {
                    kind: ContextMenuKind::ToolbarTags {
                        paths: selected,
                        active_tags,
                    },
                    window_x: x,
                    window_y: self.layout.toolbar.action_pill.bottom() + 4.0,
                });
            }
            FinderHitTarget::ToolbarActionMore => {
                effects.push(FinderEffect::ShowContextMenu {
                    kind: self.toolbar_more(),
                    window_x: x,
                    window_y: self.layout.toolbar.action_pill.bottom() + 4.0,
                });
            }
            FinderHitTarget::ToolbarSearch => {
                self.model.active_tab_mut().search_active = true;
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::TOOLBAR);
            }
            FinderHitTarget::ToolbarSearchClear => {
                self.clear_search(effects);
            }
            FinderHitTarget::TabItem(idx)
                if idx < self.model.tabs.len() && idx != self.model.active_tab =>
            {
                self.model.active_tab = idx;
                self.pending_scroll_restore = None;
                self.pending_selection_restore = None;
                self.content_scroll.jump_to(0.0);
                self.recompute_layout();
                self.snap_sidebar_physics();
                self.mark_dirty(DirtyRegion::FULL);
            }
            FinderHitTarget::TabClose(idx) if self.model.close_tab(idx) => {
                self.recompute_layout();
                self.snap_sidebar_physics();
                self.mark_dirty(DirtyRegion::FULL);
            }
            FinderHitTarget::StripButton(deed) => self.press_the_strip(deed, effects),
            FinderHitTarget::NewTabButton => {
                let loc = self.model.active_tab().location.clone();
                let tab_idx = self.model.open_new_tab(loc.clone());
                let tab_id = self.model.tabs[tab_idx].id;
                effects.push(FinderEffect::LoadLocation {
                    tab_id,
                    location: loc,
                });
                self.recompute_layout();
                self.snap_sidebar_physics();
                self.mark_dirty(DirtyRegion::FULL);
            }
            FinderHitTarget::ListColumnHeader(col) => {
                self.select_sort_column(col, effects);
            }
            FinderHitTarget::StatusActionButton => {
                self.activate_status_action(effects);
            }
            FinderHitTarget::PickerCancel => {
                effects.push(FinderEffect::PickerCancel);
            }
            FinderHitTarget::PickerConfirm => {
                self.confirm_picker(effects);
            }
            FinderHitTarget::PickerNewFolder => {
                if let Some(dir) = self
                    .model
                    .active_tab()
                    .location
                    .as_dir_path()
                    .map(PathBuf::from)
                {
                    effects.push(FinderEffect::CreateFolder { parent: dir });
                }
            }
            FinderHitTarget::PickerFilter => {
                if let Some(btn) = self.layout.picker_footer.and_then(|footer| footer.filter_btn) {
                    effects.push(FinderEffect::ShowContextMenu {
                        kind: ContextMenuKind::PickerFilters,
                        window_x: btn.x,
                        window_y: btn.y,
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_pointer_up(
        &mut self,
        x: f32,
        y: f32,
        button: MouseButton,
        mods: Modifiers,
        effects: &mut Vec<FinderEffect>,
    ) {
        if button != MouseButton::Left {
            return;
        }
        let was_pressed = std::mem::replace(&mut self.pressed, FinderHitTarget::None);
        if self.view_glide.set_held(false) {
            self.mark_dirty(DirtyRegion::TOOLBAR);
        }
        if was_pressed != FinderHitTarget::None {
            self.mark_dirty(region_for_hit(was_pressed));
        }
        if self.chrome.is_capturing() {
            let upd = self.chrome.on_pointer_up(&self.layout.traffic_lights, x, y);
            if upd.dirty {
                self.chrome_anim.sync_targets(&self.chrome);
                self.mark_dirty(DirtyRegion::TRAFFIC_LIGHTS);
            }
            if let Some(action) = upd.action {
                match action {
                    ChromeAction::Close => effects.push(FinderEffect::CloseWindow),
                    ChromeAction::Minimize => effects.push(FinderEffect::MinimizeWindow),
                    ChromeAction::ToggleMaximize => {
                        effects.push(FinderEffect::ToggleMaximizeWindow);
                    }
                }
            }
            return;
        }
        if self.resize_drag.take().is_some() {
            effects.push(FinderEffect::SaveConfig);
            return;
        }
        if self.marquee_drag.take().is_some() {
            self.marquee_rect = None;
            self.mark_dirty(DirtyRegion::CONTENT);
            return;
        }
        let name = self.pressed_name.take();
        if let Some(drag) = self.model.drag.take() {
            if !drag.active {
                self.wait = name.map(|path| Wait { then: Later::Rename(path), left: RENAME_DELAY });
            } else {
                self.wait = None;
            }
            if drag.active {
                if let Some(target) = drag.drop_target {
                    let dst = target.destination_dir().to_path_buf();
                    let is_same_dir = drag.source_dir.as_deref() == Some(dst.as_path());
                    let is_self_drop = drag.paths.iter().any(|p| p == &dst);
                    if target.is_the_trash() {
                        match drag.paths.as_slice() {
                            [disk] if disk.parent().is_none() => self.eject(disk.clone(), effects),
                            _ => effects.push(FinderEffect::TrashItems(drag.paths)),
                        }
                    } else if has_trash(&drag.paths) {
                        effects.push(FinderEffect::PutBack { files: drag.paths, into: Some(dst) });
                    } else if !is_self_drop && (!is_same_dir || drag.copy_mode) {
                        if drag.copy_mode {
                            effects.push(FinderEffect::CopyItems {
                                sources: drag.paths,
                                dst_dir: dst,
                            });
                        } else {
                            effects.push(FinderEffect::MoveItems {
                                sources: drag.paths,
                                dst_dir: dst,
                            });
                        }
                    }
                }
                self.mark_dirty(DirtyRegion::FULL);
            } else if !mods.ctrl && !mods.shift {
                // Click without drag on an already-selected multi-selection collapses to that single item.
                let hit = hit_test(&self.layout, x, y);
                if let FinderHitTarget::ListRow(vis_idx) | FinderHitTarget::IconCell(vis_idx) = hit
                    && self.model.active_tab().selection.len() > 1
                {
                    self.model.active_tab_mut().selection.select_only(vis_idx);
                    self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
                }
            }
        }
        if was_pressed != FinderHitTarget::None
            && is_release_activated(was_pressed)
            && hit_test(&self.layout, x, y) == was_pressed
        {
            self.activate_release_target(was_pressed, x, y, effects);
        }
    }

    /// What is shown large in the gallery is the chosen file, as its picture in the row is.
    fn through_the_stage(&self, hit: FinderHitTarget) -> FinderHitTarget {
        match (hit, self.model.active_tab().selection.primary_index()) {
            (FinderHitTarget::GalleryStage, Some(chosen)) => FinderHitTarget::IconCell(chosen),
            _ => hit,
        }
    }

    /// Has the gallery show the chosen file, the first one with none chosen. Returns the file
    /// when what is in it has to be read.
    pub fn follow_gallery(&mut self) -> Option<FileEntry> {
        if self.model.config.view_mode != ViewMode::Gallery {
            self.model.gallery = None;
            return None;
        }
        let tab = self.model.active_tab_mut();
        if tab.selection.is_empty() && tab.visible_len() > 0 {
            tab.selection.select_only(0);
            self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
        }
        let chosen = self.model.active_tab().active_entry_for_view(ViewMode::Gallery);
        let shown = self.model.gallery.as_ref().map(|shown| &shown.entry);
        let is_the_same = |a: &FileEntry, b: &FileEntry| {
            a.path == b.path && a.modified_unix_secs == b.modified_unix_secs && a.size_bytes == b.size_bytes
        };
        match (chosen, shown) {
            (Some(chosen), Some(shown)) if is_the_same(chosen, shown) => return None,
            (None, None) => return None,
            _ => {}
        }
        let chosen = chosen.cloned();
        self.model.gallery = chosen.clone().map(|entry| QuickLookState {
            entry,
            content: QuickLookContent::Loading,
            scroll_y: 0.0,
        });
        self.mark_dirty(DirtyRegion::CONTENT);
        chosen
    }

    fn handle_double_click(
        &mut self,
        x: f32,
        y: f32,
        _mods: Modifiers,
        effects: &mut Vec<FinderEffect>,
    ) {
        let hit = self.through_the_stage(hit_test(&self.layout, x, y));
        match hit {
            FinderHitTarget::ToolbarDragArea => {
                effects.push(FinderEffect::ToggleMaximizeWindow);
            }
            FinderHitTarget::ListRow(vis_idx) | FinderHitTarget::IconCell(vis_idx) => {
                if let Some(entry) = self.model.active_tab().visible_entry(vis_idx).cloned() {
                    self.activate_entry(&entry, effects);
                }
            }
            FinderHitTarget::MillerRow { col_idx, entry_idx } => {
                if let Some(entry) = self
                    .model
                    .active_tab()
                    .miller_columns
                    .get(col_idx)
                    .and_then(|c| c.entries.get(entry_idx))
                    .cloned()
                {
                    if entry.is_dir {
                        self.navigate_to(FinderLocation::Directory(entry.path), effects);
                    } else if self.model.picker.is_some() {
                        self.activate_entry(&entry, effects);
                    } else {
                        effects.push(FinderEffect::OpenPath(entry.path));
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_right_click(
        &mut self,
        hit: FinderHitTarget,
        x: f32,
        y: f32,
        effects: &mut Vec<FinderEffect>,
    ) {
        match hit {
            FinderHitTarget::ListRow(vis_idx) | FinderHitTarget::IconCell(vis_idx) => {
                if !self.model.active_tab().selection.is_selected(vis_idx) {
                    self.model.active_tab_mut().selection.select_only(vis_idx);
                    self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
                }
                let selected = self.model.active_tab().selected_entries();
                let paths: Vec<PathBuf> = selected.iter().map(|e| e.path.clone()).collect();
                let is_single_dir = selected.len() == 1 && selected[0].is_dir;
                let active_tags = paths
                    .first()
                    .map(|p| self.model.tag_store.tags_for(p))
                    .unwrap_or_default();
                effects.push(FinderEffect::ShowContextMenu {
                    kind: ContextMenuKind::Item {
                        paths,
                        is_single_dir,
                        active_tags,
                    },
                    window_x: x,
                    window_y: y,
                });
            }
            FinderHitTarget::MillerRow { col_idx, entry_idx } => {
                if let Some(entry) = self
                    .model
                    .active_tab()
                    .miller_columns
                    .get(col_idx)
                    .and_then(|c| c.entries.get(entry_idx))
                    .cloned()
                {
                    let active_tags = self.model.tag_store.tags_for(&entry.path);
                    effects.push(FinderEffect::ShowContextMenu {
                        kind: ContextMenuKind::Item {
                            paths: vec![entry.path],
                            is_single_dir: entry.is_dir,
                            active_tags,
                        },
                        window_x: x,
                        window_y: y,
                    });
                }
            }
            FinderHitTarget::SidebarItem { section_idx, item_idx }
            | FinderHitTarget::SidebarEject { section_idx, item_idx } => {
                let item = self.model.sidebar_sections.get(section_idx).and_then(|s| s.items.get(item_idx));
                let kind = item.and_then(|item| match &item.location {
                    FinderLocation::Search { root, query, filter } => {
                        let search = SavedSearch { root: root.clone(), query: query.clone(), filter: *filter };
                        let at = self.model.config.saved_searches.iter().position(|one| *one == search)?;
                        Some(ContextMenuKind::SavedSearch { at: u8::try_from(at).ok()? })
                    }
                    FinderLocation::Trash => Some(ContextMenuKind::SidebarTrash),
                    location => {
                        let path = location.as_dir_path()?.to_path_buf();
                        Some(ContextMenuKind::SidebarFavorite { path })
                    }
                });
                if let Some(kind) = kind {
                    effects.push(FinderEffect::ShowContextMenu { kind, window_x: x, window_y: y });
                }
            }
            FinderHitTarget::PathBarSegment(seg_idx) => {
                if let Some(seg) =
                    path_breadcrumbs(&self.model.active_tab().location, &self.model.drives)
                        .into_iter()
                        .nth(seg_idx)
                    && let Some(dir) = seg.location.as_dir_path().map(PathBuf::from)
                {
                    effects.push(FinderEffect::ShowContextMenu {
                        kind: ContextMenuKind::PathBarSegment { dir },
                        window_x: x,
                        window_y: y,
                    });
                }
            }
            FinderHitTarget::ContentEmpty | FinderHitTarget::MillerColumnBg(_) => {
                let dir = self
                    .model
                    .active_tab()
                    .location
                    .as_dir_path()
                    .map(PathBuf::from);
                effects.push(FinderEffect::ShowContextMenu {
                    kind: ContextMenuKind::Background { dir },
                    window_x: x,
                    window_y: y,
                });
            }
            _ => {}
        }
    }

    fn handle_wheel(
        &mut self,
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        mods: Modifiers,
        effects: &mut Vec<FinderEffect>,
    ) {
        // Ctrl+Scroll zooms folder/file items without scaling window chrome or scrolling content.
        if mods.ctrl && delta_y.abs() > 0.0 {
            self.adjust_user_zoom(delta_y.signum() * 0.1, effects);
            return;
        }

        let ui_scale = self.effective_scale();
        let content_scale = self.content_scale();

        // Quick Look text scrolling
        if let Some(ref mut ql) = self.model.quick_look {
            if let QuickLookContent::Text { ref lines, .. } = ql.content {
                let max_scroll = ((lines.len() as f32) * 18.0 * ui_scale - 240.0).max(0.0);
                ql.scroll_y = (ql.scroll_y - delta_y * 48.0).clamp(0.0, max_scroll);
                self.mark_dirty(DirtyRegion::FULL);
            }
            return;
        }

        if self.layout.sidebar_rect.contains(x, y) {
            self.sidebar_scroll.scroll_by(-delta_y * 46.0 * ui_scale);
            self.mark_dirty(DirtyRegion::SIDEBAR);
            return;
        }

        if self.model.config.view_mode == ViewMode::Columns {
            if mods.shift || delta_x.abs() > 0.01 {
                let dx = if delta_x.abs() > 0.01 { delta_x } else { -delta_y };
                self.miller_scroll_x.scroll_by(dx * 68.0 * ui_scale);
                return;
            }
            // Scroll the Miller column under the cursor directly
            if let Some(under) = self.layout.miller_columns.iter().find(|column| column.rect.contains(x, y))
                && let Some(col) = self.model.active_tab_mut().miller_columns.get_mut(under.col_idx)
            {
                col.scroll.scroll_by(-delta_y * 54.0 * content_scale);
                let bar = scrollbar_strip(under.rect, ui_scale);
                self.mark_content_part(bar);
            }
            return;
        }

        if let Some(gallery) = self.layout.gallery {
            if let Some(shown) = &mut self.model.gallery
                && let QuickLookContent::Text { lines, .. } = &shown.content
                && gallery.stage.contains(x, y)
            {
                let most = (lines.len() as f32 * 18.0 * ui_scale - gallery.stage.height * 0.8).max(0.0);
                shown.scroll_y = (shown.scroll_y - delta_y * 48.0).clamp(0.0, most);
                self.mark_content_part(gallery.stage);
                return;
            }
            let along = if delta_x.abs() > 0.01 { delta_x } else { -delta_y };
            self.miller_scroll_x.scroll_by(along * 68.0 * ui_scale);
            self.mark_content_part(scrollbar_strip_below(gallery.strip, ui_scale));
            return;
        }

        // The files go at the next frame: for now the scrollbar shows.
        self.content_scroll.scroll_by(-delta_y * 68.0 * content_scale);
        self.mark_content_part(scrollbar_strip(self.layout.content_viewport, ui_scale));
    }

    fn handle_key_down(&mut self, key: KeyCode, mods: Modifiers, effects: &mut Vec<FinderEffect>) {
        // 0a. Batch Rename modal captures keys first
        if self.model.batch_rename.is_some() {
            match key {
                KeyCode::Escape => {
                    self.close_batch_rename();
                    return;
                }
                KeyCode::Enter => {
                    self.commit_batch_rename(effects);
                    return;
                }
                KeyCode::Tab => {
                    if let Some(br) = self.model.batch_rename.as_mut() {
                        br.toggle_field();
                    }
                }
                _ => {
                    if let Some(br) = self.model.batch_rename.as_mut() {
                        match route_field_key(br.active_field_mut(), key, mods) {
                            FieldKeyOutcome::Copy(text) => {
                                effects.push(FinderEffect::SetClipboardText(text));
                            }
                            FieldKeyOutcome::Paste => {
                                effects.push(FinderEffect::PasteClipboardText);
                            }
                            FieldKeyOutcome::Ignored | FieldKeyOutcome::Kept
                            | FieldKeyOutcome::Moved | FieldKeyOutcome::Edited => {}
                        }
                    }
                }
            }
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
            return;
        }

        // 0b. Go to Folder modal sheet captures keys next
        if self.model.go_to_folder.is_some() {
            let mut query_completions = false;
            match key {
                KeyCode::Escape => {
                    self.close_go_to_folder();
                    return;
                }
                KeyCode::Enter => {
                    self.submit_go_to_folder(effects);
                    return;
                }
                KeyCode::Tab => {
                    if let Some(gtf) = self.model.go_to_folder.as_mut()
                        && gtf.accept_suggestion()
                    {
                        query_completions = true;
                    }
                }
                KeyCode::Up => {
                    if let Some(gtf) = self.model.go_to_folder.as_mut() {
                        gtf.move_suggestion(-1);
                    }
                }
                KeyCode::Down => {
                    if let Some(gtf) = self.model.go_to_folder.as_mut() {
                        gtf.move_suggestion(1);
                    }
                }
                _ => {
                    let mut copied = None;
                    let mut paste = false;
                    if let Some(gtf) = self.model.go_to_folder.as_mut() {
                        match route_field_key(&mut gtf.field, key, mods) {
                            FieldKeyOutcome::Copy(text) => copied = Some(text),
                            FieldKeyOutcome::Paste => paste = true,
                            FieldKeyOutcome::Edited => {
                                gtf.error = None;
                                gtf.selected_suggestion = None;
                                query_completions = true;
                            }
                            FieldKeyOutcome::Kept | FieldKeyOutcome::Moved
                            | FieldKeyOutcome::Ignored => {}
                        }
                    }
                    if let Some(text) = copied {
                        effects.push(FinderEffect::SetClipboardText(text));
                    }
                    if paste {
                        effects.push(FinderEffect::PasteClipboardText);
                    }
                }
            }
            if query_completions && let Some(ref gtf) = self.model.go_to_folder {
                effects.push(FinderEffect::QueryPathCompletions {
                    input: gtf.text().to_string(),
                });
            }
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
            return;
        }

        // 1. Inline rename captures keys first
        if self.model.rename.is_some() {
            match key {
                KeyCode::Enter => self.commit_rename(effects),
                KeyCode::Escape => {
                    self.model.rename = None;
                    self.mark_dirty(DirtyRegion::CONTENT);
                }
                _ => {
                    let mut copied = None;
                    let mut paste = false;
                    if let Some(r) = self.model.rename.as_mut() {
                        match route_field_key(&mut r.field, key, mods) {
                            FieldKeyOutcome::Copy(text) => copied = Some(text),
                            FieldKeyOutcome::Paste => paste = true,
                            FieldKeyOutcome::Edited | FieldKeyOutcome::Moved
                            | FieldKeyOutcome::Kept | FieldKeyOutcome::Ignored => {}
                        }
                    }
                    if let Some(text) = copied {
                        effects.push(FinderEffect::SetClipboardText(text));
                    }
                    if paste {
                        effects.push(FinderEffect::PasteClipboardText);
                    }
                    self.mark_dirty(DirtyRegion::CONTENT);
                }
            }
            return;
        }

        // 2. Active search bar captures all keys while focused
        if self.model.active_tab().search_active {
            match key {
                KeyCode::Escape => {
                    self.clear_search(effects);
                    return;
                }
                KeyCode::Enter => {
                    let query = self.model.active_tab().search_query.text().trim().to_string();
                    if !query.is_empty() {
                        let root = self.current_search_root();
                        let tab = self.model.active_tab_mut();
                        let filter = match tab.location {
                            FinderLocation::Search { filter, .. } => filter,
                            _ => SearchFilter::default(),
                        };
                        tab.search_active = false;
                        tab.search_home = (!root.as_os_str().is_empty()).then(|| root.clone());
                        let location = FinderLocation::Search { root, query, filter };
                        tab.navigate_to(location.clone());
                        let tab_id = tab.id;
                        self.content_scroll.jump_to(0.0);
                        effects.push(FinderEffect::LoadLocation { tab_id, location });
                        self.recompute_layout();
                        self.mark_dirty(DirtyRegion::FULL);
                    }
                    return;
                }
                _ => {
                    let mut copied = None;
                    let mut paste = false;
                    let mut edited = false;
                    {
                        let tab = self.model.active_tab_mut();
                        match route_field_key(&mut tab.search_query, key, mods) {
                            FieldKeyOutcome::Copy(text) => copied = Some(text),
                            FieldKeyOutcome::Paste => paste = true,
                            FieldKeyOutcome::Edited => {
                                edited = true;
                                tab.rebuild_visible_indices();
                            }
                            FieldKeyOutcome::Kept | FieldKeyOutcome::Moved
                            | FieldKeyOutcome::Ignored => {}
                        }
                    }
                    if let Some(text) = copied {
                        effects.push(FinderEffect::SetClipboardText(text));
                    }
                    if paste {
                        effects.push(FinderEffect::PasteClipboardText);
                    }
                    if edited {
                        self.content_scroll.jump_to(0.0);
                        self.recompute_layout();
                    }
                    self.mark_dirty(
                        DirtyRegion::TOOLBAR
                            .union(DirtyRegion::CONTENT)
                            .union(DirtyRegion::STATUS),
                    );
                    return;
                }
            }
        }

        // 3. Quick Look overlay owns the keyboard while open (canonical shortcuts shared with Desktop QL).
        if self.model.quick_look.is_some() {
            match key {
                KeyCode::Escape | KeyCode::Space => {
                    self.model.quick_look = None;
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::FULL);
                }
                KeyCode::Char('w') | KeyCode::Char('W') if mods.ctrl => {
                    self.model.quick_look = None;
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::FULL);
                }
                KeyCode::Enter => {
                    if let Some(ql) = self.model.quick_look.take() {
                        self.activate_entry(&ql.entry, effects);
                    }
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::FULL);
                }
                KeyCode::Left | KeyCode::Right => {
                    let delta = if key == KeyCode::Left { -1 } else { 1 };
                    self.move_selection_linear(delta, false, effects);
                    if let Some(entry) = self
                        .model
                        .active_tab()
                        .active_entry_for_view(self.model.config.view_mode)
                        .cloned()
                    {
                        self.open_quick_look_for(entry, effects);
                    }
                }
                KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                    let forward = matches!(key, KeyCode::Down | KeyCode::PageDown);
                    let is_pdf = self
                        .model
                        .quick_look
                        .as_ref()
                        .is_some_and(|ql| matches!(ql.content, QuickLookContent::PdfPage { .. }));
                    if is_pdf {
                        self.step_quick_look_pdf_page(if forward { 1 } else { -1 }, effects);
                    } else if let Some(ref mut ql) = self.model.quick_look
                        && let QuickLookContent::Text { ref lines, .. } = ql.content
                    {
                        let lines_step = if matches!(key, KeyCode::PageUp | KeyCode::PageDown) {
                            20.0
                        } else {
                            3.0
                        };
                        let by = (if forward { lines_step } else { -lines_step })
                            * 18.0
                            * self.dpi_scale;
                        let max_scroll =
                            (lines.len() as f32 * 18.0 * self.dpi_scale - 300.0 * self.dpi_scale)
                                .max(0.0);
                        ql.scroll_y = (ql.scroll_y + by).clamp(0.0, max_scroll);
                        self.mark_dirty(DirtyRegion::FULL);
                    }
                }
                _ => {}
            }
            return;
        }

        // 3b. Modal Picker Save filename field owns typing & Enter/Escape/Tab when focused.
        if self
            .model
            .picker
            .as_ref()
            .is_some_and(|p| p.mode == PickerMode::SaveFile && p.name_focused)
        {
            match key {
                KeyCode::Escape => {
                    effects.push(FinderEffect::PickerCancel);
                    return;
                }
                KeyCode::Enter => {
                    self.confirm_picker(effects);
                    return;
                }
                KeyCode::Tab => {
                    if let Some(ref mut p) = self.model.picker {
                        p.name_focused = false;
                    }
                    self.mark_dirty(DirtyRegion::STATUS);
                    return;
                }
                _ => {
                    let mut copied = None;
                    let mut paste = false;
                    let mut handled = false;
                    if let Some(ref mut p) = self.model.picker {
                        match route_field_key(&mut p.name_field, key, mods) {
                            FieldKeyOutcome::Copy(text) => {
                                copied = Some(text);
                                handled = true;
                            }
                            FieldKeyOutcome::Paste => {
                                paste = true;
                                handled = true;
                            }
                            FieldKeyOutcome::Edited => {
                                p.validation_error = None;
                                handled = true;
                            }
                            FieldKeyOutcome::Kept | FieldKeyOutcome::Moved => {
                                handled = true;
                            }
                            FieldKeyOutcome::Ignored => {}
                        }
                    }
                    if let Some(text) = copied {
                        effects.push(FinderEffect::SetClipboardText(text));
                    }
                    if paste {
                        effects.push(FinderEffect::PasteClipboardText);
                    }
                    if handled {
                        self.recompute_layout();
                        self.mark_dirty(DirtyRegion::STATUS);
                        return;
                    }
                }
            }
        }

        // 4. Global Finder shortcuts
        match key {
            KeyCode::BrowserBack => {
                self.navigate_back(effects);
                return;
            }
            KeyCode::BrowserForward => {
                self.navigate_forward(effects);
                return;
            }
            _ => {}
        }

        if let Some(command) = self.command_for(key, mods) {
            effects.push(FinderEffect::Run(command));
            return;
        }

        if mods.alt && !mods.ctrl {
            match key {
                KeyCode::Left => {
                    self.navigate_back(effects);
                    return;
                }
                KeyCode::Right => {
                    self.navigate_forward(effects);
                    return;
                }
                KeyCode::Up => {
                    self.navigate_up(effects);
                    return;
                }
                _ => {}
            }
        }

        if mods.ctrl {
            match key {
                KeyCode::Char('[') => {
                    self.navigate_back(effects);
                    return;
                }
                KeyCode::Char(']') => {
                    self.navigate_forward(effects);
                    return;
                }
                KeyCode::Char('g') | KeyCode::Char('G') if mods.shift => {
                    self.open_go_to_folder(effects);
                    return;
                }
                KeyCode::Char('l') | KeyCode::Char('L') => {
                    self.open_go_to_folder(effects);
                    return;
                }
                KeyCode::Char('p') | KeyCode::Char('P') if mods.shift => {
                    self.toggle_path_bar(effects);
                    return;
                }
                KeyCode::Char('i') | KeyCode::Char('I') if mods.shift => {
                    self.toggle_preview_pane(effects);
                    return;
                }
                KeyCode::Char('c') | KeyCode::Char('C') if mods.alt => {
                    self.copy_selected_paths_as_text(effects);
                    return;
                }
                KeyCode::Char('z') | KeyCode::Char('Z') if mods.shift => {
                    self.request_redo(effects);
                    return;
                }
                KeyCode::Char('z') | KeyCode::Char('Z') => {
                    self.request_undo(effects);
                    return;
                }
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.request_redo(effects);
                    return;
                }
                KeyCode::Char('d') | KeyCode::Char('D') => {
                    self.duplicate_selected(effects);
                    return;
                }
                KeyCode::Char('f') | KeyCode::Char('F') => {
                    self.model.active_tab_mut().search_active = true;
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::TOOLBAR);
                    return;
                }
                KeyCode::Char('a') | KeyCode::Char('A') => {
                    let n = self.model.active_tab().visible_len();
                    self.model.active_tab_mut().selection.select_all(n);
                    self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
                    return;
                }
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    let paths = self.selected_paths_for_active_view();
                    if !paths.is_empty() {
                        effects.push(FinderEffect::CopyToClipboard(paths));
                    }
                    return;
                }
                KeyCode::Char('x') | KeyCode::Char('X') => {
                    let paths = self.selected_paths_for_active_view();
                    if !paths.is_empty() {
                        effects.push(FinderEffect::CutToClipboard(paths));
                    }
                    return;
                }
                KeyCode::Char('v') | KeyCode::Char('V') => {
                    if let Some(dst) = self.current_writable_dir() {
                        effects.push(FinderEffect::PasteFromClipboard { dst_dir: dst });
                    }
                    return;
                }
                KeyCode::Char('n') | KeyCode::Char('N') if mods.shift => {
                    if let Some(parent) = self.current_writable_dir() {
                        effects.push(FinderEffect::CreateFolder { parent });
                    }
                    return;
                }
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    let loc = self.model.active_tab().location.clone();
                    self.open_tab(loc, effects);
                    return;
                }
                KeyCode::Char('w') | KeyCode::Char('W') => {
                    if self.model.close_tab(self.model.active_tab) {
                        self.recompute_layout();
                        self.mark_dirty(DirtyRegion::FULL);
                    } else {
                        effects.push(FinderEffect::CloseWindow);
                    }
                    return;
                }
                KeyCode::Tab => {
                    if self.model.tabs.len() > 1 {
                        let len = self.model.tabs.len();
                        let step = if mods.shift { len - 1 } else { 1 };
                        self.show_tab((self.model.active_tab + step) % len);
                    }
                    return;
                }
                KeyCode::Char('1') => {
                    self.switch_view_mode(ViewMode::Icons, effects);
                    return;
                }
                KeyCode::Char('2') => {
                    self.switch_view_mode(ViewMode::List, effects);
                    return;
                }
                KeyCode::Char('3') => {
                    self.switch_view_mode(ViewMode::Columns, effects);
                    return;
                }
                KeyCode::Char('4') => {
                    self.switch_view_mode(ViewMode::Gallery, effects);
                    return;
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.reload_active_tab(effects);
                    return;
                }
                KeyCode::Char('h') | KeyCode::Char('H') | KeyCode::Char('.') => {
                    self.model.config.show_hidden = !self.model.config.show_hidden;
                    effects.push(FinderEffect::SaveConfig);
                    self.reload_active_tab(effects);
                    return;
                }
                KeyCode::Char('+') | KeyCode::Char('=') => {
                    self.adjust_user_zoom(0.1, effects);
                    return;
                }
                KeyCode::Char('-') => {
                    self.adjust_user_zoom(-0.1, effects);
                    return;
                }
                KeyCode::Char('0') => {
                    self.set_user_zoom_scale(1.0, effects);
                    return;
                }
                _ => {}
            }
        }

        // 4b. Tab order & keyboard focus across Toolbar and Sidebar (when no modal/search is active)
        if !mods.ctrl && !mods.alt {
            if key == KeyCode::Tab {
                if !mods.shift
                    && self.focus == FinderFocus::Content
                    && let Some(ref mut p) = self.model.picker
                    && p.mode == PickerMode::SaveFile
                    && !p.name_focused
                {
                    p.name_focused = true;
                    self.mark_dirty(DirtyRegion::STATUS);
                    return;
                }
                self.step_focus(mods.shift);
                return;
            }
            if self.focus != FinderFocus::Content {
                match key {
                    KeyCode::Escape => {
                        self.focus = FinderFocus::Content;
                        self.mark_dirty(DirtyRegion::TOOLBAR.union(DirtyRegion::SIDEBAR));
                        return;
                    }
                    KeyCode::Enter | KeyCode::Space => {
                        self.activate_focused_control(effects);
                        return;
                    }
                    KeyCode::Up | KeyCode::Down if self.focus == FinderFocus::Sidebar => {
                        let count = self.sidebar_item_count();
                        if count > 0 {
                            self.sidebar_focus_idx = if key == KeyCode::Down {
                                (self.sidebar_focus_idx + 1) % count
                            } else {
                                (self.sidebar_focus_idx + count - 1) % count
                            };
                            self.mark_dirty(DirtyRegion::SIDEBAR);
                        }
                        return;
                    }
                    KeyCode::Right if self.focus == FinderFocus::Sidebar => {
                        self.focus = FinderFocus::Content;
                        self.mark_dirty(DirtyRegion::SIDEBAR);
                        return;
                    }
                    KeyCode::Left | KeyCode::Right
                        if matches!(
                            self.focus,
                            FinderFocus::ToolbarViewIcons
                                | FinderFocus::ToolbarViewList
                                | FinderFocus::ToolbarViewColumns
                                | FinderFocus::ToolbarViewGallery
                        ) =>
                    {
                        let modes = [
                            FinderFocus::ToolbarViewIcons,
                            FinderFocus::ToolbarViewList,
                            FinderFocus::ToolbarViewColumns,
                            FinderFocus::ToolbarViewGallery,
                        ];
                        let cur = modes.iter().position(|&m| m == self.focus).unwrap_or(0) as isize;
                        let delta = if key == KeyCode::Right { 1 } else { -1 };
                        self.focus = modes[(cur + delta).rem_euclid(modes.len() as isize) as usize];
                        self.mark_dirty(DirtyRegion::TOOLBAR);
                        return;
                    }
                    KeyCode::Left | KeyCode::Right
                        if matches!(
                            self.focus,
                            FinderFocus::ToolbarBack | FinderFocus::ToolbarForward
                        ) =>
                    {
                        let other = if self.focus == FinderFocus::ToolbarBack {
                            FinderFocus::ToolbarForward
                        } else {
                            FinderFocus::ToolbarBack
                        };
                        if self.is_focus_enabled(other) {
                            self.focus = other;
                            self.mark_dirty(DirtyRegion::TOOLBAR);
                        }
                        return;
                    }
                    _ => {}
                }
                return;
            }
        }

        // 5. Unmodified keys
        if self.model.picker.is_some() && key == KeyCode::Escape {
            effects.push(FinderEffect::PickerCancel);
            return;
        }
        match key {
            KeyCode::Space => {
                // Authentic macOS Finder behavior: if the user is mid-typeahead ("my file"),
                // Space is consumed by `CharInput(' ')` instead of opening Quick Look.
                let in_typeahead = !self.typeahead_buf.is_empty()
                    && self
                        .typeahead_last
                        .is_some_and(|t| t.elapsed().as_millis() <= 850);
                if !in_typeahead
                    && let Some(entry) = self
                        .model
                        .active_tab()
                        .active_entry_for_view(self.model.config.view_mode)
                        .cloned()
                {
                    self.open_quick_look_for(entry, effects);
                }
            }
            KeyCode::F2 => {
                if self.model.config.view_mode != ViewMode::Columns
                    && self.model.active_tab().selection.len() >= 2
                {
                    self.start_batch_rename();
                } else {
                    self.start_inline_rename();
                }
            }
            KeyCode::F5 => {
                self.reload_active_tab(effects);
            }
            KeyCode::Backspace if mods.ctrl && mods.shift => effects.push(FinderEffect::EmptyTrash),
            KeyCode::Backspace if mods.ctrl => {
                let paths = self.selected_paths_for_active_view();
                if has_trash(&paths) {
                    effects.push(FinderEffect::PutBack { files: paths, into: None });
                } else if !paths.is_empty() && !has_disk(&paths) {
                    effects.push(FinderEffect::TrashItems(paths));
                }
            }
            KeyCode::Backspace => {
                self.navigate_up(effects);
            }
            KeyCode::Delete => {
                let paths = self.selected_paths_for_active_view();
                if !paths.is_empty() && !has_disk(&paths) {
                    if mods.shift || has_trash(&paths) {
                        effects.push(FinderEffect::DeletePermanent(paths));
                    } else {
                        effects.push(FinderEffect::TrashItems(paths));
                    }
                }
            }
            KeyCode::Enter => {
                let takes_several = self.model.picker.as_ref().is_some_and(|it| it.multiple);
                if takes_several && self.model.active_tab().selected_entries().len() > 1 {
                    self.confirm_picker(effects);
                } else if let Some(entry) = self
                    .model
                    .active_tab()
                    .active_entry_for_view(self.model.config.view_mode)
                    .cloned()
                {
                    self.activate_entry(&entry, effects);
                } else if self.model.picker.is_some() {
                    self.confirm_picker(effects);
                }
            }
            KeyCode::Up => {
                self.clear_typeahead();
                self.move_selection_linear(self.row_step(false), mods.shift, effects);
            }
            KeyCode::Down => {
                self.clear_typeahead();
                self.move_selection_linear(self.row_step(true), mods.shift, effects);
            }
            KeyCode::Left => {
                self.clear_typeahead();
                if matches!(self.model.config.view_mode, ViewMode::Icons | ViewMode::Gallery) {
                    self.move_selection_linear(-1, mods.shift, effects);
                } else if self.model.config.view_mode == ViewMode::Columns {
                    let tab = self.model.active_tab_mut();
                    tab.active_miller_col = tab.active_miller_col.saturating_sub(1);
                    self.mark_dirty(DirtyRegion::CONTENT);
                }
            }
            KeyCode::Right => {
                self.clear_typeahead();
                if matches!(self.model.config.view_mode, ViewMode::Icons | ViewMode::Gallery) {
                    self.move_selection_linear(1, mods.shift, effects);
                } else if self.model.config.view_mode == ViewMode::Columns {
                    let tab = self.model.active_tab_mut();
                    if tab.active_miller_col + 1 < tab.miller_columns.len() {
                        tab.active_miller_col += 1;
                        if tab.miller_columns[tab.active_miller_col].selected_index.is_none()
                            && !tab.miller_columns[tab.active_miller_col].entries.is_empty()
                        {
                            let col_idx = tab.active_miller_col;
                            let tab_id = tab.id;
                            if let Some(dir) = tab.select_miller_entry(col_idx, 0) {
                                effects.push(FinderEffect::LoadMillerColumn {
                                    tab_id,
                                    col_idx: col_idx + 1,
                                    dir,
                                });
                            }
                        }
                        self.recompute_layout();
                        self.mark_dirty(DirtyRegion::CONTENT);
                    }
                }
            }
            KeyCode::Home if self.model.active_tab().visible_len() > 0 => {
                self.model.active_tab_mut().selection.select_only(0);
                self.scroll_to_file(0);
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
            }
            KeyCode::End => {
                let n = self.model.active_tab().visible_len();
                if n > 0 {
                    self.model.active_tab_mut().selection.select_only(n - 1);
                    self.scroll_to_file(n - 1);
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
                }
            }
            KeyCode::PageUp => self.move_selection_linear(-12, mods.shift, effects),
            KeyCode::PageDown => self.move_selection_linear(12, mods.shift, effects),
            KeyCode::Escape => {
                self.clear_typeahead();
                self.model.active_tab_mut().selection.clear();
                self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
            }
            _ => {}
        }
    }

    fn clear_typeahead(&mut self) {
        self.typeahead_buf.clear();
        self.typeahead_last = None;
    }

    /// Selects a sort column for the active folder (toggling Asc/Desc if already active,
    /// defaulting to Desc for DateAdded/Modified/Size and Asc for Name/Kind), persists it per folder,
    /// and re-sorts immediately.
    pub fn select_sort_column(
        &mut self,
        col: finder_core::SortColumn,
        effects: &mut Vec<FinderEffect>,
    ) {
        let loc = self.model.active_tab().location.clone();
        let (cur_col, cur_order) = self.model.config.sort_for_location(&loc);
        let next_order = if cur_col == col {
            cur_order.toggled()
        } else if matches!(
            col,
            finder_core::SortColumn::DateAdded
                | finder_core::SortColumn::LastOpened
                | finder_core::SortColumn::Modified
                | finder_core::SortColumn::Size
        ) {
            finder_core::SortOrder::Desc
        } else {
            finder_core::SortOrder::Asc
        };
        self.model.config.set_sort_for_location(&loc, col, next_order);
        let folders_first = self.model.config.folders_first;
        self.model
            .active_tab_mut()
            .resort(col, next_order, folders_first);
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::CONTENT);
        effects.push(FinderEffect::SaveConfig);
    }

    /// macOS Finder type-ahead selection: typing characters directly in List, Icon, or Columns
    /// view jumps to and selects the first matching entry (case- and accent-insensitive), cycling
    /// through matches when the same single letter is tapped repeatedly.
    pub fn typeahead_at(&mut self, ch: char, now: Instant, effects: &mut Vec<FinderEffect>) -> bool {
        const TIMEOUT_MS: u128 = 850;
        if ch.is_control() || self.model.quick_look.is_some() {
            return false;
        }
        let expired = self
            .typeahead_last
            .is_none_or(|t| now.saturating_duration_since(t).as_millis() > TIMEOUT_MS);
        if expired {
            self.typeahead_buf.clear();
        }
        // Space when buffer is empty is Quick Look (handled in KeyDown), not typeahead.
        if ch == ' ' && self.typeahead_buf.is_empty() {
            return false;
        }
        let folded_ch = fold_typeahead_char(ch);
        let prev_single = if self.typeahead_buf.chars().count() == 1 {
            self.typeahead_buf.chars().next()
        } else {
            None
        };
        self.typeahead_buf.push(folded_ch);
        self.typeahead_last = Some(now);

        let query = self.typeahead_buf.clone();
        let repeat_same = prev_single == Some(folded_ch);
        let single_str = folded_ch.to_string();

        if self.model.config.view_mode == ViewMode::Columns {
            let col_idx = self.model.active_tab().active_miller_col;
            let cur_sel = self
                .model
                .active_tab()
                .miller_columns
                .get(col_idx)
                .and_then(|c| c.selected_index);
            let matched = {
                let Some(col) = self.model.active_tab().miller_columns.get(col_idx) else {
                    return false;
                };
                find_typeahead_match(
                    col.entries.len(),
                    |i| col.entries[i].name.as_str(),
                    &query,
                    repeat_same.then_some(single_str.as_str()),
                    cur_sel,
                )
            };
            if let Some((idx, reset_to_single)) = matched {
                if reset_to_single {
                    self.typeahead_buf.clear();
                    self.typeahead_buf.push(folded_ch);
                }
                let tab_id = self.model.active_tab().id;
                let dir_to_load = self
                    .model
                    .active_tab_mut()
                    .select_miller_entry(col_idx, idx);
                if let Some(dir) = dir_to_load {
                    effects.push(FinderEffect::LoadMillerColumn {
                        tab_id,
                        col_idx: col_idx + 1,
                        dir,
                    });
                }
                // Keep selected row visible in the active Miller column.
                let row_h = self.layout.miller_row_height;
                let col_h = self.layout.content_viewport.height;
                self.recompute_layout();
                if let Some(col) = self.model.active_tab_mut().miller_columns.get_mut(col_idx) {
                    let top = (idx as f32) * row_h;
                    col.scroll.ensure_visible(top, top + row_h + 8.0, col_h);
                }
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
                return true;
            }
            return false;
        }

        let total = self.model.active_tab().visible_len();
        if total == 0 {
            return false;
        }
        let cur_sel = self.model.active_tab().selection.primary_index();
        let matched = {
            let tab = self.model.active_tab();
            find_typeahead_match(
                total,
                |vis_i| tab.visible_entry(vis_i).map_or("", |e| e.name.as_str()),
                &query,
                repeat_same.then_some(single_str.as_str()),
                cur_sel,
            )
        };
        if let Some((vis_idx, reset_to_single)) = matched {
            if reset_to_single {
                self.typeahead_buf.clear();
                self.typeahead_buf.push(folded_ch);
            }
            self.model.active_tab_mut().selection.select_only(vis_idx);
            self.ensure_entry_visible(vis_idx);
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
            return true;
        }
        false
    }

    fn handle_char_input(&mut self, ch: char, effects: &mut Vec<FinderEffect>) {
        if ch.is_control() {
            return;
        }
        if let Some(ref mut br) = self.model.batch_rename {
            br.insert_char(ch);
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
            return;
        }
        if let Some(ref mut gtf) = self.model.go_to_folder {
            gtf.insert_char(ch);
            effects.push(FinderEffect::QueryPathCompletions {
                input: gtf.text().to_string(),
            });
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
            return;
        }
        if let Some(ref mut rename) = self.model.rename {
            // Reject illegal Windows filename characters immediately.
            if !matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                rename.insert_char(ch);
                self.mark_dirty(DirtyRegion::CONTENT);
            }
            return;
        }
        if let Some(ref mut picker) = self.model.picker
            && picker.mode == PickerMode::SaveFile
            && picker.name_focused
        {
            picker.name_field.char(ch);
            picker.validation_error = None;
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::STATUS);
            return;
        }
        if self.model.active_tab().search_active {
            let tab = self.model.active_tab_mut();
            tab.search_query.char(ch);
            tab.rebuild_visible_indices();
            self.content_scroll.jump_to(0.0);
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::TOOLBAR.union(DirtyRegion::CONTENT).union(DirtyRegion::STATUS));
            return;
        }
        self.typeahead_at(ch, Instant::now(), effects);
    }

    /// Inserts clipboard text into whichever Finder text field currently owns keyboard focus.
    /// Returns `true` when the insertion was into Go to Folder (so path completions refresh).
    pub fn paste_into_focused_field(&mut self, text: &str) -> bool {
        let single_line: String = text
            .lines()
            .next()
            .unwrap_or(text)
            .chars()
            .filter(|ch| !ch.is_control())
            .collect();
        if single_line.is_empty() {
            return false;
        }
        if let Some(br) = self.model.batch_rename.as_mut() {
            br.insert_str(&single_line);
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
            return false;
        }
        if let Some(gtf) = self.model.go_to_folder.as_mut() {
            gtf.insert_str(&single_line);
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
            return true;
        }
        if let Some(rename) = self.model.rename.as_mut() {
            rename.insert_str(&single_line);
            self.mark_dirty(DirtyRegion::CONTENT);
            return false;
        }
        if let Some(ref mut picker) = self.model.picker
            && picker.mode == PickerMode::SaveFile
            && picker.name_focused
        {
            picker.name_field.insert(&single_line);
            picker.validation_error = None;
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::STATUS);
            return false;
        }
        if self.model.active_tab().search_active {
            let tab = self.model.active_tab_mut();
            tab.search_query.insert(&single_line);
            tab.rebuild_visible_indices();
            self.content_scroll.jump_to(0.0);
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::TOOLBAR.union(DirtyRegion::CONTENT).union(DirtyRegion::STATUS));
        }
        false
    }

    /// Chooses a file of a column: what a folder has opens in the next one.
    fn choose_in_column(&mut self, col_idx: usize, entry_idx: usize, effects: &mut Vec<FinderEffect>) {
        let tab_id = self.model.active_tab().id;
        if let Some(dir) = self.model.active_tab_mut().select_miller_entry(col_idx, entry_idx) {
            effects.push(FinderEffect::LoadMillerColumn { tab_id, col_idx: col_idx + 1, dir });
        }
        self.recompute_layout();
        let row = self.layout.miller_row_height;
        let height = self.layout.content_viewport.height;
        if let Some(col) = self.model.active_tab_mut().miller_columns.get_mut(col_idx) {
            let top = entry_idx as f32 * row;
            col.scroll.ensure_visible(top, top + row + 10.0, height);
        }
        // The new column, or what is known of the file, comes into view.
        let overflow = self.miller_scroll_x.max_offset;
        if overflow > 0.0 {
            self.miller_scroll_x.scroll_by(overflow - self.miller_scroll_x.target());
        }
        self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
    }

    /// Applies any saved scroll position and selection once the active tab finishes loading.
    pub fn apply_pending_scroll_restore(&mut self) {
        let active_id = self.model.active_tab().id;
        self.apply_pending_restore_for_tab(active_id);
    }

    /// Applies any saved scroll position and path-based selection when `tab_id` finishes loading.
    ///
    /// Ignores background tab completions so they cannot consume the active tab's pending restore.
    pub fn apply_pending_restore_for_tab(&mut self, tab_id: u64) {
        if self.model.active_tab().id != tab_id {
            return;
        }
        if let Some(saved_paths) = self.pending_selection_restore.take()
            && self.model.rename.is_none()
            && self.model.config.view_mode != ViewMode::Columns
        {
            let tab = self.model.active_tab_mut();
            let indices: Vec<usize> = tab
                .visible_indices
                .iter()
                .enumerate()
                .filter_map(|(vis_i, &entry_i)| {
                    saved_paths
                        .contains(&tab.entries[entry_i].path)
                        .then_some(vis_i)
                })
                .collect();
            if !indices.is_empty() {
                tab.selection.set_indices(indices);
            } else {
                tab.selection.clear();
            }
        }
        if let Some(scroll_y) = self.pending_scroll_restore.take() {
            self.recompute_layout();
            self.content_scroll.jump_to(scroll_y);
            self.recompute_layout();
        }
    }

    /// Remaps any pending selection paths after a rename/batch-rename mutation so the renamed
    /// items remain selected once the in-place reload completes.
    pub fn remap_pending_selection(&mut self, renamed_pairs: &[(PathBuf, PathBuf)]) {
        if renamed_pairs.is_empty() {
            return;
        }
        if let Some(ref mut saved) = self.pending_selection_restore {
            for path in saved.iter_mut() {
                if let Some((_, to)) = renamed_pairs.iter().find(|(from, _)| from == path) {
                    *path = to.clone();
                }
            }
        }
    }

    /// Scrolls the content viewport just enough to keep `vis_idx` visible (e.g. when starting
    /// inline rename on a newly created folder), without jumping if it is already in view.
    pub fn ensure_entry_visible(&mut self, vis_idx: usize) {
        match self.model.config.view_mode {
            ViewMode::List | ViewMode::Icons | ViewMode::Gallery => self.scroll_to_file(vis_idx),
            ViewMode::Columns => return,
        }
        self.recompute_layout();
    }

    /// Scrolls the list or the icons as little as it takes for a file to be in sight, with the
    /// heading over the first of a group.
    fn scroll_to_file(&mut self, vis_idx: usize) {
        if let Some(gallery) = self.layout.gallery {
            // In the middle, with what comes before and after it.
            let middle = gallery.place_of(vis_idx) + (gallery.cell - gallery.strip.width) * 0.5;
            self.miller_scroll_x.scroll_by(middle - self.miller_scroll_x.target());
            return;
        }
        let view = self.model.config.view_mode;
        let (top, bottom) = self.layout.span_of(view, vis_idx);
        let room = if view == ViewMode::Icons { 12.0 } else { 4.0 };
        let is_first = !self.model.active_tab().groups.is_empty()
            && self.model.active_tab().groups.iter().any(|group| group.start == vis_idx);
        let heading = if is_first { 30.0 * self.layout.scale } else { 0.0 };
        self.content_scroll.ensure_visible(
            (top - heading).max(0.0),
            bottom + room,
            self.layout.content_viewport.height,
        );
    }

    pub fn open_go_to_folder(&mut self, effects: &mut Vec<FinderEffect>) {
        let initial = self
            .model
            .active_tab()
            .location
            .as_dir_path()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        self.model.quick_look = None;
        self.model.rename = None;
        self.model.go_to_folder = Some(GoToFolderState::new(&initial));
        if !initial.is_empty() {
            effects.push(FinderEffect::QueryPathCompletions { input: initial });
        }
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::FULL);
    }

    pub fn close_go_to_folder(&mut self) {
        if self.model.go_to_folder.take().is_some() {
            self.hovered = FinderHitTarget::None;
            self.pressed = FinderHitTarget::None;
            self.cursor_shape = CursorShape::Arrow;
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
        }
    }

    pub fn submit_go_to_folder(&mut self, effects: &mut Vec<FinderEffect>) {
        if let Some(ref gtf) = self.model.go_to_folder {
            let input = gtf
                .selected_suggestion
                .and_then(|idx| gtf.suggestions.get(idx))
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| gtf.text().to_string());
            effects.push(FinderEffect::SubmitGoToFolder { input });
        }
    }

    pub fn toggle_path_bar(&mut self, effects: &mut Vec<FinderEffect>) {
        self.model.config.show_path_bar = !self.model.config.show_path_bar;
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::FULL);
        effects.push(FinderEffect::SaveConfig);
    }

    pub fn toggle_preview_pane(&mut self, effects: &mut Vec<FinderEffect>) {
        self.model.config.show_preview_pane = !self.model.config.show_preview_pane;
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::FULL);
        effects.push(FinderEffect::SaveConfig);
    }

    fn step_quick_look_pdf_page(&mut self, delta: i32, effects: &mut Vec<FinderEffect>) {
        if let Some(ref ql) = self.model.quick_look
            && let QuickLookContent::PdfPage {
                page_index,
                page_count,
                ..
            } = ql.content
            && page_count > 1
        {
            let next = (page_index as i64 + delta as i64).clamp(0, (page_count - 1) as i64) as u32;
            if next != page_index {
                effects.push(FinderEffect::LoadQuickLookPdfPage {
                    path: ql.entry.path.clone(),
                    page_index: next,
                });
            }
        }
    }

    /// Whether what is on show is in the Recycle Bin.
    pub fn is_the_trash_on_show(&self) -> bool {
        self.model.active_tab().location == FinderLocation::Trash
    }

    fn do_in_the_trash(&mut self, kind: InspectorActionKind, effects: &mut Vec<FinderEffect>) {
        let files = self.selected_paths_for_active_view();
        match kind {
            InspectorActionKind::QuickLook => {
                let view = self.model.config.view_mode;
                if let Some(entry) = self.model.active_tab().active_entry_for_view(view).cloned() {
                    self.open_quick_look_for(entry, effects);
                }
            }
            InspectorActionKind::Open => effects.push(FinderEffect::PutBack { files, into: None }),
            InspectorActionKind::CopyPath => effects.push(FinderEffect::DeletePermanent(files)),
            InspectorActionKind::Reveal => effects.push(FinderEffect::EmptyTrash),
        }
    }

    /// What the buttons of the preview pane say, where there is more than one file or they are in
    /// the Recycle Bin.
    pub fn inspector_deeds(&self) -> [(InspectorActionKind, &'static str); 4] {
        use InspectorActionKind as Kind;
        let t = finder_strings();
        if self.is_the_trash_on_show() {
            return [
                (Kind::QuickLook, t.inspector_quick_look),
                (Kind::Open, t.put_back),
                (Kind::CopyPath, t.delete_word),
                (Kind::Reveal, t.empty),
            ];
        }
        [
            (Kind::QuickLook, t.rename_btn),
            (Kind::Open, t.duplicate),
            (Kind::CopyPath, t.inspector_copy_path),
            (Kind::Reveal, t.move_to_trash),
        ]
    }

    fn trigger_inspector_action(&mut self, kind: InspectorActionKind, effects: &mut Vec<FinderEffect>) {
        let selected_count = self.model.active_tab().selection.len();
        if selected_count >= 2 && self.model.config.view_mode != ViewMode::Columns {
            match kind {
                _ if self.is_the_trash_on_show() => self.do_in_the_trash(kind, effects),
                InspectorActionKind::QuickLook => self.start_batch_rename(),
                InspectorActionKind::Open => self.duplicate_selected(effects),
                InspectorActionKind::CopyPath => self.copy_selected_paths_as_text(effects),
                InspectorActionKind::Reveal => {
                    let paths = self.selected_paths_for_active_view();
                    if !paths.is_empty() && !has_disk(&paths) {
                        effects.push(FinderEffect::TrashItems(paths));
                    }
                }
            }
            return;
        }
        let Some(entry) = self
            .model
            .active_tab()
            .active_entry_for_view(self.model.config.view_mode)
            .cloned()
        else {
            return;
        };
        match kind {
            _ if self.is_the_trash_on_show() => self.do_in_the_trash(kind, effects),
            InspectorActionKind::QuickLook => self.open_quick_look_for(entry, effects),
            InspectorActionKind::Open => self.activate_entry(&entry, effects),
            InspectorActionKind::CopyPath => self.copy_selected_paths_as_text(effects),
            InspectorActionKind::Reveal => {
                if entry.is_dir {
                    effects.push(FinderEffect::OpenInTerminal(entry.path));
                } else {
                    effects.push(FinderEffect::RevealInExplorer(entry.path));
                }
            }
        }
    }

    pub fn copy_selected_paths_as_text(&mut self, effects: &mut Vec<FinderEffect>) {
        let paths = self.selected_paths_for_active_view();
        let text = if !paths.is_empty() {
            paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("\r\n")
        } else if let Some(dir) = self.model.active_tab().location.as_dir_path() {
            dir.to_string_lossy().into_owned()
        } else {
            return;
        };
        let notice = finder_strings().path_copied.to_string();
        self.model.active_tab_mut().status_notice = Some(notice.clone());
        self.mark_dirty(DirtyRegion::STATUS);
        effects.push(FinderEffect::CopyTextToClipboard { text, notice });
    }

    pub fn navigate_to(&mut self, loc: FinderLocation, effects: &mut Vec<FinderEffect>) {
        if let Some(disk) = loc.as_dir_path().and_then(|path| self.model.drive_for_path(path))
            && disk.state == DiskState::Locked
        {
            effects.push(FinderEffect::UnlockDisk(disk.root_path.clone()));
            return;
        }
        let is_network = loc
            .as_dir_path()
            .is_some_and(|p| self.model.is_network_path(p));
        let net_label = loc.as_dir_path().and_then(|p| {
            self.model
                .drive_for_path(p)
                .map(|d| d.display_name.clone())
        });

        let cur_scroll = self.content_scroll.offset();
        if let Some(folder) = loc.as_dir_path() {
            self.model.config.note_recent_folder(folder);
        }
        let tab = self.model.active_tab_mut();
        if !matches!(loc, FinderLocation::Search { .. }) {
            tab.search_query.set_text("");
            tab.search_active = false;
        }
        let changed = tab.navigate_to_with_scroll(loc.clone(), cur_scroll);
        let tab_id = tab.id;
        if changed || tab.is_loading {
            self.pending_scroll_restore = None;
            self.pending_selection_restore = None;
            if is_network {
                let target_name = net_label.unwrap_or_else(|| loc.title());
                self.model.active_tab_mut().loading_message =
                    Some(fill(finder_strings().connecting_to, &[&target_name]));
                if let Some(dir) = loc.as_dir_path() {
                    self.model
                        .set_drive_state(dir, DriveConnectionState::Connecting);
                }
            } else {
                self.model.active_tab_mut().loading_message =
                    Some(fill(finder_strings().opening_place, &[&loc.title()]));
            }
            self.content_scroll.jump_to(0.0);
            self.miller_scroll_x.jump_to(0.0);
            effects.push(FinderEffect::LoadLocation {
                tab_id,
                location: loc,
            });
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
        }
    }

    pub fn navigate_back(&mut self, effects: &mut Vec<FinderEffect>) {
        let tab_id = self.model.active_tab().id;
        let cur_scroll = self.content_scroll.offset();
        if let Some((prev, saved_scroll)) = self.model.active_tab_mut().go_back_with_scroll(cur_scroll) {
            self.pending_scroll_restore = Some(saved_scroll);
            self.pending_selection_restore = None;
            self.content_scroll.jump_to(0.0);
            self.miller_scroll_x.jump_to(0.0);
            effects.push(FinderEffect::LoadLocation {
                tab_id,
                location: prev,
            });
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
        }
    }

    pub fn navigate_forward(&mut self, effects: &mut Vec<FinderEffect>) {
        let tab_id = self.model.active_tab().id;
        let cur_scroll = self.content_scroll.offset();
        if let Some((next, saved_scroll)) = self.model.active_tab_mut().go_forward_with_scroll(cur_scroll) {
            self.pending_scroll_restore = Some(saved_scroll);
            self.pending_selection_restore = None;
            self.content_scroll.jump_to(0.0);
            self.miller_scroll_x.jump_to(0.0);
            effects.push(FinderEffect::LoadLocation {
                tab_id,
                location: next,
            });
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
        }
    }

    pub fn navigate_up(&mut self, effects: &mut Vec<FinderEffect>) {
        let parent = self
            .model
            .active_tab()
            .location
            .as_dir_path()
            .and_then(|p| p.parent())
            .map(PathBuf::from);
        if let Some(p) = parent {
            self.navigate_to(FinderLocation::Directory(p), effects);
        } else if !matches!(self.model.active_tab().location, FinderLocation::ThisPc) {
            self.navigate_to(FinderLocation::ThisPc, effects);
        }
    }

    pub fn reload_active_tab(&mut self, effects: &mut Vec<FinderEffect>) {
        let loc = self.model.active_tab().location.clone();
        let is_network = loc
            .as_dir_path()
            .is_some_and(|p| self.model.is_network_path(p));
        let net_label = loc.as_dir_path().and_then(|p| {
            self.model
                .drive_for_path(p)
                .map(|d| d.display_name.clone())
        });
        // Preserve scroll offset and selected paths across in-place reloads (Duplicate,
        // CreateFolder, Rename, directory watcher updates, F5). Do not overwrite an already-
        // pending restore when back-to-back reloads fire (e.g. MutationDone + DirectoryChanged).
        if self.pending_scroll_restore.is_none() {
            self.pending_scroll_restore = Some(self.content_scroll.target());
        }
        if self.pending_selection_restore.is_none()
            && self.model.config.view_mode != ViewMode::Columns
        {
            let selected = self.selected_paths_for_active_view();
            if !selected.is_empty() {
                self.pending_selection_restore = Some(selected);
            }
        }
        let in_place_refresh = !is_network
            && !self.model.active_tab().entries.is_empty()
            && self.model.active_tab().load_error.is_none();

        let tab = self.model.active_tab_mut();
        let tab_id = tab.id;
        let location = tab.location.clone();
        tab.load_error = None;
        if !in_place_refresh {
            tab.is_loading = true;
            tab.status_notice = None;
            tab.entries.clear();
            tab.visible_indices.clear();
            tab.loading_message = Some(if is_network {
                fill(
                    finder_strings().connecting_to,
                    &[&net_label.unwrap_or_else(|| loc.title())],
                )
            } else {
                fill(finder_strings().loading_place, &[&loc.title()])
            });
            if is_network && let Some(dir) = location.as_dir_path() {
                self.model
                    .set_drive_state(dir, DriveConnectionState::Connecting);
            }
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
        }
        effects.push(FinderEffect::LoadLocation { tab_id, location });
    }

    pub fn switch_view_mode(&mut self, mode: ViewMode, effects: &mut Vec<FinderEffect>) {
        if self.model.config.view_mode != mode {
            self.model.set_view_mode(mode);
            self.content_scroll.jump_to(0.0);
            self.miller_scroll_x.jump_to(0.0);
            self.recompute_layout();
            // What was chosen is still in view.
            if mode != ViewMode::Columns
                && let Some(chosen) = self.model.active_tab().selection.primary_index()
            {
                self.scroll_to_file(chosen);
            }
            self.mark_dirty(DirtyRegion::FULL);
            effects.push(FinderEffect::SaveConfig);
        }
    }

    pub fn start_inline_rename(&mut self) {
        if has_trash(&self.selected_paths_for_active_view()) {
            return;
        }
        let mode = self.model.config.view_mode;
        let target = match mode {
            ViewMode::Columns => {
                let tab = self.model.active_tab();
                tab.miller_columns
                    .get(tab.active_miller_col)
                    .and_then(|col| {
                        let idx = col.selected_index?;
                        Some((idx, col.entries.get(idx)?.clone()))
                    })
            }
            ViewMode::Icons | ViewMode::List | ViewMode::Gallery => self
                .model
                .active_tab()
                .selection
                .primary_index()
                .and_then(|vis_idx| {
                    Some((
                        vis_idx,
                        self.model.active_tab().visible_entry(vis_idx)?.clone(),
                    ))
                }),
        };
        if let Some((idx, entry)) = target
        {
            let mut named = entry;
            if named.path.parent().is_none() {
                // Without its letter, which is not part of the name.
                match self.model.disk_at(&named.path).filter(|disk| can_be_named(disk)) {
                    Some(disk) => named.name.clone_from(&disk.label),
                    None => return,
                }
            }
            self.model.rename = Some(RenameState::for_entry(idx, &named));
            self.mark_dirty(DirtyRegion::CONTENT);
        }
    }

    pub fn start_batch_rename(&mut self) {
        if has_trash(&self.selected_paths_for_active_view()) {
            return;
        }
        let selected = self.model.active_tab().selected_entries();
        if let Some(state) = BatchRenameState::from_entries(&selected) {
            self.model.rename = None;
            self.model.quick_look = None;
            self.model.go_to_folder = None;
            self.model.batch_rename = Some(state);
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
        }
    }

    pub fn close_batch_rename(&mut self) {
        if self.model.batch_rename.take().is_some() {
            self.hovered = FinderHitTarget::None;
            self.pressed = FinderHitTarget::None;
            self.cursor_shape = CursorShape::Arrow;
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::FULL);
        }
    }

    pub fn commit_batch_rename(&mut self, effects: &mut Vec<FinderEffect>) {
        let Some(br) = self.model.batch_rename.as_ref() else {
            return;
        };
        let plan = br.plan();
        if !plan.can_apply() {
            return;
        }
        let pairs: Vec<(PathBuf, String)> = plan
            .pairs
            .into_iter()
            .filter(|(p, new_name)| {
                p.file_name().and_then(|n| n.to_str()) != Some(new_name.as_str())
            })
            .collect();
        self.close_batch_rename();
        if !pairs.is_empty() {
            effects.push(FinderEffect::BatchRename { pairs });
        }
    }

    pub fn duplicate_selected(&mut self, effects: &mut Vec<FinderEffect>) {
        let paths = self.selected_paths_for_active_view();
        if !paths.is_empty() && !has_disk(&paths) {
            effects.push(FinderEffect::DuplicateItems { sources: paths });
        }
    }

    pub fn request_undo(&mut self, effects: &mut Vec<FinderEffect>) {
        if let Some(action) = self.model.undo_stack.pop_undo() {
            effects.push(FinderEffect::PerformUndo(action));
        } else {
            self.model.active_tab_mut().status_notice =
                Some(finder_strings().nothing_to_undo.to_string());
            self.mark_dirty(DirtyRegion::STATUS);
        }
    }

    pub fn request_redo(&mut self, effects: &mut Vec<FinderEffect>) {
        if let Some(action) = self.model.undo_stack.pop_redo() {
            effects.push(FinderEffect::PerformRedo(action));
        } else {
            self.model.active_tab_mut().status_notice =
                Some(finder_strings().nothing_to_redo.to_string());
            self.mark_dirty(DirtyRegion::STATUS);
        }
    }

    /// Asks for the disk at `root` to be ejected, once.
    fn sidebar_item(&self, section_idx: usize, item_idx: usize) -> Option<&finder_core::SidebarItem> {
        self.model.sidebar_sections.get(section_idx)?.items.get(item_idx)
    }

    /// Whether the disk at `root` comes out and is not on its way.
    fn can_eject(&self, root: &std::path::Path) -> bool {
        self.model.disk_at(root).is_some_and(|disk| disk.kind.ejects())
            && !self.model.ejecting.iter().any(|ejecting| ejecting == root)
    }

    pub fn eject(&mut self, root: PathBuf, effects: &mut Vec<FinderEffect>) {
        if !self.model.ejecting.contains(&root) {
            self.model.ejecting.push(root.clone());
            self.mark_dirty(DirtyRegion::SIDEBAR);
            effects.push(FinderEffect::Eject(root));
        }
    }

    /// The disks that are in are no longer `before`: the tabs on one that is gone go to the
    /// computer, and those that show the computer's disks look again.
    pub fn disks_changed(&mut self, before: &[PathBuf], effects: &mut Vec<FinderEffect>) {
        let now: Vec<PathBuf> = self.model.drives.iter().map(|disk| disk.root_path.clone()).collect();
        if before.is_empty() || now == before {
            return;
        }
        for at in 0..self.model.tabs.len() {
            let tab = &self.model.tabs[at];
            let folder = match &tab.location {
                FinderLocation::Search { root, .. } => Some(root.as_path()),
                location => location.as_dir_path(),
            };
            let lost = folder.is_some_and(|folder| {
                before.iter().any(|root| !now.contains(root) && folder.starts_with(root))
            });
            if at == self.model.active_tab {
                if lost {
                    self.navigate_to(FinderLocation::ThisPc, effects);
                } else if tab.location == FinderLocation::ThisPc {
                    self.reload_active_tab(effects);
                }
            } else if lost || tab.location == FinderLocation::ThisPc {
                let tab = &mut self.model.tabs[at];
                tab.location = FinderLocation::ThisPc;
                let (tab_id, location) = (tab.id, FinderLocation::ThisPc);
                effects.push(FinderEffect::LoadLocation { tab_id, location });
            }
        }
    }

    pub fn commit_rename(&mut self, effects: &mut Vec<FinderEffect>) {
        if let Some(rename) = self.model.rename.take() {
            let trimmed = rename.text().trim().to_string();
            if let Some(disk) = self.model.disk_at(&rename.target_path) {
                if !trimmed.is_empty() && trimmed != disk.label {
                    effects.push(FinderEffect::RenameDisk { root: rename.target_path, name: trimmed });
                }
                self.mark_dirty(DirtyRegion::CONTENT);
                return;
            }
            let orig_name = rename
                .target_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if !trimmed.is_empty() && trimmed != orig_name {
                effects.push(FinderEffect::RenamePath {
                    from: rename.target_path,
                    new_name: trimmed,
                });
            }
            self.mark_dirty(DirtyRegion::CONTENT);
        }
    }

    pub fn open_quick_look_for(&mut self, entry: FileEntry, effects: &mut Vec<FinderEffect>) {
        self.model.quick_look = Some(QuickLookState {
            entry: entry.clone(),
            content: QuickLookContent::Loading,
            scroll_y: 0.0,
        });
        effects.push(FinderEffect::LoadQuickLook(entry));
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::FULL);
    }

    fn clear_search(&mut self, effects: &mut Vec<FinderEffect>) {
        let was_search_loc = matches!(
            self.model.active_tab().location,
            FinderLocation::Search { .. }
        );
        let tab = self.model.active_tab_mut();
        tab.search_query.set_text("");
        tab.search_active = false;
        tab.rebuild_visible_indices();
        if was_search_loc {
            self.navigate_back(effects);
        } else {
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::TOOLBAR.union(DirtyRegion::CONTENT).union(DirtyRegion::STATUS));
        }
    }

    /// Switches the active extension filter in modal Picker mode and refreshes visible items.
    pub fn set_picker_filter(&mut self, idx: usize) {
        let changed = self
            .model
            .picker
            .as_mut()
            .is_some_and(|p| p.set_active_filter(idx));
        if changed {
            self.model.refresh_active_visible();
            self.content_scroll.jump_to(0.0);
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
        }
    }

    /// Attempts to confirm the active modal Picker, emitting `PickerConfirm` on success or
    /// setting `validation_error` when the Save filename is invalid.
    pub fn confirm_picker(&mut self, effects: &mut Vec<FinderEffect>) {
        let loc = self.model.active_tab().location.clone();
        let selected = self
            .model
            .active_tab()
            .active_entry_for_view(self.model.config.view_mode)
            .cloned();
        let outcome = self
            .model
            .picker
            .as_ref()
            .map(|p| {
                let tab = self.model.active_tab();
                // Columns choose one at a time.
                if p.multiple && self.model.config.view_mode != ViewMode::Columns {
                    p.resolve_all(&loc, &tab.selected_entries())
                } else {
                    p.resolve_confirm(&loc, selected.as_ref()).map(|path| vec![path])
                }
            });
        match outcome {
            Some(Ok(paths)) => {
                if let Some(ref mut p) = self.model.picker {
                    p.validation_error = None;
                }
                effects.push(FinderEffect::PickerConfirm(paths));
            }
            Some(Err(err)) => {
                if let Some(ref mut p) = self.model.picker {
                    p.validation_error = Some(err);
                }
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::STATUS);
            }
            None => {}
        }
    }

    fn activate_entry(&mut self, entry: &FileEntry, effects: &mut Vec<FinderEffect>) {
        // What is in the Recycle Bin is only looked at: a program would keep writing to it there.
        if is_in_the_trash(&entry.path) {
            self.open_quick_look_for(entry.clone(), effects);
            return;
        }
        if entry.is_dir {
            self.navigate_to(FinderLocation::Directory(entry.path.clone()), effects);
        } else if let Some(ref mut picker) = self.model.picker {
            match picker.mode {
                PickerMode::OpenFile => {
                    if picker.entry_is_visible(entry) {
                        effects.push(FinderEffect::PickerConfirm(vec![entry.path.clone()]));
                    }
                }
                PickerMode::SaveFile => {
                    picker.sync_selection_to_name(Some(entry));
                    self.confirm_picker(effects);
                }
                PickerMode::PickFolder => {}
            }
        } else {
            effects.push(FinderEffect::OpenPath(entry.path.clone()));
        }
    }

    /// How many files away the one under (or over) the selected one is.
    fn row_step(&self, down: bool) -> isize {
        let step = match (self.model.config.view_mode, self.model.active_tab().selection.lead) {
            (ViewMode::Icons, Some(lead)) => self.layout.icon_row_step(lead, down),
            (ViewMode::Icons, None) => self.layout.icon_grid_cols.max(1),
            _ => 1,
        };
        if down { step as isize } else { -(step as isize) }
    }

    fn move_selection_linear(&mut self, delta: isize, extend: bool, effects: &mut Vec<FinderEffect>) {
        if self.model.config.view_mode == ViewMode::Columns {
            let col_idx = self.model.active_tab().active_miller_col;
            let Some(col) = self.model.active_tab().miller_columns.get(col_idx) else {
                return;
            };
            if col.entries.is_empty() {
                return;
            }
            let last = col.entries.len() as isize - 1;
            // With nothing chosen the first press is at an end, as in the other views.
            let next = match col.selected_index {
                Some(cur) => (cur as isize + delta).clamp(0, last),
                None if delta >= 0 => 0,
                None => last,
            };
            if col.selected_index != Some(next as usize) {
                self.choose_in_column(col_idx, next as usize, effects);
            }
            return;
        }

        let total = self.model.active_tab().visible_len();
        if total == 0 {
            return;
        }
        let step = if self.model.config.view_mode == ViewMode::Icons && delta.abs() == 12 {
            delta.signum() * (self.layout.icon_grid_cols as isize * 3)
        } else {
            delta
        };
        let next = match self.model.active_tab().selection.lead {
            Some(lead) => (lead as isize + step).clamp(0, (total - 1) as isize) as usize,
            None => {
                if step >= 0 {
                    0
                } else {
                    total - 1
                }
            }
        };
        let selected = &self.model.active_tab().selection;
        // One file for another: nothing else looks different, unless the preview shows it.
        let before = selected.primary_index();
        let is_a_step = !extend
            && selected.len() <= 1
            && self.layout.preview_inspector.is_none()
            && self.layout.gallery.is_none();
        let scrollbar_alpha = self.content_scroll.scrollbar_alpha;
        if extend {
            self.model
                .active_tab_mut()
                .selection
                .select_range_to(next, total);
        } else {
            self.model.active_tab_mut().selection.select_only(next);
        }
        // Keep selection visible inside scroll viewport
        match self.model.config.view_mode {
            ViewMode::List | ViewMode::Icons | ViewMode::Gallery => self.scroll_to_file(next),
            ViewMode::Columns => {}
        }
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::STATUS);
        if !is_a_step {
            self.mark_dirty(DirtyRegion::CONTENT);
            return;
        }
        for idx in before.into_iter().chain([next]) {
            if let Some(part) = self.selected_part(idx) {
                self.mark_content_part(part);
            }
        }
        if self.content_scroll.scrollbar_alpha != scrollbar_alpha {
            self.mark_content_part(scrollbar_strip(self.layout.content_viewport, self.layout.scale));
        }
    }

    fn update_marquee_selection(&mut self, marquee: RectF) {
        let mut hit_indices = Vec::new();
        match self.model.config.view_mode {
            ViewMode::List => {
                for row in &self.layout.list_rows {
                    if rects_intersect(marquee, row.pill_rect) {
                        hit_indices.push(row.visible_idx);
                    }
                }
            }
            ViewMode::Icons => {
                for cell in &self.layout.icon_cells {
                    if rects_intersect(marquee, cell.rect) {
                        hit_indices.push(cell.visible_idx);
                    }
                }
            }
            ViewMode::Columns | ViewMode::Gallery => {}
        }
        self.model.active_tab_mut().selection.set_indices(hit_indices);
    }

    fn resolve_drop_target(&self, x: f32, y: f32, dragged: &[PathBuf]) -> Option<DropTarget> {
        let target = self.folder_under(x, y, dragged)?;
        // Nothing is put into a folder that was thrown away, nor what is in the bin into the bin.
        let refuses = is_in_the_trash(target.destination_dir()) || target.is_the_trash() && has_trash(dragged);
        (!refuses).then_some(target)
    }

    fn folder_under(&self, x: f32, y: f32, dragged: &[PathBuf]) -> Option<DropTarget> {
        let hit = hit_test(&self.layout, x, y);
        // A disk goes to the bin to be ejected.
        let is_a_disk = has_disk(dragged);
        if let FinderHitTarget::SidebarItem { section_idx, item_idx } = hit
            && self.sidebar_item(section_idx, item_idx)?.location == FinderLocation::Trash
        {
            let goes = !is_a_disk || matches!(dragged, [disk] if self.can_eject(disk));
            return goes.then(|| DropTarget::SidebarItem { section_idx, item_idx, dir: PathBuf::new() });
        }
        // All that is on a disk is not copied by letting go of the mouse in the wrong place.
        if is_a_disk {
            return None;
        }
        if self.is_the_trash_on_show() && self.layout.content_viewport.contains(x, y) {
            return Some(DropTarget::Here { dir: PathBuf::new() });
        }
        match hit {
            FinderHitTarget::SidebarItem { section_idx, item_idx }
            | FinderHitTarget::SidebarEject { section_idx, item_idx } => {
                let item = self
                    .model
                    .sidebar_sections
                    .get(section_idx)?
                    .items
                    .get(item_idx)?;
                let dir = item.location.as_dir_path()?.to_path_buf();
                if dragged.iter().any(|p| p == &dir) {
                    return None;
                }
                Some(DropTarget::SidebarItem {
                    section_idx,
                    item_idx,
                    dir,
                })
            }
            FinderHitTarget::ListRow(vis_idx) | FinderHitTarget::IconCell(vis_idx) => {
                let entry = self.model.active_tab().visible_entry(vis_idx)?;
                if dragged.iter().any(|p| p == &entry.path) {
                    return None;
                }
                if !entry.is_dir {
                    return self.here(dragged);
                }
                Some(DropTarget::EntryFolder {
                    entry_idx: vis_idx,
                    dir: entry.path.clone(),
                })
            }
            FinderHitTarget::MillerRow { col_idx, entry_idx } => {
                let entry = self
                    .model
                    .active_tab()
                    .miller_columns
                    .get(col_idx)?
                    .entries
                    .get(entry_idx)?;
                if !entry.is_dir || dragged.iter().any(|p| p == &entry.path) {
                    return None;
                }
                Some(DropTarget::MillerFolder {
                    col_idx,
                    entry_idx,
                    dir: entry.path.clone(),
                })
            }
            FinderHitTarget::MillerColumnBg(col_idx) => {
                let col = self.model.active_tab().miller_columns.get(col_idx)?;
                Some(DropTarget::MillerColumnBackground {
                    col_idx,
                    dir: col.path.clone(),
                })
            }
            FinderHitTarget::PathBarSegment(seg_idx) => {
                let seg = path_breadcrumbs(&self.model.active_tab().location, &self.model.drives)
                    .into_iter()
                    .nth(seg_idx)?;
                let dir = seg.location.as_dir_path()?.to_path_buf();
                if dragged.iter().any(|p| p == &dir) {
                    return None;
                }
                Some(DropTarget::PathBarSegment { seg_idx, dir })
            }
            FinderHitTarget::ContentEmpty | FinderHitTarget::GalleryStage => self.here(dragged),
            _ => None,
        }
    }

    pub fn selected_paths_for_active_view(&self) -> Vec<PathBuf> {
        match self.model.config.view_mode {
            ViewMode::Columns => self
                .model
                .active_tab()
                .active_entry_for_view(ViewMode::Columns)
                .map(|e| vec![e.path.clone()])
                .unwrap_or_default(),
            ViewMode::List | ViewMode::Icons | ViewMode::Gallery => self
                .model
                .active_tab()
                .selected_entries()
                .into_iter()
                .map(|e| e.path.clone())
                .collect(),
        }
    }

    pub fn current_writable_dir(&self) -> Option<PathBuf> {
        if self.model.config.view_mode == ViewMode::Columns {
            return self
                .model
                .active_tab()
                .miller_columns
                .get(self.model.active_tab().active_miller_col)
                .map(|c| c.path.clone())
                .filter(|dir| self.takes_files(dir));
        }
        self.model
            .active_tab()
            .location
            .as_dir_path()
            .map(PathBuf::from)
            .filter(|dir| self.takes_files(dir))
    }

    /// Nothing is put on a disc or on a disk image, which are only read.
    fn takes_files(&self, dir: &std::path::Path) -> bool {
        !is_in_the_trash(dir) && !self.model.drive_for_path(dir).is_some_and(|disk| disk.read_only)
    }

    /// The folder a search starts in, or an empty path for all the disks.
    fn current_search_root(&self) -> PathBuf {
        match &self.model.active_tab().location {
            FinderLocation::Directory(folder) => folder.clone(),
            FinderLocation::Search { root, .. } => root.clone(),
            _ => PathBuf::new(),
        }
    }

    /// Does what a button of the strip over the files says.
    fn press_the_strip(&mut self, deed: StripDeed, effects: &mut Vec<FinderEffect>) {
        match deed {
            StripDeed::EmptyTrash => {
                if self.model.active_tab().visible_len() > 0 {
                    effects.push(FinderEffect::EmptyTrash);
                }
            }
            StripDeed::SearchAll => self.search_instead(effects, |_, root, _| *root = PathBuf::new()),
            StripDeed::SearchHere => self.search_instead(effects, |home, root, _| {
                if let Some(home) = home {
                    *root = home.clone();
                }
            }),
            StripDeed::SaveSearch => self.save_this_search(effects),
            StripDeed::FilterSearch => {
                let button = self.layout.strip.as_ref().and_then(|strip| strip.button(deed));
                if let Some(rect) = button.map(|button| button.rect) {
                    effects.push(FinderEffect::ShowContextMenu {
                        kind: ContextMenuKind::SearchFilter,
                        window_x: rect.x,
                        window_y: rect.bottom() + 4.0,
                    });
                }
            }
        }
    }

    /// Makes the search on show again, in another place or for other files.
    fn search_instead(
        &mut self,
        effects: &mut Vec<FinderEffect>,
        change: impl FnOnce(Option<&PathBuf>, &mut PathBuf, &mut SearchFilter),
    ) {
        let tab = self.model.active_tab_mut();
        let FinderLocation::Search { mut root, query, mut filter } = tab.location.clone() else {
            return;
        };
        if !root.as_os_str().is_empty() {
            tab.search_home = Some(root.clone());
        }
        change(tab.search_home.as_ref(), &mut root, &mut filter);
        let location = FinderLocation::Search { root, query, filter };
        if location == tab.location {
            return;
        }
        let tab_id = tab.id;
        tab.show_instead(location.clone());
        effects.push(FinderEffect::LoadLocation { tab_id, location });
        self.content_scroll.jump_to(0.0);
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::FULL);
    }

    fn save_this_search(&mut self, effects: &mut Vec<FinderEffect>) {
        if let FinderLocation::Search { root, query, filter } = self.model.active_tab().location.clone() {
            self.model.config.save_search(SavedSearch { root, query, filter });
            self.model.refresh_sidebar();
            self.recompute_layout();
            self.mark_dirty(DirtyRegion::SIDEBAR.union(DirtyRegion::TOOLBAR));
            effects.push(FinderEffect::SaveConfig);
        }
    }
}

/// Where the overlay scrollbar at the right of `viewport` is drawn, under the pointer or not.
fn scrollbar_strip(viewport: RectF, scale: f32) -> RectF {
    let width = 14.0 * scale;
    RectF::new(viewport.right() - width, viewport.y, width, viewport.height)
}

/// The same of the one at the bottom.
fn scrollbar_strip_below(viewport: RectF, scale: f32) -> RectF {
    let height = 14.0 * scale;
    RectF::new(viewport.x, viewport.bottom() - height, viewport.width, height)
}

fn rects_intersect(a: RectF, b: RectF) -> bool {
    a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
}

/// Whether a whole disk, or a server's folder, is among `paths`: nothing deletes or moves one.
fn has_disk(paths: &[PathBuf]) -> bool {
    paths.iter().any(|path| path.parent().is_none())
}

/// Whether some of `paths` is in the Recycle Bin.
fn has_trash(paths: &[PathBuf]) -> bool {
    paths.iter().any(|path| is_in_the_trash(path))
}

/// Leaves out of `effects` what is not done to a file in the Recycle Bin, whoever asked for it:
/// there it is looked at, put back or deleted.
fn keep_out_of_the_trash(effects: &mut Vec<FinderEffect>) {
    use FinderEffect as E;
    effects.retain(|effect| {
        !match effect {
            E::OpenPath(path)
            | E::OpenWithOther(path)
            | E::Extract(path)
            | E::ShowOriginal(path)
            | E::RenamePath { from: path, .. }
            | E::CreateFolder { parent: path }
            | E::OpenInTerminal(path)
            | E::AddToDock(path)
            | E::RevealInExplorer(path) => is_in_the_trash(path),
            E::CreateFolderWith { paths, .. }
            | E::OpenWith { paths, .. }
            | E::Print(paths)
            | E::Compress(paths)
            | E::MakeAliases(paths)
            | E::TurnPictures { paths, .. }
            | E::MakePdf(paths)
            | E::ConvertPictures { paths, .. }
            | E::DuplicateItems { sources: paths }
            | E::GetInfo { paths, .. }
            | E::CopyToClipboard(paths)
            | E::CutToClipboard(paths)
            | E::CopyItems { sources: paths, .. }
            | E::MoveItems { sources: paths, .. }
            | E::TrashItems(paths)
            | E::StartExternalDrag { paths, .. } => has_trash(paths),
            E::BatchRename { pairs } => pairs.iter().any(|(path, _)| is_in_the_trash(path)),
            _ => false,
        }
    });
}

/// Whether the disk's name can be another.
fn can_be_named(disk: &shell_ports::DriveVolume) -> bool {
    matches!(disk.kind, DiskKind::Hard | DiskKind::External)
        && disk.state == DiskState::Ready
        && !disk.read_only
}

/// Whether what goes from `path` to `folder` leaves its disk.
fn is_another_disk(path: &std::path::Path, folder: &std::path::Path) -> bool {
    path.components().next() != folder.components().next()
}

fn region_for_hit(hit: FinderHitTarget) -> DirtyRegion {
    match hit {
        FinderHitTarget::None | FinderHitTarget::SidebarBackground => DirtyRegion::NONE,
        FinderHitTarget::TrafficLight(_) => DirtyRegion::TRAFFIC_LIGHTS,
        FinderHitTarget::SidebarResizeHandle
        | FinderHitTarget::SidebarItem { .. }
        | FinderHitTarget::SidebarSection(_)
        | FinderHitTarget::SidebarEject { .. } => {
            DirtyRegion::SIDEBAR
        }
        FinderHitTarget::IconSizeTrack => DirtyRegion::STATUS,
        FinderHitTarget::ToolbarBack
        | FinderHitTarget::ToolbarForward
        | FinderHitTarget::ToolbarViewIcons
        | FinderHitTarget::ToolbarViewList
        | FinderHitTarget::ToolbarViewColumns
        | FinderHitTarget::ToolbarViewGallery
        | FinderHitTarget::ToolbarActionShare
        | FinderHitTarget::ToolbarActionTag
        | FinderHitTarget::ToolbarActionMore
        | FinderHitTarget::ToolbarSearch
        | FinderHitTarget::ToolbarSearchClear
        | FinderHitTarget::ToolbarDragArea
        | FinderHitTarget::TabItem(_)
        | FinderHitTarget::TabClose(_)
        | FinderHitTarget::StripButton(_)
        | FinderHitTarget::NewTabButton => DirtyRegion::TOOLBAR,
        FinderHitTarget::QuickLookClose
        | FinderHitTarget::QuickLookCopyPath
        | FinderHitTarget::QuickLookOpen
        | FinderHitTarget::QuickLookPrevPage
        | FinderHitTarget::QuickLookNextPage
        | FinderHitTarget::QuickLookBody
        | FinderHitTarget::QuickLookScrim
        | FinderHitTarget::GoToFolderInput
        | FinderHitTarget::GoToFolderGoButton
        | FinderHitTarget::GoToFolderSuggestion(_)
        | FinderHitTarget::GoToFolderSheet
        | FinderHitTarget::GoToFolderScrim
        | FinderHitTarget::BatchRenameMode(_)
        | FinderHitTarget::BatchRenamePosition(_)
        | FinderHitTarget::BatchRenamePrimaryInput
        | FinderHitTarget::BatchRenameSecondaryInput
        | FinderHitTarget::BatchRenameCancel
        | FinderHitTarget::BatchRenameConfirm
        | FinderHitTarget::BatchRenameSheet
        | FinderHitTarget::BatchRenameScrim => DirtyRegion::FULL,
        FinderHitTarget::PathBarSegment(_) | FinderHitTarget::PathBarBackground => {
            DirtyRegion::PATH_BAR
        }
        FinderHitTarget::PickerNameInput
        | FinderHitTarget::PickerNewFolder
        | FinderHitTarget::PickerFilter
        | FinderHitTarget::PickerCancel
        | FinderHitTarget::PickerConfirm
        | FinderHitTarget::PickerFooterBg => DirtyRegion::STATUS,
        _ => DirtyRegion::CONTENT,
    }
}

/// Folds a character for macOS-style accent- and case-insensitive type-ahead matching.
fn fold_typeahead_char(ch: char) -> char {
    match ch.to_lowercase().next().unwrap_or(ch) {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        other => other,
    }
}

fn name_starts_with_folded(name: &str, folded_prefix: &str) -> bool {
    let mut name_chars = name.chars();
    for p in folded_prefix.chars() {
        let Some(nc) = name_chars.next() else {
            return false;
        };
        if fold_typeahead_char(nc) != p {
            return false;
        }
    }
    true
}

/// Finds the matching item index for type-ahead prefix `query`.
///
/// If `repeat_single` is `Some(single)` (the user tapped the same letter twice in a row), first
/// checks if any entry actually starts with the doubled prefix (e.g. `"aa"`); if none does,
/// cycles to the next entry starting with `single` after `cur_sel` (wrapping around), returning
/// `(matched_index, reset_buffer_to_single)`.
fn find_typeahead_match<'a>(
    len: usize,
    name_at: impl Fn(usize) -> &'a str,
    query: &str,
    repeat_single: Option<&str>,
    cur_sel: Option<usize>,
) -> Option<(usize, bool)> {
    if len == 0 || query.is_empty() {
        return None;
    }
    for i in 0..len {
        if name_starts_with_folded(name_at(i), query) {
            return Some((i, false));
        }
    }
    if let Some(single) = repeat_single {
        let start = cur_sel.map_or(0, |c| (c + 1) % len);
        for offset in 0..len {
            let idx = (start + offset) % len;
            if name_starts_with_folded(name_at(idx), single) {
                return Some((idx, true));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    // Some are for Windows alone: only there is `C:\` a disk, with folders between the `\`.
    use super::*;
    use finder_core::{FinderConfig, SortColumn, SortOrder, TagStore};
    use shell_ports::FsEntryRaw;

    fn sample_controller() -> FinderController {
        let mut model = FinderModel::new(
            FinderConfig::default(),
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")),
            0,
        );
        let entries = vec![
            FileEntry::from_raw(
                FsEntryRaw {
                    name: "Documents".to_string(),
                    path: PathBuf::from(r"C:\Users\Deon\Documents"),
                    is_dir: true,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 0,
                    modified_unix_secs: 1_700_000_000,
                    created_unix_secs: 1_700_000_000,
                    accessed_unix_secs: 0,
                    extension: String::new(),
                },
                Vec::new(),
            ),
            FileEntry::from_raw(
                FsEntryRaw {
                    name: "readme.md".to_string(),
                    path: PathBuf::from(r"C:\Users\Deon\readme.md"),
                    is_dir: false,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 1200,
                    modified_unix_secs: 1_700_000_100,
                    created_unix_secs: 1_700_000_100,
                    accessed_unix_secs: 0,
                    extension: "md".to_string(),
                },
                Vec::new(),
            ),
        ];
        model.active_tab_mut().set_entries(
            entries,
            SortColumn::Name,
            SortOrder::Asc,
            true,
            Some(104 * 1024 * 1024 * 1024),
        );
        FinderController::new(model, 1280.0, 800.0, 1.0)
    }

    #[test]
    fn traffic_lights_act_on_release_over_the_same_light() {
        let mut ctrl = sample_controller();
        let min = ctrl.layout.traffic_lights.minimize;
        let (x, y) = (min.center_x(), min.center_y());
        let none = Modifiers::default();
        let down = ctrl.handle_input(UiInput::PointerDown { x, y, button: MouseButton::Left, mods: none });
        assert!(!down.contains(&FinderEffect::MinimizeWindow), "nothing happens on press");
        let up = ctrl.handle_input(UiInput::PointerUp { x, y, button: MouseButton::Left, mods: none });
        assert!(up.contains(&FinderEffect::MinimizeWindow));

        // Dragged off the light before letting go: cancelled, as on macOS.
        let _ = ctrl.handle_input(UiInput::PointerDown { x, y, button: MouseButton::Left, mods: none });
        let off = ctrl.handle_input(UiInput::PointerUp { x: x + 200.0, y: y + 200.0, button: MouseButton::Left, mods: none });
        assert!(!off.contains(&FinderEffect::MinimizeWindow));
    }

    #[test]
    fn keyboard_nav_quick_look_and_rename_work() {
        let mut ctrl = sample_controller();
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Down,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.model.active_tab().selection.primary_index(), Some(0));

        // Space triggers Quick Look load effect
        let eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Space,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.quick_look.is_some());
        assert!(eff.iter().any(|e| matches!(e, FinderEffect::LoadQuickLook(_))));

        // Escape closes Quick Look
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Escape,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.quick_look.is_none());

        // Move to readme.md and test F2 inline rename
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Down,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::F2,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.rename.is_some());
        ctrl.handle_input(UiInput::CharInput('n'));
        ctrl.handle_input(UiInput::CharInput('e'));
        ctrl.handle_input(UiInput::CharInput('w'));
        let eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Enter,
            mods: Modifiers::default(),
        });
        assert!(eff.iter().any(|e| matches!(
            e,
            FinderEffect::RenamePath { new_name, .. } if new_name == "new.md"
        )));
    }

    #[test]
    #[cfg(windows)]
    fn drag_and_drop_emits_move_effect_onto_folder() {
        let mut ctrl = sample_controller();
        let row1 = ctrl.layout.list_rows[1].pill_rect;
        let row0 = ctrl.layout.list_rows[0].pill_rect;

        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: row1.center_x(),
            y: row1.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::PointerMove {
            x: row0.center_x(),
            y: row0.center_y(),
            mods: Modifiers::default(),
        });
        let eff = ctrl.handle_input(UiInput::PointerUp {
            x: row0.center_x(),
            y: row0.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(eff.iter().any(|e| matches!(
            e,
            FinderEffect::MoveItems { sources, dst_dir }
            if sources == &[PathBuf::from(r"C:\Users\Deon\readme.md")]
                && dst_dir == &PathBuf::from(r"C:\Users\Deon\Documents")
        )));
    }

    #[test]
    fn network_drive_shows_immediate_connecting_and_supports_cancel_and_retry() {
        let mut ctrl = sample_controller();
        ctrl.model.drives.push(shell_ports::DriveVolume {
            root_path: PathBuf::from(r"P:\"),
            label: String::new(),
            display_name: "Network Drive (P:)".to_string(),
            total_bytes: 0,
            free_bytes: 0,
            kind: shell_ports::DiskKind::Server,
            ..Default::default()
        });

        let mut effects = Vec::new();
        ctrl.navigate_to(FinderLocation::Directory(PathBuf::from(r"P:\")), &mut effects);
        assert!(ctrl.model.active_tab().is_loading);
        assert!(ctrl.model.active_tab().visible_len() == 0);
        assert!(
            ctrl.model
                .active_tab()
                .loading_message
                .as_deref()
                .unwrap_or("")
                .contains("Connecting")
        );
        assert_eq!(
            ctrl.model.drive_state_for_path(std::path::Path::new(r"P:\")),
            Some(&DriveConnectionState::Connecting)
        );
        assert!(ctrl.is_animating());
        assert!(ctrl.layout.status_action_btn.is_some());

        // Simulate failure then click "Try Again"
        ctrl.model.active_tab_mut().is_loading = false;
        ctrl.model.active_tab_mut().load_error = Some("Network Drive (P:) is offline.".to_string());
        ctrl.model.set_drive_state(
            std::path::Path::new(r"P:\"),
            DriveConnectionState::Failed("offline".to_string()),
        );
        ctrl.recompute_layout();
        let retry_btn = ctrl.layout.status_action_btn.expect("retry button");
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: retry_btn.center_x(),
            y: retry_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let retry_eff = ctrl.handle_input(UiInput::PointerUp {
            x: retry_btn.center_x(),
            y: retry_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.active_tab().is_loading);
        assert!(ctrl.model.active_tab().load_error.is_none());
        assert!(retry_eff.iter().any(|e| matches!(e, FinderEffect::LoadLocation { .. })));
    }

    /// `many` files, in a window that is wide enough for all of the toolbar.
    fn controller_with(many: usize) -> FinderController {
        let mut ctrl = sample_controller();
        let entries = (0..many)
            .map(|i| {
                let name = format!("{i:04}.txt");
                let raw = FsEntryRaw {
                    path: PathBuf::from(r"C:\Users\Deon").join(&name),
                    name,
                    is_dir: false,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 10,
                    modified_unix_secs: 1_700_000_000,
                    created_unix_secs: 1_700_000_000,
                    accessed_unix_secs: 0,
                    extension: "txt".to_string(),
                };
                FileEntry::from_raw(raw, Vec::new())
            })
            .collect();
        ctrl.model.active_tab_mut().set_entries(entries, SortColumn::Name, SortOrder::Asc, true, None);
        ctrl.recompute_layout();
        ctrl
    }

    fn press(ctrl: &mut FinderController, key: KeyCode, mods: Modifiers) -> Vec<FinderEffect> {
        ctrl.handle_input(UiInput::KeyDown { key, mods })
    }

    #[test]
    fn the_gallery_shows_the_chosen_file_and_is_told_once() {
        let mut ctrl = controller_with(3);
        press(&mut ctrl, KeyCode::Char('4'), Modifiers { ctrl: true, ..Default::default() });
        assert_eq!(ctrl.model.config.view_mode, ViewMode::Gallery);
        // With none chosen it is the first one, and what is in it is asked for a single time.
        assert_eq!(ctrl.follow_gallery().map(|file| file.name).as_deref(), Some("0000.txt"));
        assert!(ctrl.follow_gallery().is_none());
        press(&mut ctrl, KeyCode::Right, Modifiers::default());
        assert_eq!(ctrl.follow_gallery().map(|file| file.name).as_deref(), Some("0001.txt"));
        press(&mut ctrl, KeyCode::Up, Modifiers::default());
        assert_eq!(ctrl.follow_gallery().map(|file| file.name).as_deref(), Some("0000.txt"));

        // A click on the large one, or beside the few in the row, leaves it chosen.
        let gallery = ctrl.layout.gallery.expect("the gallery");
        for (x, y) in [
            (gallery.stage.center_x(), gallery.stage.center_y()),
            (gallery.strip.x + 2.0, gallery.strip.center_y()),
        ] {
            ctrl.handle_input(UiInput::PointerDown { x, y, button: MouseButton::Left, mods: Modifiers::default() });
            ctrl.handle_input(UiInput::PointerUp { x, y, button: MouseButton::Left, mods: Modifiers::default() });
            assert_eq!(ctrl.model.active_tab().selection.primary_index(), Some(0));
        }

        press(&mut ctrl, KeyCode::Char('2'), Modifiers { ctrl: true, ..Default::default() });
        assert!(ctrl.follow_gallery().is_none());
        assert!(ctrl.model.gallery.is_none());
    }

    /// Files of these names, seen as icons.
    fn controller_with_files(names: &[(&str, bool)]) -> FinderController {
        let mut ctrl = sample_controller();
        ctrl.model.window_focused = true;
        let entries = names
            .iter()
            .map(|&(name, is_dir)| {
                let raw = FsEntryRaw {
                    name: name.to_string(),
                    path: PathBuf::from(r"C:\Users\Deon").join(name),
                    is_dir,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 10,
                    modified_unix_secs: 1_700_000_000,
                    created_unix_secs: 1_700_000_000,
                    accessed_unix_secs: 0,
                    extension: name.rsplit('.').next().unwrap_or_default().to_string(),
                };
                FileEntry::from_raw(raw, Vec::new())
            })
            .collect();
        ctrl.model.active_tab_mut().set_entries(entries, SortColumn::Name, SortOrder::Asc, true, None);
        press(&mut ctrl, KeyCode::Char('1'), Modifiers { ctrl: true, ..Default::default() });
        ctrl.recompute_layout();
        ctrl
    }

    #[test]
    fn a_film_plays_under_the_pointer_and_nowhere_else() {
        let mut ctrl = controller_with_files(&[("a.mp4", false), ("b.png", false), ("c.mov", false), ("films.mkv", true)]);
        assert_eq!(ctrl.model.config.view_mode, ViewMode::Icons);
        let mut over = Vec::new();
        for idx in 0..4 {
            let cell = *ctrl.layout.icon_cells.iter().find(|cell| cell.visible_idx == idx).expect("a cell");
            let (x, y) = (cell.icon_rect.center_x(), cell.icon_rect.center_y());
            ctrl.handle_input(UiInput::PointerMove { x, y, mods: Modifiers::default() });
            if let Some(film) = ctrl.film_to_play() {
                assert_eq!(film.rect, cell.icon_rect);
                assert!(!film.is_large);
                over.push(film.entry.name.clone());
            }
        }
        assert_eq!(over, ["a.mp4", "c.mov"], "no photo, and no folder that is called as one");

        let is_film = |cell: &&crate::layout::IconCellLayout| {
            ctrl.model.active_tab().visible_entry(cell.visible_idx).is_some_and(|entry| entry.name == "a.mp4")
        };
        let film = *ctrl.layout.icon_cells.iter().find(is_film).expect("the film");
        let (x, y) = (film.icon_rect.center_x(), film.icon_rect.center_y());
        ctrl.handle_input(UiInput::PointerMove { x, y, mods: Modifiers::default() });
        assert!(ctrl.film_to_play().is_some());
        ctrl.model.window_focused = false;
        assert!(ctrl.film_to_play().is_none(), "the user is in another window");
        ctrl.model.window_focused = true;
        ctrl.set_reduced_motion(true);
        assert!(ctrl.film_to_play().is_none());
        ctrl.set_reduced_motion(false);
        ctrl.handle_input(UiInput::PointerLeave);
        assert!(ctrl.film_to_play().is_none());
    }

    #[test]
    fn the_gallery_and_quick_look_play_the_film_they_show() {
        let mut ctrl = controller_with_files(&[("a.mp4", false), ("b.png", false)]);
        let still = || QuickLookContent::Image {
            bitmap: shell_core::IconBitmap::new(2, 2, vec![0xFF_000000; 4]),
            natural_width: 2,
            natural_height: 2,
        };
        press(&mut ctrl, KeyCode::Char('4'), Modifiers { ctrl: true, ..Default::default() });
        ctrl.follow_gallery().expect("the film is asked for");
        let stage = ctrl.layout.gallery.expect("the gallery").stage;
        let (x, y) = (stage.center_x(), stage.center_y());
        ctrl.handle_input(UiInput::PointerMove { x, y, mods: Modifiers::default() });
        assert!(ctrl.film_to_play().is_none(), "not before its picture is there");
        ctrl.model.gallery.as_mut().expect("the gallery").content = still();
        let film = ctrl.film_to_play().expect("it plays");
        assert!(film.is_large && film.rect == stage);

        // Quick Look plays by itself: it was opened to look at that file.
        press(&mut ctrl, KeyCode::Space, Modifiers::default());
        ctrl.handle_input(UiInput::PointerLeave);
        assert!(ctrl.film_to_play().is_none());
        ctrl.model.quick_look.as_mut().expect("Quick Look").content = still();
        let body = ctrl.layout.quick_look.as_ref().expect("its sheet").body_rect;
        assert!(ctrl.film_to_play().is_some_and(|film| film.is_large && film.rect == body));
        press(&mut ctrl, KeyCode::Escape, Modifiers::default());
        assert!(ctrl.film_to_play().is_none());
    }

    #[test]
    fn the_gallery_row_keeps_the_chosen_file_in_the_middle() {
        let mut ctrl = controller_with(400);
        press(&mut ctrl, KeyCode::Char('4'), Modifiers { ctrl: true, ..Default::default() });
        let gallery = ctrl.layout.gallery.expect("the gallery");
        assert!(gallery.stage.bottom() <= gallery.name.y);
        assert!(gallery.name.bottom() <= gallery.strip.y + 0.5);
        assert!(gallery.strip.bottom() <= ctrl.layout.content_viewport.bottom() + 0.5);

        ctrl.model.active_tab_mut().selection.select_only(200);
        press(&mut ctrl, KeyCode::Right, Modifiers::default());
        for _ in 0..600 {
            ctrl.step_animations(1.0 / 60.0);
        }
        let cell = ctrl.layout.icon_cells.iter().find(|cell| cell.visible_idx == 201).expect("on screen");
        assert!((cell.rect.center_x() - gallery.strip.center_x()).abs() <= 1.5);
        assert!(ctrl.layout.icon_cells.len() < 60, "only what is seen is laid out");
        let (x, y) = (cell.rect.center_x(), cell.rect.center_y());
        assert_eq!(hit_test(&ctrl.layout, x, y), FinderHitTarget::IconCell(201));

        // The wheel over the row moves it, and nothing else is drawn again.
        ctrl.take_dirty();
        ctrl.handle_input(UiInput::Wheel { x, y, delta_x: 0.0, delta_y: -1.0, mods: Modifiers::default() });
        ctrl.step_animations(1.0 / 60.0);
        assert_eq!(ctrl.take_dirty(), DirtyRegion::CONTENT);
        let repaint = ctrl.taken_repaint();
        assert!(!repaint.is_all() && repaint.parts().iter().all(|part| part.y >= gallery.strip.y - 1.0));
    }

    #[test]
    fn the_arrows_in_a_column_open_folders_and_keep_what_is_chosen_in_view() {
        let mut ctrl = sample_controller();
        let config = ctrl.model.config.clone();
        let files: Vec<FileEntry> = {
            let many = controller_with(300);
            many.model.active_tab().entries.clone()
        };
        let mut entries = ctrl.model.active_tab().entries.clone();
        entries.extend(files);
        ctrl.model.active_tab_mut().set_entries(
            entries,
            config.sort_column,
            config.sort_order,
            config.folders_first,
            None,
        );
        press(&mut ctrl, KeyCode::Char('3'), Modifiers { ctrl: true, ..Default::default() });
        let effects = press(&mut ctrl, KeyCode::Down, Modifiers::default());
        assert!(
            effects.iter().any(|effect| matches!(effect, FinderEffect::LoadMillerColumn { col_idx: 1, .. })),
            "the folder that is chosen opens beside: {effects:?}"
        );
        for _ in 0..120 {
            press(&mut ctrl, KeyCode::Down, Modifiers::default());
        }
        for _ in 0..600 {
            ctrl.step_animations(1.0 / 60.0);
        }
        let chosen = ctrl.model.active_tab().miller_columns[0].selected_index.expect("one is chosen");
        assert!(chosen > 100);
        ctrl.recompute_layout();
        let view = ctrl.layout.content_viewport;
        let row = ctrl.layout.miller_columns[0].rows.iter().find(|row| row.visible_idx == chosen);
        assert!(row.is_some_and(|row| row.rect.y >= view.y - 1.0 && row.rect.bottom() <= view.bottom() + 1.0));
    }

    fn click(ctrl: &mut FinderController, (x, y): (f32, f32)) -> Vec<FinderEffect> {
        let (button, mods) = (MouseButton::Left, Modifiers::default());
        let mut effects = ctrl.handle_input(UiInput::PointerDown { x, y, button, mods });
        effects.extend(ctrl.handle_input(UiInput::PointerUp { x, y, button, mods }));
        effects
    }

    /// Lets `secs` go by, as the window does.
    fn wait_for(ctrl: &mut FinderController, secs: f32) -> Vec<FinderEffect> {
        let mut effects = Vec::new();
        for _ in 0..(secs * 60.0) as usize {
            effects.extend(ctrl.after_a_while(1.0 / 60.0));
            ctrl.step_animations(1.0 / 60.0);
        }
        effects
    }

    #[test]
    fn a_second_click_on_the_name_writes_in_it() {
        let mut ctrl = sample_controller();
        ctrl.handle_input(UiInput::FocusChanged(true));
        ctrl.in_front_since = None;
        let row = ctrl.layout.list_rows[1].rect;
        let name = (ctrl.layout.list_columns[0].rect.x + ctrl.layout.row_height * 1.1 + 6.0, row.center_y());
        click(&mut ctrl, name);
        wait_for(&mut ctrl, 1.0);
        assert!(ctrl.model.rename.is_none(), "the first one only chooses the file");
        // Beside the name it is chosen again, and no more.
        click(&mut ctrl, (row.right() - 20.0, row.center_y()));
        wait_for(&mut ctrl, 1.0);
        assert!(ctrl.model.rename.is_none());
        // Two in a row open it.
        click(&mut ctrl, name);
        ctrl.handle_input(UiInput::DoubleClick { x: name.0, y: name.1, mods: Modifiers::default() });
        wait_for(&mut ctrl, 1.0);
        assert!(ctrl.model.rename.is_none());

        click(&mut ctrl, name);
        assert!(ctrl.is_animating(), "the time that goes by is counted");
        wait_for(&mut ctrl, 0.2);
        assert!(ctrl.model.rename.is_none());
        wait_for(&mut ctrl, 0.6);
        assert!(ctrl.model.rename.is_some());
    }

    #[test]
    #[cfg(windows)]
    fn a_folder_opens_under_what_is_held_over_it() {
        let mut ctrl = sample_controller();
        let (folder, file) = (ctrl.layout.list_rows[0].rect, ctrl.layout.list_rows[1].rect);
        let (x, mods) = (file.x + 60.0, Modifiers::default());
        ctrl.handle_input(UiInput::PointerDown { x, y: file.center_y(), button: MouseButton::Left, mods });
        ctrl.handle_input(UiInput::PointerMove { x: x + 9.0, y: file.center_y(), mods });
        assert!(wait_for(&mut ctrl, 1.0).is_empty(), "a file is not opened by one held over it");
        ctrl.handle_input(UiInput::PointerMove { x, y: folder.center_y(), mods });
        assert!(wait_for(&mut ctrl, 0.3).is_empty());
        let effects = wait_for(&mut ctrl, 0.5);
        let documents = PathBuf::from(r"C:\Users\Deon\Documents");
        assert!(effects.iter().any(|effect| matches!(effect, FinderEffect::LoadLocation { .. })), "{effects:?}");
        assert_eq!(ctrl.model.active_tab().location.as_dir_path(), Some(documents.as_path()));
        assert!(ctrl.model.drag.is_some(), "it is still held");

        // Let go of beside the files, it goes into the folder that opened.
        let view = ctrl.layout.content_viewport;
        let (x, y) = (view.center_x(), view.bottom() - 60.0);
        ctrl.handle_input(UiInput::PointerMove { x, y, mods });
        let effects = ctrl.handle_input(UiInput::PointerUp { x, y, button: MouseButton::Left, mods });
        assert!(
            effects.iter().any(|effect| matches!(effect, FinderEffect::MoveItems { dst_dir, .. } if *dst_dir == documents)),
            "{effects:?}"
        );
    }

    #[test]
    #[cfg(windows)]
    fn files_of_another_window_go_to_the_folder_under_them() {
        let mut ctrl = sample_controller();
        let here = PathBuf::from(r"C:\Users\Deon");
        let folder = ctrl.layout.list_rows[0].rect;
        ctrl.files_over(Some((folder.x + 60.0, folder.center_y())));
        assert_eq!(ctrl.folder_for_a_drop(), Some(here.join("Documents")));
        let view = ctrl.layout.content_viewport;
        ctrl.files_over(Some((view.center_x(), view.bottom() - 60.0)));
        assert_eq!(ctrl.folder_for_a_drop(), Some(here.clone()));
        ctrl.files_over(None);
        assert!(ctrl.model.drag.is_none());
        assert_eq!(ctrl.folder_for_a_drop(), Some(here));
        assert!(!ctrl.is_animating());
    }

    #[test]
    fn a_list_goes_on_while_files_are_held_at_its_edge() {
        let mut ctrl = controller_with(500);
        let view = ctrl.layout.content_viewport;
        ctrl.files_over(Some((view.center_x(), view.bottom() - 4.0)));
        assert!(ctrl.is_animating());
        wait_for(&mut ctrl, 0.5);
        assert!(ctrl.content_scroll.offset() > 100.0);
        ctrl.files_over(Some((view.center_x(), view.y + 2.0)));
        wait_for(&mut ctrl, 2.0);
        assert_eq!(ctrl.content_scroll.offset(), 0.0);
        ctrl.files_over(None);
        wait_for(&mut ctrl, 3.0);
        assert!(!ctrl.is_animating(), "it rests again");
    }

    #[test]
    fn a_section_of_the_sidebar_folds_and_is_remembered() {
        let mut ctrl = sample_controller();
        ctrl.model.refresh_sidebar();
        ctrl.recompute_layout();
        let at = ctrl.model.sidebar_sections.iter().position(|section| section.key == "tags").expect("tags");
        let tall = ctrl.layout.sidebar_content_height;
        assert!(!ctrl.layout.sidebar_sections[at].items.is_empty());
        let title = ctrl.layout.sidebar_sections[at].title_row;
        let effects = click(&mut ctrl, (title.center_x(), title.center_y()));
        assert!(effects.contains(&FinderEffect::SaveConfig));
        assert_eq!(ctrl.model.config.folded_sections, ["tags"]);
        wait_for(&mut ctrl, 0.05);
        assert!(ctrl.layout.sidebar_sections[at].seen.is_some(), "on its way");
        wait_for(&mut ctrl, 1.0);
        assert!(ctrl.layout.sidebar_sections[at].items.is_empty());
        assert!(ctrl.layout.sidebar_content_height < tall);
        assert!(ctrl.model.folding.is_none());

        let title = ctrl.layout.sidebar_sections[at].title_row;
        click(&mut ctrl, (title.center_x(), title.center_y()));
        wait_for(&mut ctrl, 1.0);
        assert!(ctrl.model.config.folded_sections.is_empty());
        assert_eq!(ctrl.layout.sidebar_content_height, tall);
    }

    #[test]
    fn the_track_of_the_status_bar_sizes_the_icons() {
        let mut ctrl = controller_with(200);
        assert!(ctrl.layout.icon_size_track.is_none(), "only the icons have it");
        press(&mut ctrl, KeyCode::Char('1'), Modifiers { ctrl: true, ..Default::default() });
        let track = ctrl.layout.icon_size_track.expect("the track");
        let size = ctrl.layout.icon_size;
        let (y, button, mods) = (track.center_y(), MouseButton::Left, Modifiers::default());
        ctrl.handle_input(UiInput::PointerDown { x: track.right(), y, button, mods });
        assert_eq!(ctrl.model.config.user_zoom_scale, 2.0);
        assert!(ctrl.layout.icon_size > size);
        ctrl.handle_input(UiInput::PointerMove { x: track.x - 40.0, y, mods });
        assert_eq!(ctrl.model.config.user_zoom_scale, 0.75);
        let effects = ctrl.handle_input(UiInput::PointerUp { x: track.x - 40.0, y, button, mods });
        assert_eq!(effects, [FinderEffect::SaveConfig]);
    }

    #[test]
    fn zoom_scales_only_content_and_keeps_chrome_fixed() {
        let mut ctrl = sample_controller();
        let base_row_h = ctrl.layout.row_height;
        let base_icon_sz = ctrl.layout.icon_size;
        let base_sidebar = ctrl.layout.sidebar_rect;
        let base_toolbar = ctrl.layout.toolbar.rect;
        let base_tl = ctrl.layout.traffic_lights;
        let base_status = ctrl.layout.status_bar_rect;
        let base_header = ctrl.layout.list_header_rect;

        // Zoom in 5 times via Ctrl+Plus/Equal -> 1.5x content zoom
        let ctrl_mod = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        for i in 0..5 {
            let key = if i % 2 == 0 {
                KeyCode::Char('+')
            } else {
                KeyCode::Char('=')
            };
            let eff = ctrl.handle_input(UiInput::KeyDown { key, mods: ctrl_mod });
            assert!(eff.contains(&FinderEffect::SaveConfig));
        }
        assert!((ctrl.model.config.user_zoom_scale - 1.5).abs() < 1e-4);
        assert!((ctrl.layout.scale - 1.0).abs() < 1e-4, "UI chrome scale stays at DPI scale");
        assert!((ctrl.layout.content_scale - 1.5).abs() < 1e-4);
        assert!((ctrl.layout.row_height - (base_row_h * 1.5).round()).abs() <= 1.0);
        assert!((ctrl.layout.icon_size - (base_icon_sz * 1.5).round()).abs() <= 1.0);

        // Sidebar, toolbar, traffic lights, status bar, and column headers must NOT zoom.
        assert_eq!(ctrl.layout.sidebar_rect, base_sidebar);
        assert_eq!(ctrl.layout.toolbar.rect, base_toolbar);
        assert_eq!(ctrl.layout.traffic_lights, base_tl);
        assert_eq!(ctrl.layout.status_bar_rect, base_status);
        assert_eq!(ctrl.layout.list_header_rect, base_header);

        // Hit-testing fixed chrome and zoomed content matches accurately.
        let close_tl = ctrl.layout.traffic_lights.close;
        assert_eq!(
            hit_test(&ctrl.layout, close_tl.center_x(), close_tl.center_y()),
            FinderHitTarget::TrafficLight(crate::hit_test::TrafficLightKind::Close)
        );
        let row1 = ctrl.layout.list_rows[1].pill_rect;
        assert_eq!(
            hit_test(&ctrl.layout, row1.center_x(), row1.center_y()),
            FinderHitTarget::ListRow(1)
        );

        // Switch to Icon View and verify icon rects scale with content zoom while chrome stays fixed.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('1'),
            mods: ctrl_mod,
        });
        assert_eq!(ctrl.layout.sidebar_rect, base_sidebar);
        let zoomed_icon_w = ctrl.layout.icon_cells[0].icon_rect.width;
        assert!((zoomed_icon_w - (base_icon_sz * 1.5).round()).abs() <= 1.0);
        let cell0 = ctrl.layout.icon_cells[0].rect;
        assert_eq!(
            hit_test(&ctrl.layout, cell0.center_x(), cell0.center_y()),
            FinderHitTarget::IconCell(0)
        );

        // Ctrl+Scroll zooms out by one notch (1.5 -> 1.4) without scrolling content.
        let scroll_before = ctrl.content_scroll.target();
        let wheel_eff = ctrl.handle_input(UiInput::Wheel {
            x: cell0.center_x(),
            y: cell0.center_y(),
            delta_x: 0.0,
            delta_y: -1.0,
            mods: ctrl_mod,
        });
        assert!(wheel_eff.contains(&FinderEffect::SaveConfig));
        assert!((ctrl.model.config.user_zoom_scale - 1.4).abs() < 1e-4);
        assert_eq!(ctrl.content_scroll.target(), scroll_before);
        assert!(ctrl.layout.icon_cells[0].icon_rect.width < zoomed_icon_w);

        // Ctrl+Minus steps down, and Ctrl+0 resets to 1.0.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('-'),
            mods: ctrl_mod,
        });
        assert!((ctrl.model.config.user_zoom_scale - 1.3).abs() < 1e-4);

        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('0'),
            mods: ctrl_mod,
        });
        assert!((ctrl.model.config.user_zoom_scale - 1.0).abs() < 1e-4);
        assert!((ctrl.layout.icon_cells[0].icon_rect.width - base_icon_sz).abs() <= 1.0);

        // Clamping lower bound (0.75) and upper bound (2.0).
        for _ in 0..10 {
            let _ = ctrl.handle_input(UiInput::KeyDown {
                key: KeyCode::Char('-'),
                mods: ctrl_mod,
            });
        }
        assert!((ctrl.model.config.user_zoom_scale - 0.75).abs() < 1e-4);
        for _ in 0..20 {
            let _ = ctrl.handle_input(UiInput::KeyDown {
                key: KeyCode::Char('+'),
                mods: ctrl_mod,
            });
        }
        assert!((ctrl.model.config.user_zoom_scale - 2.0).abs() < 1e-4);
    }

    #[test]
    fn dragging_outside_window_cancels_internal_drag_and_emits_external_drag() {
        let mut ctrl = sample_controller();
        let row1 = ctrl.layout.list_rows[1].pill_rect;

        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: row1.center_x(),
            y: row1.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        // Activate drag inside window
        let _ = ctrl.handle_input(UiInput::PointerMove {
            x: row1.center_x() + 12.0,
            y: row1.center_y(),
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.drag.as_ref().is_some_and(|d| d.active));

        // Drag outside left window edge while holding Ctrl (copy mode)
        let eff = ctrl.handle_input(UiInput::PointerMove {
            x: -10.0,
            y: row1.center_y(),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        });
        assert!(ctrl.model.drag.is_none());
        assert!(eff.iter().any(|e| matches!(
            e,
            FinderEffect::StartExternalDrag { paths, copy_mode: true }
            if paths == &[PathBuf::from(r"C:\Users\Deon\readme.md")]
        )));
    }

    #[test]
    fn standardized_traffic_lights_confirm_on_release_and_chrome_hit_test_handles_resize() {
        let mut ctrl = sample_controller();
        let close = ctrl.layout.traffic_lights.close;

        // 8-edge resize border works when unmaximized, disabled when maximized
        assert_eq!(
            ctrl.chrome_hit_test(1.0, 1.0),
            ChromeHitTarget::Resize(mako_chrome::ResizeEdge::TopLeft)
        );
        ctrl.set_maximized(true);
        assert!(!matches!(
            ctrl.chrome_hit_test(1.0, 1.0),
            ChromeHitTarget::Resize(_)
        ));
        ctrl.set_maximized(false);

        // Press on Close captures without closing prematurely
        let down = ctrl.handle_input(UiInput::PointerDown {
            x: close.center_x(),
            y: close.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(down.is_empty());
        assert!(ctrl.chrome.is_capturing());

        // Dragging away and releasing cancels Close
        let _ = ctrl.handle_input(UiInput::PointerMove {
            x: 300.0,
            y: 300.0,
            mods: Modifiers::default(),
        });
        let cancel = ctrl.handle_input(UiInput::PointerUp {
            x: 300.0,
            y: 300.0,
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(cancel.is_empty());

        // Press + release inside Close emits CloseWindow
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: close.center_x(),
            y: close.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let confirm = ctrl.handle_input(UiInput::PointerUp {
            x: close.center_x(),
            y: close.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(confirm.contains(&FinderEffect::CloseWindow));
    }

    #[test]
    fn sidebar_pill_glides_and_settles_to_zero_idle() {
        let mut ctrl = sample_controller();
        ctrl.model.sidebar_sections = vec![finder_core::SidebarSection {
            key: "favorites",
            title: "Favorites".to_string(),
            items: vec![
                finder_core::SidebarItem {
                    id: "home".to_string(),
                    label: "Home".to_string(),
                    icon: finder_core::SidebarIconKind::Home,
                    location: FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")),
                },
                finder_core::SidebarItem {
                    id: "docs".to_string(),
                    label: "Documents".to_string(),
                    icon: finder_core::SidebarIconKind::Documents,
                    location: FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon\Documents")),
                },
            ],
        }];
        ctrl.recompute_layout();
        ctrl.snap_sidebar_physics();
        assert!(!ctrl.is_animating(), "initial Finder controller must idle at 0%");

        // Hover over the second sidebar row so the hover pill starts gliding.
        let target_rect = ctrl
            .layout
            .sidebar_sections
            .iter()
            .flat_map(|s| s.items.iter())
            .nth(1)
            .map(|it| it.rect)
            .expect("at least 2 sidebar items");
        let _ = ctrl.handle_input(UiInput::PointerMove {
            x: target_rect.center_x(),
            y: target_rect.center_y(),
            mods: Modifiers::default(),
        });
        assert!(ctrl.is_animating(), "hovering a sidebar row must animate the hover pill");

        // Step animation clock until settled.
        for _ in 0..180 {
            let _ = ctrl.step_animations(1.0 / 120.0);
        }
        assert!(ctrl.sidebar_motion().hover_alpha > 0.9);
        assert!(!ctrl.is_animating(), "hovered sidebar pill must settle to 0% idle");

        // Leave sidebar and settle back to 0% idle.
        let _ = ctrl.handle_input(UiInput::PointerLeave);
        for _ in 0..180 {
            let _ = ctrl.step_animations(1.0 / 120.0);
        }
        assert!(ctrl.sidebar_motion().hover_alpha < 0.01);
        assert!(!ctrl.is_animating(), "sidebar pill must settle back to 0% idle");
    }

    #[test]
    #[cfg(windows)]
    fn path_bar_clicks_drag_drop_and_toggle_work() {
        let mut ctrl = sample_controller();
        assert!(ctrl.layout.path_bar_rect.is_some());
        // C:\Users\Deon -> [This PC, Drive (C:), Users, Deon]
        assert_eq!(ctrl.layout.path_segments.len(), 4);

        // Drag readme.md onto "Users" breadcrumb segment emits MoveItems to C:\Users
        let row1 = ctrl.layout.list_rows[1].pill_rect;
        let users_seg = ctrl.layout.path_segments[2].rect;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: row1.center_x(),
            y: row1.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::PointerMove {
            x: users_seg.center_x(),
            y: users_seg.center_y(),
            mods: Modifiers::default(),
        });
        let drop_eff = ctrl.handle_input(UiInput::PointerUp {
            x: users_seg.center_x(),
            y: users_seg.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(drop_eff.iter().any(|e| matches!(
            e,
            FinderEffect::MoveItems { sources, dst_dir }
            if sources == &[PathBuf::from(r"C:\Users\Deon\readme.md")]
                && dst_dir == &PathBuf::from(r"C:\Users")
        )));

        // Middle-clicking "Users" opens C:\Users in a new tab
        let tab_eff = ctrl.handle_input(UiInput::PointerDown {
            x: users_seg.center_x(),
            y: users_seg.center_y(),
            button: MouseButton::Middle,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.model.tabs.len(), 2);
        assert_eq!(
            ctrl.model.active_tab().location,
            FinderLocation::Directory(PathBuf::from(r"C:\Users"))
        );
        assert!(tab_eff.iter().any(|e| matches!(e, FinderEffect::LoadLocation { .. })));

        // Left-clicking Drive (C:) navigates to C:\
        let drive_seg = ctrl.layout.path_segments[1].rect;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: drive_seg.center_x(),
            y: drive_seg.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let nav_eff = ctrl.handle_input(UiInput::PointerUp {
            x: drive_seg.center_x(),
            y: drive_seg.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert_eq!(
            ctrl.model.active_tab().location,
            FinderLocation::Directory(PathBuf::from(r"C:\"))
        );
        assert!(nav_eff.iter().any(|e| matches!(e, FinderEffect::LoadLocation { .. })));

        // Ctrl+Shift+P toggles Path Bar off and persists config
        let toggle_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('p'),
            mods: Modifiers {
                ctrl: true,
                shift: true,
                alt: false,
            },
        });
        assert!(!ctrl.model.config.show_path_bar);
        assert!(ctrl.layout.path_bar_rect.is_none());
        assert!(toggle_eff.contains(&FinderEffect::SaveConfig));
    }

    #[test]
    fn go_to_folder_modal_opens_completes_submits_and_dismisses_at_zero_idle() {
        let mut ctrl = sample_controller();
        let eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('g'),
            mods: Modifiers {
                ctrl: true,
                shift: true,
                alt: false,
            },
        });
        assert!(ctrl.model.go_to_folder.is_some());
        assert!(ctrl.layout.go_to_folder.is_some());
        assert!(!ctrl.is_animating(), "Go to Folder static caret stays 0% GPU at idle");
        assert!(eff.iter().any(|e| matches!(e, FinderEffect::QueryPathCompletions { .. })));

        // Typing replaces initial selection and queries completions
        let eff2 = ctrl.handle_input(UiInput::CharInput('~'));
        assert_eq!(ctrl.model.go_to_folder.as_ref().unwrap().text(), "~");
        assert!(eff2.iter().any(|e| matches!(
            e,
            FinderEffect::QueryPathCompletions { input } if input == "~"
        )));

        // Simulate worker returning suggestions, then Down + Tab + Enter
        ctrl.model
            .go_to_folder
            .as_mut()
            .unwrap()
            .set_suggestions(vec![PathBuf::from(r"C:\Users\Deon\Downloads")]);
        ctrl.recompute_layout();
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Down,
            mods: Modifiers::default(),
        });
        let tab_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Tab,
            mods: Modifiers::default(),
        });
        assert_eq!(
            ctrl.model.go_to_folder.as_ref().unwrap().text(),
            r"C:\Users\Deon\Downloads\"
        );
        assert!(tab_eff.iter().any(|e| matches!(e, FinderEffect::QueryPathCompletions { .. })));

        let submit_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Enter,
            mods: Modifiers::default(),
        });
        assert!(submit_eff.iter().any(|e| matches!(
            e,
            FinderEffect::SubmitGoToFolder { input } if input == r"C:\Users\Deon\Downloads\"
        )));

        // Escape closes cleanly
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Escape,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.go_to_folder.is_none());
        assert!(ctrl.layout.go_to_folder.is_none());
    }

    #[test]
    fn back_forward_shortcuts_and_scroll_restoration_work() {
        let mut ctrl = sample_controller();
        // Give enough height to scroll
        ctrl.content_scroll.set_bounds(2000.0, 500.0);
        ctrl.content_scroll.jump_to(320.0);

        let mut effects = Vec::new();
        ctrl.navigate_to(
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon\Documents")),
            &mut effects,
        );
        assert_eq!(ctrl.content_scroll.offset(), 0.0);

        // Ctrl+[ navigates back and queues scroll restoration
        let back_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('['),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        });
        assert!(back_eff.iter().any(|e| matches!(e, FinderEffect::LoadLocation { .. })));
        assert_eq!(
            ctrl.model.active_tab().location,
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon"))
        );

        // Simulate BrowserForward returning to Documents
        let fwd_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::BrowserForward,
            mods: Modifiers::default(),
        });
        assert!(fwd_eff.iter().any(|e| matches!(e, FinderEffect::LoadLocation { .. })));
        assert_eq!(
            ctrl.model.active_tab().location,
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon\Documents"))
        );

        // BrowserBack returns to Deon
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::BrowserBack,
            mods: Modifiers::default(),
        });
        assert_eq!(
            ctrl.model.active_tab().location,
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon"))
        );
    }

    #[test]
    fn batch_rename_duplicate_and_undo_redo_shortcuts_work() {
        let mut ctrl = sample_controller();
        // Select both entries (Documents and readme.md)
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('a'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        });
        assert_eq!(ctrl.model.active_tab().selection.len(), 2);

        // Ctrl+D emits DuplicateItems for both
        let dup_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('d'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        });
        assert!(dup_eff.iter().any(|e| matches!(
            e,
            FinderEffect::DuplicateItems { sources } if sources.len() == 2
        )));

        // F2 with 2+ selected opens Batch Rename modal (0% GPU at idle)
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::F2,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.batch_rename.is_some());
        assert!(ctrl.layout.batch_rename.is_some());
        assert!(!ctrl.is_animating());

        // Click Format mode, type prefix "Doc", Tab to start number, Enter to apply
        let fmt_btn = ctrl.layout.batch_rename.as_ref().unwrap().mode_format_btn;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: fmt_btn.center_x(),
            y: fmt_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::PointerUp {
            x: fmt_btn.center_x(),
            y: fmt_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        for ch in ['I', 't', 'e', 'm'] {
            let _ = ctrl.handle_input(UiInput::CharInput(ch));
        }
        let apply_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Enter,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.batch_rename.is_none());
        assert!(apply_eff.iter().any(|e| matches!(
            e,
            FinderEffect::BatchRename { pairs }
            if pairs.len() == 2 && pairs[0].1 == "Item 1" && pairs[1].1 == "Item 2.md"
        )));

        // Ctrl+Z with empty stack sets status notice; with action emits PerformUndo
        let empty_undo = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('z'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        });
        assert!(empty_undo.is_empty());
        assert!(ctrl.model.active_tab().status_notice.is_some());

        let act = UndoAction::CreateFolder {
            path: PathBuf::from(r"C:\Users\Deon\Test"),
        };
        ctrl.model.undo_stack.push(act.clone());
        let undo_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('z'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        });
        assert!(undo_eff.contains(&FinderEffect::PerformUndo(act.clone())));

        ctrl.model.undo_stack.push_redo(act.clone());
        let redo_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('y'),
            mods: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        });
        assert!(redo_eff.contains(&FinderEffect::PerformRedo(act)));
    }

    #[test]
    fn preview_inspector_toggle_tags_quick_actions_and_pdf_quick_look_work() {
        let mut ctrl = sample_controller();
        assert!(ctrl.layout.preview_inspector.is_none());

        // Ctrl+Shift+I toggles Preview Inspector on and persists config
        let eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('i'),
            mods: Modifiers {
                ctrl: true,
                shift: true,
                alt: false,
            },
        });
        assert!(ctrl.model.config.show_preview_pane);
        assert!(eff.contains(&FinderEffect::SaveConfig));
        let insp = ctrl.layout.preview_inspector.expect("preview inspector visible");
        assert!(insp.rect.x >= ctrl.layout.content_viewport.right() - 1.0);

        // Select readme.md and click tag dot 0 (Red) inside Inspector
        ctrl.model.active_tab_mut().selection.select_only(1);
        let red_dot = insp.tag_dots[0];
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: red_dot.center_x(),
            y: red_dot.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let tag_eff = ctrl.handle_input(UiInput::PointerUp {
            x: red_dot.center_x(),
            y: red_dot.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(tag_eff.contains(&FinderEffect::SaveTags));
        assert_eq!(
            ctrl.model.tag_store.tags_for(std::path::Path::new(r"C:\Users\Deon\readme.md")),
            vec![TagColor::Red]
        );

        // Click Quick Look action inside Inspector
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: insp.action_quick_look.center_x(),
            y: insp.action_quick_look.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let ql_eff = ctrl.handle_input(UiInput::PointerUp {
            x: insp.action_quick_look.center_x(),
            y: insp.action_quick_look.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.quick_look.is_some());
        assert!(ql_eff.iter().any(|e| matches!(e, FinderEffect::LoadQuickLook(_))));

        // Simulate multi-page PDF loaded in Quick Look and press Down arrow -> loads page 1
        ctrl.model.quick_look.as_mut().unwrap().content = QuickLookContent::PdfPage {
            bitmap: shell_core::IconBitmap {
                width: 4,
                height: 4,
                bgra_premul: vec![0xFF; 64],
            },
            page_index: 0,
            page_count: 5,
        };
        ctrl.recompute_layout();
        let page_eff = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Down,
            mods: Modifiers::default(),
        });
        assert!(page_eff.iter().any(|e| matches!(
            e,
            FinderEffect::LoadQuickLookPdfPage { page_index: 1, .. }
        )));

        // Pinned sidebar favorites deduplicate and unpin cleanly
        assert!(ctrl.model.pin_favorite(PathBuf::from(r"C:\Projects")));
        assert!(!ctrl.model.pin_favorite(PathBuf::from(r"c:\projects\")));
        assert!(ctrl.model.is_pinned_favorite(std::path::Path::new(r"C:\Projects")));
        assert!(ctrl.model.unpin_favorite(std::path::Path::new(r"C:\Projects")));
        assert!(!ctrl.model.is_pinned_favorite(std::path::Path::new(r"C:\Projects")));
    }

    #[test]
    fn in_place_reload_preserves_scroll_and_selection_without_jumping_to_top() {
        let mut model = FinderModel::new(
            FinderConfig::default(),
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon\BigFolder")),
            0,
        );
        let mut entries: Vec<FileEntry> = (0..60)
            .map(|i| {
                let name = format!("file_{i:02}.txt");
                let path = PathBuf::from(format!(r"C:\Users\Deon\BigFolder\{name}"));
                FileEntry::from_raw(
                    FsEntryRaw {
                        name,
                        path,
                        is_dir: false,
                        is_hidden: false,
                        is_system: false,
                        is_symlink: false,
                        size_bytes: 1024,
                        modified_unix_secs: 1_700_000_000 + i as i64,
                        created_unix_secs: 1_700_000_000,
                        accessed_unix_secs: 0,
                        extension: "txt".to_string(),
                    },
                    Vec::new(),
                )
            })
            .collect();
        model
            .active_tab_mut()
            .set_entries(entries.clone(), SortColumn::Name, SortOrder::Asc, true, None);

        let mut ctrl = FinderController::new(model, 960.0, 520.0, 1.0);
        ctrl.content_scroll.jump_to(420.0);
        ctrl.recompute_layout();
        assert!((ctrl.content_scroll.offset() - 420.0).abs() < 0.5);

        // Select file_35.txt
        ctrl.model.active_tab_mut().selection.select_only(35);
        let active_id = ctrl.model.active_tab().id;

        // First reload (e.g. MutationDone after Duplicate) keeps entries on screen, stays idle,
        // and does not clamp scroll to 0.
        let mut eff1 = Vec::new();
        ctrl.reload_active_tab(&mut eff1);
        assert!(eff1.iter().any(|e| matches!(e, FinderEffect::LoadLocation { .. })));
        assert!(!ctrl.model.active_tab().entries.is_empty());
        assert!(!ctrl.is_animating(), "in-place refresh must keep 0% GPU at idle");
        assert!((ctrl.content_scroll.offset() - 420.0).abs() < 0.5);

        // Back-to-back reload (e.g. Win32DirWatcher DirectoryChanged) preserves the saved scroll.
        let mut eff2 = Vec::new();
        ctrl.reload_active_tab(&mut eff2);

        // New item inserted BEFORE file_35.txt (shifting indices) and load completes.
        entries.push(FileEntry::from_raw(
            FsEntryRaw {
                name: "file_00 copy.txt".to_string(),
                path: PathBuf::from(r"C:\Users\Deon\BigFolder\file_00 copy.txt"),
                is_dir: false,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 1024,
                modified_unix_secs: 1_700_000_999,
                created_unix_secs: 1_700_000_999,
                accessed_unix_secs: 0,
                extension: "txt".to_string(),
            },
            Vec::new(),
        ));
        ctrl.model
            .active_tab_mut()
            .set_entries(entries, SortColumn::Name, SortOrder::Asc, true, None);
        ctrl.recompute_layout();
        ctrl.apply_pending_restore_for_tab(active_id);

        // Scroll stays at 420.0 (never jumped to 0) and file_35.txt remains selected despite index shift.
        assert!((ctrl.content_scroll.offset() - 420.0).abs() < 0.5);
        assert!(!ctrl.is_animating());
        let selected = ctrl.selected_paths_for_active_view();
        assert_eq!(
            selected,
            vec![PathBuf::from(r"C:\Users\Deon\BigFolder\file_35.txt")]
        );
    }

    #[test]
    fn miller_inspector_resizes_on_window_resize_column_drag_and_scroll_clamp() {
        let mut ctrl = sample_controller();
        ctrl.model.config.view_mode = ViewMode::Columns;
        ctrl.model.active_tab_mut().select_miller_entry(0, 1); // readme.md (file)
        ctrl.handle_input(UiInput::Resized {
            width: 900.0,
            height: 520.0,
            dpi_scale: 1.0,
        });

        let initial = ctrl.layout.miller_inspector.expect("inspector visible");
        assert!((initial.rect.right() - ctrl.layout.content_viewport.right()).abs() <= 1.0);

        // Resize window wider and taller -> inspector & preview grow immediately
        ctrl.handle_input(UiInput::Resized {
            width: 1500.0,
            height: 860.0,
            dpi_scale: 1.0,
        });
        let expanded = ctrl.layout.miller_inspector.expect("expanded inspector");
        assert!(expanded.rect.width > initial.rect.width + 500.0);
        assert!(expanded.preview_rect.width > initial.preview_rect.width);
        assert!((expanded.rect.right() - ctrl.layout.content_viewport.right()).abs() <= 1.0);

        // Drag Miller column divider wider -> inspector shrinks smoothly to stay flush
        let div = ctrl.layout.miller_columns[0].divider_rect;
        ctrl.handle_input(UiInput::PointerDown {
            x: div.center_x(),
            y: div.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        ctrl.handle_input(UiInput::PointerMove {
            x: div.center_x() + 90.0,
            y: div.center_y(),
            mods: Modifiers::default(),
        });
        ctrl.handle_input(UiInput::PointerUp {
            x: div.center_x() + 90.0,
            y: div.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let after_drag = ctrl.layout.miller_inspector.expect("post-drag inspector");
        assert!(after_drag.rect.width < expanded.rect.width - 70.0);
        assert!((after_drag.rect.right() - ctrl.layout.content_viewport.right()).abs() <= 1.0);

        // Clicking inside inspector returns InspectorBackground and preserves selection
        let hit = hit_test(&ctrl.layout, after_drag.rect.center_x(), after_drag.rect.center_y());
        assert_eq!(hit, FinderHitTarget::InspectorBackground);
        ctrl.handle_input(UiInput::PointerDown {
            x: after_drag.rect.center_x(),
            y: after_drag.rect.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(ctrl.layout.miller_inspector.is_some());

        // Settle the toolbar view-switcher glide from switching to Columns, then confirm
        // vertical wheel over inspector stays 0% GPU idle (does not wake unused content_scroll).
        for _ in 0..240 {
            ctrl.step_animations(1.0 / 120.0);
        }
        assert!(!ctrl.is_animating());
        ctrl.handle_input(UiInput::Wheel {
            x: after_drag.rect.center_x(),
            y: after_drag.rect.center_y(),
            delta_x: 0.0,
            delta_y: -1.0,
            mods: Modifiers::default(),
        });
        assert!(!ctrl.is_animating(), "wheel over miller inspector must stay idle");

        // Shrink window so horizontal scroll activates, scroll right, then widen again ->
        // scroll clamps to 0 and layout immediately aligns flush on the resize frame.
        ctrl.handle_input(UiInput::Resized {
            width: 560.0,
            height: 500.0,
            dpi_scale: 1.0,
        });
        assert!(ctrl.miller_scroll_x.max_offset > 0.0);
        ctrl.miller_scroll_x.jump_to(ctrl.miller_scroll_x.max_offset);
        ctrl.recompute_layout();
        assert!(ctrl.miller_scroll_x.offset() > 0.0);

        ctrl.handle_input(UiInput::Resized {
            width: 1400.0,
            height: 760.0,
            dpi_scale: 1.0,
        });
        assert!(ctrl.miller_scroll_x.offset().abs() < 0.5);
        let final_insp = ctrl.layout.miller_inspector.expect("final inspector");
        assert!(
            (final_insp.rect.right() - ctrl.layout.content_viewport.right()).abs() <= 1.0,
            "inspector must snap flush to right edge immediately after scroll clamp on resize"
        );
    }

    #[test]
    fn release_to_confirm_controls_cancel_when_released_elsewhere() {
        let mut ctrl = sample_controller();
        let list_btn = ctrl.layout.toolbar.view_list_btn;
        let down = ctrl.handle_input(UiInput::PointerDown {
            x: list_btn.center_x(),
            y: list_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(down.is_empty(), "mode does not change on press");
        assert!(matches!(ctrl.model.config.view_mode, ViewMode::List));
        let _ = ctrl.handle_input(UiInput::PointerUp {
            x: 5.0,
            y: 5.0,
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(
            matches!(ctrl.model.config.view_mode, ViewMode::List),
            "releasing away from the segment cancels the click"
        );

        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: list_btn.center_x(),
            y: list_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::PointerUp {
            x: list_btn.center_x(),
            y: list_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(matches!(ctrl.model.config.view_mode, ViewMode::List));
    }

    #[test]
    fn search_quick_look_and_modals_capture_every_key() {
        let mut ctrl = sample_controller();
        ctrl.model.active_tab_mut().selection.select_only(1);

        // Search consumes Space/Delete/F2 instead of leaking them to file shortcuts.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('f'),
            mods: Modifiers { ctrl: true, ..Default::default() },
        });
        assert!(ctrl.model.active_tab().search_active);
        let _ = ctrl.handle_input(UiInput::CharInput('r'));
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Space,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Delete,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::F2,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.model.active_tab().search_query.text(), "r");
        assert!(ctrl.model.quick_look.is_none());
        assert!(ctrl.model.rename.is_none());
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Escape,
            mods: Modifiers::default(),
        });
        assert!(!ctrl.model.active_tab().search_active);

        // Quick Look swallows unrelated keys until dismissed.
        ctrl.model.active_tab_mut().selection.select_only(0);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Space,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.quick_look.is_some());
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Delete,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::F2,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.rename.is_none());
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Escape,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.quick_look.is_none());

        // Go to Folder edits text, ignores F2/Delete-as-trash.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('g'),
            mods: Modifiers { ctrl: true, shift: true, alt: false },
        });
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::F2,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Delete,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.go_to_folder.is_some());
        assert!(ctrl.model.rename.is_none());
        assert_eq!(ctrl.model.go_to_folder.as_ref().unwrap().text(), "");
    }

    #[test]
    fn ctrl_shift_tab_moves_backwards_and_rename_works_in_every_view() {
        let mut ctrl = sample_controller();
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('t'),
            mods: Modifiers { ctrl: true, ..Default::default() },
        });
        assert_eq!(ctrl.model.tabs.len(), 2);
        assert_eq!(ctrl.model.active_tab, 1);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Tab,
            mods: Modifiers { ctrl: true, ..Default::default() },
        });
        assert_eq!(ctrl.model.active_tab, 0);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Tab,
            mods: Modifiers { ctrl: true, shift: true, alt: false },
        });
        assert_eq!(ctrl.model.active_tab, 1);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Tab,
            mods: Modifiers { ctrl: true, shift: true, alt: false },
        });
        assert_eq!(ctrl.model.active_tab, 0);

        // Icon view: select icon cell then F2 opens inline rename for that entry.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('1'),
            mods: Modifiers { ctrl: true, ..Default::default() },
        });
        assert!(matches!(ctrl.model.config.view_mode, ViewMode::Icons));
        let cell = ctrl.layout.icon_cells[1].rect;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: cell.center_x(),
            y: cell.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::PointerUp {
            x: cell.center_x(),
            y: cell.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::F2,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.rename.is_some());
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Escape,
            mods: Modifiers::default(),
        });

        // Column view: select a Miller row then F2 opens inline rename for that path.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Char('3'),
            mods: Modifiers { ctrl: true, ..Default::default() },
        });
        assert!(matches!(ctrl.model.config.view_mode, ViewMode::Columns));
        assert!(ctrl.model.active_tab().miller_columns[0].entries.len() > 1);
        let row = ctrl.layout.miller_columns[0].rows[1].pill_rect;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: row.center_x(),
            y: row.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let _ = ctrl.handle_input(UiInput::PointerUp {
            x: row.center_x(),
            y: row.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let expected = ctrl.model.active_tab().miller_columns[0].entries[1]
            .path
            .clone();
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::F2,
            mods: Modifiers::default(),
        });
        assert_eq!(
            ctrl.model.rename.as_ref().map(|r| r.target_path.clone()),
            Some(expected)
        );
    }

    #[test]
    fn view_switcher_pill_glides_and_settles_and_honors_reduced_motion() {
        let mut ctrl = sample_controller();
        assert!(!ctrl.is_animating(), "initial Finder must be 0% idle");

        // Switching from List to Columns starts a gliding lens animation and settles to 0% idle.
        let mut effects = Vec::new();
        ctrl.switch_view_mode(ViewMode::Columns, &mut effects);
        assert!(ctrl.view_glide.is_moving());
        assert!(ctrl.is_animating());
        for _ in 0..240 {
            ctrl.step_animations(1.0 / 120.0);
        }
        assert!(!ctrl.view_glide.is_moving());
        assert!(!ctrl.is_animating(), "view switcher glide must settle to 0% idle");

        // With reduced motion enabled, switching view modes snaps immediately with 0% idle.
        ctrl.set_reduced_motion(true);
        ctrl.switch_view_mode(ViewMode::Icons, &mut effects);
        assert!(!ctrl.view_glide.is_moving());
        assert!(!ctrl.is_animating());
    }

    #[test]
    fn tab_order_cycles_toolbar_and_sidebar_with_keyboard_activation_and_escape() {
        let mut ctrl = sample_controller();
        ctrl.model.sidebar_sections = vec![finder_core::SidebarSection {
            key: "favorites",
            title: "Favorites".to_string(),
            items: vec![
                finder_core::SidebarItem {
                    id: "home".to_string(),
                    label: "Home".to_string(),
                    icon: finder_core::SidebarIconKind::Home,
                    location: FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")),
                },
                finder_core::SidebarItem {
                    id: "docs".to_string(),
                    label: "Documents".to_string(),
                    icon: finder_core::SidebarIconKind::Documents,
                    location: FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon\Documents")),
                },
            ],
        }];
        ctrl.recompute_layout();
        assert_eq!(ctrl.focus, FinderFocus::Content);

        // With empty history, Back & Forward are disabled so Tab lands on ToolbarViewIcons.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Tab,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.focus, FinderFocus::ToolbarViewIcons);

        // Right arrow moves to ToolbarViewList, Right again to ToolbarViewColumns, Space activates Columns.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Right,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.focus, FinderFocus::ToolbarViewList);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Right,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.focus, FinderFocus::ToolbarViewColumns);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Space,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.model.config.view_mode, ViewMode::Columns);

        // Shift+Tab from Content wraps around directly into Sidebar.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Escape,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.focus, FinderFocus::Content);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Tab,
            mods: Modifiers {
                shift: true,
                ..Default::default()
            },
        });
        assert_eq!(ctrl.focus, FinderFocus::Sidebar);
        assert!(ctrl.focused_sidebar_item().is_some());

        // Down moves focus inside sidebar; Enter triggers navigation; Escape returns to Content.
        let before = ctrl.sidebar_focus_idx;
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Down,
            mods: Modifiers::default(),
        });
        assert_ne!(ctrl.sidebar_focus_idx, before);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Escape,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.focus, FinderFocus::Content);
    }

    #[test]
    fn non_content_focus_blocks_file_shortcuts_and_capture_lost_cancels_press() {
        let mut ctrl = sample_controller();
        ctrl.model.config.view_mode = ViewMode::List;
        ctrl.recompute_layout();
        ctrl.model.active_tab_mut().selection.select_only(0);
        ctrl.focus = FinderFocus::ToolbarViewIcons;

        for (key, mods) in [
            (KeyCode::Delete, Modifiers::default()),
            (
                KeyCode::Delete,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            (KeyCode::Backspace, Modifiers::default()),
            (KeyCode::F2, Modifiers::default()),
        ] {
            let effects = ctrl.handle_input(UiInput::KeyDown { key, mods });
            assert!(
                effects.is_empty() && ctrl.model.rename.is_none(),
                "key {key:?} leaked from Toolbar focus into content: {effects:?}"
            );
        }

        // CaptureLost cancels active press without activating release target.
        let icons_btn = ctrl.layout.toolbar.view_icons_btn;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: icons_btn.center_x(),
            y: icons_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.pressed, FinderHitTarget::ToolbarViewIcons);
        let _ = ctrl.handle_input(UiInput::CaptureLost);
        assert_eq!(ctrl.pressed, FinderHitTarget::None);
        let effects = ctrl.handle_input(UiInput::PointerUp {
            x: icons_btn.center_x(),
            y: icons_btn.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(effects.is_empty());

        // Clicking inside the item being inline-renamed keeps rename open; clicking outside commits.
        ctrl.focus = FinderFocus::Content;
        ctrl.start_inline_rename();
        assert!(ctrl.model.rename.is_some());
        let row_rect = ctrl.layout.list_rows[0].pill_rect;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: row_rect.center_x(),
            y: row_rect.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.rename.is_some(), "click inside renamed item must keep rename open");
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: ctrl.layout.content_viewport.center_x(),
            y: ctrl.layout.content_viewport.bottom() - 4.0,
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.rename.is_none(), "click outside must commit rename");
    }

    #[test]
    #[cfg(windows)]
    fn typeahead_selects_prefix_cycles_single_char_folds_accents_and_resets_after_timeout() {
        use std::time::Duration;

        let mut model = FinderModel::new(
            FinderConfig::default(),
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone\Downloads")),
            0,
        );
        let mk = |name: &str, created: i64| {
            FileEntry::from_raw(
                FsEntryRaw {
                    name: name.to_string(),
                    path: PathBuf::from(format!(r"C:\Users\Someone\Downloads\{name}")),
                    is_dir: false,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 100,
                    modified_unix_secs: 1_700_000_000,
                    created_unix_secs: created,
                    accessed_unix_secs: 0,
                    extension: "txt".to_string(),
                },
                Vec::new(),
            )
        };
        let entries = vec![
            mk("alpha.txt", 10),
            mk("Música.mp3", 20),
            mk("photo_01.jpg", 30),
            mk("photo_02.jpg", 40),
            mk("plan.pdf", 50),
        ];
        model.active_tab_mut().set_entries(
            entries,
            SortColumn::Name,
            SortOrder::Asc,
            true,
            None,
        );
        let mut ctrl = FinderController::new(model, 1140.0, 700.0, 1.0);
        let t0 = Instant::now();
        let mut effects = Vec::new();

        // 1. Typing 'p' jumps to photo_01.jpg
        assert!(ctrl.typeahead_at('p', t0, &mut effects));
        assert_eq!(
            ctrl.model.active_tab().active_entry_for_view(ViewMode::List).unwrap().name,
            "photo_01.jpg"
        );

        // 2. Typing 'p' again within timeout cycles to photo_02.jpg, then plan.pdf
        assert!(ctrl.typeahead_at('p', t0 + Duration::from_millis(200), &mut effects));
        assert_eq!(
            ctrl.model.active_tab().active_entry_for_view(ViewMode::List).unwrap().name,
            "photo_02.jpg"
        );
        assert!(ctrl.typeahead_at('p', t0 + Duration::from_millis(400), &mut effects));
        assert_eq!(
            ctrl.model.active_tab().active_entry_for_view(ViewMode::List).unwrap().name,
            "plan.pdf"
        );

        // 3. After timeout (>850 ms), typing "mu" matches accented "Música.mp3"
        let t1 = t0 + Duration::from_millis(1500);
        assert!(ctrl.typeahead_at('m', t1, &mut effects));
        assert!(ctrl.typeahead_at('u', t1 + Duration::from_millis(100), &mut effects));
        assert_eq!(
            ctrl.model.active_tab().active_entry_for_view(ViewMode::List).unwrap().name,
            "Música.mp3"
        );

        // 4. Downloads defaults to DateAdded Desc (newest first) and per-folder sort persists
        let (sc, so) = ctrl.model.active_sort();
        assert_eq!((sc, so), (SortColumn::DateAdded, SortOrder::Desc));
        ctrl.select_sort_column(SortColumn::DateAdded, &mut effects);
        assert_eq!(ctrl.model.active_sort(), (SortColumn::DateAdded, SortOrder::Asc));
        assert_eq!(
            ctrl.model.active_tab().visible_entry(0).unwrap().name,
            "alpha.txt"
        );
    }

    #[test]
    fn icon_view_up_down_arrows_move_by_grid_row() {
        let mut model = FinderModel::new(
            FinderConfig {
                view_mode: ViewMode::Icons,
                ..Default::default()
            },
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone")),
            0,
        );
        let entries: Vec<FileEntry> = (0..20)
            .map(|i| {
                FileEntry::from_raw(
                    FsEntryRaw {
                        name: format!("file_{i:02}.png"),
                        path: PathBuf::from(format!(r"C:\Users\Someone\file_{i:02}.png")),
                        is_dir: false,
                        is_hidden: false,
                        is_system: false,
                        is_symlink: false,
                        size_bytes: 10,
                        modified_unix_secs: 100,
                        created_unix_secs: 100,
                        accessed_unix_secs: 0,
                        extension: "png".to_string(),
                    },
                    Vec::new(),
                )
            })
            .collect();
        model
            .active_tab_mut()
            .set_entries(entries, SortColumn::Name, SortOrder::Asc, true, None);
        let mut ctrl = FinderController::new(model, 1140.0, 700.0, 1.0);
        let cols = ctrl.layout.icon_grid_cols;
        assert!(cols >= 2);
        ctrl.model.active_tab_mut().selection.select_only(1);

        ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Down,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.model.active_tab().selection.primary_index(), Some(1 + cols));

        ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Up,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.model.active_tab().selection.primary_index(), Some(1));
    }

    #[test]
    fn picker_open_and_folder_modes_handle_filter_double_click_cancel_and_idle() {
        use finder_core::{PickerFilter, PickerMode, PickerRequest, PickerState};

        let mut ctrl = sample_controller();
        // Add a PNG file alongside Documents (dir) and readme.md
        ctrl.model.active_tab_mut().entries.push(FileEntry::from_raw(
            FsEntryRaw {
                name: "cover.png".to_string(),
                path: PathBuf::from(r"C:\Users\Deon\cover.png"),
                is_dir: false,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 2048,
                modified_unix_secs: 1_700_000_200,
                created_unix_secs: 1_700_000_200,
                accessed_unix_secs: 1_700_000_200,
                extension: "png".to_string(),
            },
            Vec::new(),
        ));
        ctrl.model.picker = Some(PickerState::from_request(PickerRequest {
            mode: PickerMode::OpenFile,
            title: Some("Choose Markdown".to_string()),
            filters: vec![
                PickerFilter::new("Markdown", "*.md"),
                PickerFilter::new("All Files", "*.*"),
            ],
            ..Default::default()
        }));
        ctrl.model.refresh_active_visible();
        ctrl.recompute_layout();

        // Filter 0 ("*.md") keeps Documents (dir) and readme.md, hiding cover.png.
        assert_eq!(ctrl.model.active_tab().visible_len(), 2);
        assert!(!ctrl.is_animating(), "modal picker must stay 0% GPU idle at rest");

        // Footer controls are laid out and hit-testable.
        let footer = ctrl.layout.picker_footer.expect("picker footer present");
        let filter_rect = footer.filter_btn.expect("filter button present");
        assert_eq!(
            hit_test(&ctrl.layout, filter_rect.center_x(), filter_rect.center_y()),
            FinderHitTarget::PickerFilter
        );
        assert_eq!(
            hit_test(
                &ctrl.layout,
                footer.cancel_btn.center_x(),
                footer.cancel_btn.center_y()
            ),
            FinderHitTarget::PickerCancel
        );
        assert_eq!(
            hit_test(
                &ctrl.layout,
                footer.confirm_btn.center_x(),
                footer.confirm_btn.center_y()
            ),
            FinderHitTarget::PickerConfirm
        );

        // Press-and-release elsewhere cancels click on filter button; release on target opens glass menu.
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: filter_rect.center_x(),
            y: filter_rect.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let cancelled = ctrl.handle_input(UiInput::PointerUp {
            x: 10.0,
            y: 10.0,
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(cancelled.is_empty());

        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: filter_rect.center_x(),
            y: filter_rect.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let menu_eff = ctrl.handle_input(UiInput::PointerUp {
            x: filter_rect.center_x(),
            y: filter_rect.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert!(menu_eff.iter().any(|e| matches!(
            e,
            FinderEffect::ShowContextMenu {
                kind: ContextMenuKind::PickerFilters,
                ..
            }
        )));

        // Switching to All Files reveals cover.png too.
        ctrl.set_picker_filter(1);
        assert_eq!(ctrl.model.active_tab().visible_len(), 3);

        // Enter opens every file that is chosen, for who takes several, and no folder among them.
        ctrl.model.active_tab_mut().selection.select_all(3);
        let enter = || UiInput::KeyDown { key: KeyCode::Enter, mods: Modifiers::default() };
        let path_at = |ctrl: &FinderController, at| {
            ctrl.model.active_tab().visible_entry(at).expect("a row").path.clone()
        };
        let files = vec![path_at(&ctrl, 1), path_at(&ctrl, 2)];
        let one = ctrl.handle_input(enter());
        assert!(one.contains(&FinderEffect::PickerConfirm(vec![files[1].clone()])));
        ctrl.model.picker.as_mut().expect("it is choosing").multiple = true;
        let all = ctrl.handle_input(enter());
        assert!(all.contains(&FinderEffect::PickerConfirm(files)));

        // Double-clicking a file confirms PickerConfirm (never OpenPath).
        let row1 = ctrl.layout.list_rows[1].pill_rect;
        let expected_path = ctrl.model.active_tab().visible_entry(1).unwrap().path.clone();
        let dbl = ctrl.handle_input(UiInput::DoubleClick {
            x: row1.center_x(),
            y: row1.center_y(),
            mods: Modifiers::default(),
        });
        assert!(dbl.contains(&FinderEffect::PickerConfirm(vec![expected_path])));
        assert!(!dbl.iter().any(|e| matches!(e, FinderEffect::OpenPath(_))));

        // Double-clicking a folder navigates into it rather than confirming.
        let row0 = ctrl.layout.list_rows[0].pill_rect;
        let nav = ctrl.handle_input(UiInput::DoubleClick {
            x: row0.center_x(),
            y: row0.center_y(),
            mods: Modifiers::default(),
        });
        assert!(nav.iter().any(|e| matches!(e, FinderEffect::LoadLocation { .. })));
        assert!(!nav.iter().any(|e| matches!(e, FinderEffect::PickerConfirm(_))));

        // Escape emits PickerCancel.
        let esc = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Escape,
            mods: Modifiers::default(),
        });
        assert_eq!(esc, vec![FinderEffect::PickerCancel]);

        // PickFolder mode hides files and confirms current directory when nothing is selected.
        let mut folder_ctrl = sample_controller();
        folder_ctrl.model.picker = Some(PickerState::from_request(PickerRequest {
            mode: PickerMode::PickFolder,
            ..Default::default()
        }));
        folder_ctrl.model.refresh_active_visible();
        folder_ctrl.recompute_layout();
        assert_eq!(folder_ctrl.model.active_tab().visible_len(), 1);
        let mut confirm = Vec::new();
        folder_ctrl.confirm_picker(&mut confirm);
        assert_eq!(
            confirm,
            vec![FinderEffect::PickerConfirm(vec![PathBuf::from(r"C:\Users\Deon")])]
        );
    }

    #[test]
    fn picker_save_mode_edits_name_validates_switches_filter_and_confirms() {
        use finder_core::{PickerError, PickerFilter, PickerMode, PickerRequest, PickerState};

        let mut ctrl = sample_controller();
        ctrl.model.picker = Some(PickerState::from_request(PickerRequest {
            mode: PickerMode::SaveFile,
            title: Some("Export Note".to_string()),
            filters: vec![
                PickerFilter::new("Markdown", "*.md"),
                PickerFilter::new("Plain Text", "*.txt"),
            ],
            default_ext: Some("md".to_string()),
            default_name: Some("untitled.md".to_string()),
            ..Default::default()
        }));
        ctrl.model.refresh_active_visible();
        ctrl.recompute_layout();

        let picker = ctrl.model.picker.as_ref().unwrap();
        assert!(picker.name_focused, "Save dialog focuses filename input initially");
        assert_eq!(picker.name_field.text(), "untitled.md");

        // Typing replaces pre-selected stem ("untitled") while preserving ".md".
        for ch in ['r', 'e', 'p', 'o', 'r', 't'] {
            let _ = ctrl.handle_input(UiInput::CharInput(ch));
        }
        assert_eq!(
            ctrl.model.picker.as_ref().unwrap().name_field.text(),
            "report.md"
        );

        // Tab toggles focus out of the Save filename field and back into it.
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Tab,
            mods: Modifiers::default(),
        });
        assert!(!ctrl.model.picker.as_ref().unwrap().name_focused);
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Tab,
            mods: Modifiers::default(),
        });
        assert!(ctrl.model.picker.as_ref().unwrap().name_focused);

        // Invalid Windows filename sets validation_error and blocks confirmation.
        let _ = ctrl.handle_input(UiInput::CharInput(':'));
        let bad = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Enter,
            mods: Modifiers::default(),
        });
        assert!(bad.is_empty());
        assert_eq!(
            ctrl.model.picker.as_ref().unwrap().validation_error,
            Some(PickerError::InvalidFileName)
        );

        // Backspace removes ':' and clears validation_error; switching filter updates extension to .txt
        // and filters visible files (hiding readme.md until Markdown filter is selected again).
        let _ = ctrl.handle_input(UiInput::KeyDown {
            key: KeyCode::Backspace,
            mods: Modifiers::default(),
        });
        assert_eq!(ctrl.model.picker.as_ref().unwrap().validation_error, None);
        ctrl.set_picker_filter(1);
        assert_eq!(
            ctrl.model.picker.as_ref().unwrap().name_field.text(),
            "report.txt"
        );
        assert_eq!(ctrl.model.active_tab().visible_len(), 1);

        // Switching back to Markdown (*.md) restores readme.md; clicking it syncs its name into Save input.
        ctrl.set_picker_filter(0);
        assert_eq!(
            ctrl.model.picker.as_ref().unwrap().name_field.text(),
            "report.md"
        );
        assert_eq!(ctrl.model.active_tab().visible_len(), 2);
        let row1 = ctrl.layout.list_rows[1].pill_rect;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: row1.center_x(),
            y: row1.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert_eq!(
            ctrl.model.picker.as_ref().unwrap().name_field.text(),
            "readme.md"
        );

        // Confirming via Confirm button emits PickerConfirm with directory + filename.
        let confirm_rect = ctrl.layout.picker_footer.expect("footer").confirm_btn;
        let _ = ctrl.handle_input(UiInput::PointerDown {
            x: confirm_rect.center_x(),
            y: confirm_rect.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        let ok = ctrl.handle_input(UiInput::PointerUp {
            x: confirm_rect.center_x(),
            y: confirm_rect.center_y(),
            button: MouseButton::Left,
            mods: Modifiers::default(),
        });
        assert_eq!(
            ok,
            vec![FinderEffect::PickerConfirm(vec![
                PathBuf::from(r"C:\Users\Deon").join("readme.md")
            ])]
        );
    }
}
