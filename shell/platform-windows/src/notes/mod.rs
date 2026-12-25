//! Mako Notes (`mako-notes.exe`): native macOS-Tahoe-inspired notes app hosted on `MakoAppWindow`.
//!
//! - `db.rs`: SQLite + FTS5 persistence (`%APPDATA%\MakoShell\notes.db`, WAL mode).
//! - `glyphs.rs`: Cupertino + custom SDF toolbar/sidebar icons.
//! - `layout.rs`: pixel-snapped 3-pane / compact 2-pane DIP geometry, hit list, and Tab order.
//! - `rich_view.rs`: multi-line word-wrapped rich block layout, hit-testing, and rendering.
//! - `scene.rs`: Golden Gate Light/Dark/2× Liquid Glass CPU `Canvas` renderer.
//! - `snapshots.rs`: offscreen PNG snapshot generator (`notes_snapshot -- --ignored`).

mod attachments;
mod audio;
mod browser;
mod crypto;
mod db;
mod drawing_canvas;
mod export;
mod format_popover;
mod glyphs;
mod layout;
mod menus;
mod org_views;
mod overlays;
mod rich_view;
mod scene;
#[cfg(test)]
mod snapshots;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mako_chrome::{ChromeAction, ChromeAnimation, ChromeHitTarget};
use mako_ui::motion::{DampedSpring, MotionPreference, SmoothScroller, SpringSpec};
use mako_ui::widgets::chrome::{Lights, NavButton, NavState};
use mako_ui::widgets::sidebar::{SidebarPhysics, SidebarRows};
use mako_ui::widgets::text_field::{Clipboard, FieldEvent, TextField};
use notes_core::{
    BlockKind, DateBucket, DocPos, DocSelection, DrawingShape, DrawingTool, EditorState, Folder,
    FolderId, LinkTarget, MatchMode, MathLineResult, MathMode, Note, NoteId, NotesPreferences,
    PageHistory, ParagraphKind, STROKE_WIDTH_PRESETS, SearchQuery, SearchQuickFilter, ShapeKind,
    SidebarSelection, SmartFolder, SmartFolderId, SortBy, SortDirection, Stroke, StrokeId,
    StrokePoint, SystemView, ViewMode, doc_to_markdown, evaluate_note_math, find_in_doc,
    find_note_link_trigger, group_notes, matches_smart_folder, replace_tag_in_note, search_notes,
};
use shell_core::app_menus::AppMenu;
use shell_core::i18n::{Language, NotesStrings, fill, notes_strings_in, ui_strings};
use shell_core::{
    Appearance, DockConfig, DockTheme, IconBitmap, MonitorMetrics, ScreenRect,
    set_active_language,
};
use shell_ipc::NotesMessage;
use shell_ports::{FontSourcePort, PortError, SystemFonts};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, RectF};

use crate::app_menus::Actions;
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::damage::Damage;
use crate::app_kit::input::{system_prefers_reduced_motion, to_ui_key, to_ui_modifiers};
use crate::app_kit::wallpaper::WallpaperProbe;
use crate::app_window::{
    AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, ModalTask, WinCursor,
    WinModifiers, standard_chrome_hit_test, vk, windows_apps_use_dark_theme,
};
use crate::dpi::{all_monitors_metrics, pointer_monitor_metrics};
use crate::finder_fonts::Win32FontSource;
use crate::finder_fs::local_utc_offset_secs;
use crate::finder_ipc::NotesIpcServer;
use crate::finder_window::{
    MenuCapture, refresh_menu_capture_wallpaper, start_menu_capture, wait_for_menu_capture,
};
use crate::glass_menu::{GlassBackdropContext, show_glass_menu};
use crate::settings::{default_dock_config_path, dock_config_path};
use crate::system_ui_language;

use self::attachments::ATTACHMENTS_DIR;
use self::audio::{AudioPlayer, AudioRecorder, PLAYBACK_SPEEDS};
use self::browser::{AttachmentTab, BrowserEntry, BrowserLayout, collect_browser_entries};
use self::crypto::VaultConfig;
use self::db::{DB_FILE, NotesDb};
use self::drawing_canvas::{
    ColorPopoverLayout, MARKUP_COLORS, MarkupBarHit, MarkupBarLayout, MarkupMode,
    MarkupPopoverLayout, default_signature_strokes, rasterize_drawing, rasterize_thumbnail,
};
use self::format_popover::{FormatAction, FormatPopoverLayout};
use self::layout::{
    Hit, LIST_MAX_DIP, LIST_MIN_DIP, Layout, LayoutInput, SIDEBAR_MAX_DIP, SIDEBAR_MIN_DIP,
};
use self::org_views::{RenameTarget, SfRuleKey, SmartFolderDraft, SmartFolderModalLayout};
use self::overlays::LinkSuggestState;
use self::rich_view::{DocLayout, caret_rect, hit_test_pos, layout_doc, link_at};
use self::scene::{LockModalView, NotesView, Scene};

const DEFAULT_SIZE: (f32, f32) = (1180.0, 760.0);
const PRESENT_ATTEMPTS: u8 = 3;
const WHEEL_STEP: f32 = 64.0;
const AUTOSAVE_DELAY: Duration = Duration::from_millis(350);
/// Win32 one-shot timer ID used to flush debounced note edits without waking the VSync pacer.
const AUTOSAVE_TIMER_ID: usize = 0x4E54;
const PREFS_FILE: &str = "notes-prefs.json";

const VK_B: u16 = b'B' as u16;
const VK_F: u16 = b'F' as u16;
const VK_H: u16 = b'H' as u16;
const VK_I: u16 = b'I' as u16;
const VK_K: u16 = b'K' as u16;
const VK_L: u16 = b'L' as u16;
const VK_N: u16 = b'N' as u16;
const VK_S: u16 = b'S' as u16;
const VK_U: u16 = b'U' as u16;
const VK_X: u16 = b'X' as u16;
const VK_Y: u16 = b'Y' as u16;
const VK_Z: u16 = b'Z' as u16;
const VK_OEM_4: u16 = 0xDB; // '['
const VK_OEM_6: u16 = 0xDD; // ']'
const VK_BROWSER_BACK: u16 = 0xA6;
const VK_BROWSER_FORWARD: u16 = 0xA7;

/// `%APPDATA%\MakoShell\notes.db`.
pub fn default_notes_data_path() -> PathBuf {
    default_dock_config_path().with_file_name(DB_FILE)
}

fn default_prefs_path() -> PathBuf {
    default_dock_config_path().with_file_name(PREFS_FILE)
}

fn default_attachments_dir() -> PathBuf {
    default_dock_config_path().with_file_name(ATTACHMENTS_DIR)
}

fn unix_secs_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn open_external_url(url: &str) {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:"))
    {
        return;
    }
    let wide = crate::tracker::to_wide_null(url);
    // SAFETY: ShellExecuteW launches the OS default handler for a validated http/https/mailto URI.
    unsafe {
        let _ = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            windows::core::w!("open"),
            windows::core::PCWSTR(wide.as_ptr()),
            None,
            None,
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

fn load_appearance() -> Appearance {
    DockConfig::load_or_create(&dock_config_path())
        .map(|cfg| cfg.appearance())
        .unwrap_or_default()
}

fn load_prefs(path: &Path) -> NotesPreferences {
    let mut prefs: NotesPreferences = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    prefs.sanitize();
    prefs
}

fn save_prefs(path: &Path, prefs: &NotesPreferences) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

fn opening_rect(
    stored: Option<(i32, i32, i32, i32)>,
    work_areas: &[ScreenRect],
    primary: MonitorMetrics,
) -> ScreenRect {
    if let Some((x, y, width, height)) = stored {
        let reachable = work_areas.iter().any(|area| {
            let across = (x + width).min(area.x + area.width) - x.max(area.x);
            let down = (y + 48).min(area.y + area.height) - y.max(area.y);
            across >= 160 && down >= 24
        });
        if reachable && width >= 640 && height >= 420 {
            return ScreenRect::new(x, y, width, height);
        }
    }
    let area = primary.work_area;
    let width = ((DEFAULT_SIZE.0 * primary.dpi_scale).round() as i32).min(area.width - 24);
    let height = ((DEFAULT_SIZE.1 * primary.dpi_scale).round() as i32).min(area.height - 24);
    ScreenRect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SplitterDrag {
    Sidebar { start_x: f32, start_width_dip: f32 },
    List { start_x: f32, start_width_dip: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarKey {
    AllNotes,
    QuickNotes,
    RecentlyDeleted,
    AllTags,
    Attachments,
    Folder(FolderId),
    SmartFolder(SmartFolderId),
}

impl SidebarKey {
    fn from_selection(sel: &SidebarSelection) -> Option<Self> {
        match sel {
            SidebarSelection::System(SystemView::AllNotes) => Some(Self::AllNotes),
            SidebarSelection::System(SystemView::QuickNotes) => Some(Self::QuickNotes),
            SidebarSelection::System(SystemView::RecentlyDeleted) => Some(Self::RecentlyDeleted),
            SidebarSelection::System(SystemView::AllTags) => Some(Self::AllTags),
            SidebarSelection::System(SystemView::AttachmentsBrowser) => Some(Self::Attachments),
            SidebarSelection::Folder(id) => Some(Self::Folder(*id)),
            SidebarSelection::SmartFolder(id) => Some(Self::SmartFolder(*id)),
            SidebarSelection::Tags(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
struct SidebarAdapter {
    current: SidebarKey,
    rows: Vec<(SidebarKey, f32)>,
}

impl SidebarRows<SidebarKey> for SidebarAdapter {
    fn current(&self) -> SidebarKey {
        self.current
    }
    fn row_center(&self, page: SidebarKey) -> Option<f32> {
        self.rows
            .iter()
            .find(|(sel, _)| *sel == page)
            .map(|(_, cy)| *cy)
    }
}

/// Runs the native single-instance Mako Notes application (`mako-notes.exe`).
pub fn run_notes_app() -> Result<(), PortError> {
    let appearance = load_appearance();
    let os_dark = windows_apps_use_dark_theme();
    let host_dark = appearance.interface.dark(os_dark);
    let system_lang = system_ui_language();

    let prefs_path = default_prefs_path();
    let prefs = load_prefs(&prefs_path);
    let db_path = default_notes_data_path();
    let (mut db, _) = NotesDb::open(&db_path).map_err(|msg| PortError::OsError {
        op: "NotesDb::open",
        message: msg,
    })?;
    let _ = db.purge_expired_deleted(unix_secs_now());

    let monitors = all_monitors_metrics();
    let work_areas: Vec<ScreenRect> = monitors.iter().map(|m| m.metrics.work_area).collect();
    let primary = pointer_monitor_metrics();
    let rect = opening_rect(prefs.window_rect, &work_areas, primary);

    let fonts: SystemFonts = Win32FontSource.load_ui_fonts();

    let mut window = MakoAppWindow::create(&AppWindowConfig::notes(rect, host_dark, true))?;
    let (w, h, scale) = window.client_size_and_dpi();
    let (ipc_tx, ipc_rx) = mpsc::channel();

    let mut app = NotesApp::new(
        &fonts,
        appearance,
        os_dark,
        system_lang,
        prefs,
        Some(prefs_path),
        db,
        w,
        h,
        scale,
        ipc_rx,
    );

    loop {
        let wake = window.wake_handle();
        let _ipc = NotesIpcServer::start(ipc_tx.clone(), wake);
        app.wallpaper.load(window.window_rect(), wake);
        let (cw, ch, cs) = window.client_size_and_dpi();
        app.set_size_and_scale(cw, ch, cs);
        let opening = !window.is_visible();
        if !opening {
            window.focus_and_restore();
        }
        app.focused = opening || window.is_active();
        app.list_focused = app.focused;
        app.editor_focused = app.focused;
        app.show_caret = app.focused;
        let changed = app.lights.state.on_focus_changed(app.focused)
            | app.lights.state.on_maximized_changed(window.is_maximized());
        app.lights_changed(changed);
        app.damage = Damage::FULL;
        app.paint(&mut window);
        window.run_event_loop(&mut app);

        if app.closing || !window.has_glass_backdrop() || app.present_failures < PRESENT_ATTEMPTS {
            app.flush_dirty_note();
            if let Some(ref p) = app.prefs_path {
                app.prefs.window_rect = Some({
                    let r = window.window_rect();
                    (r.x, r.y, r.width, r.height)
                });
                save_prefs(p, &app.prefs);
            }
            return Ok(());
        }
        let cur_rect = window.window_rect();
        drop(window);
        window = MakoAppWindow::create(&AppWindowConfig::notes(cur_rect, app.is_dark(), false))?;
        app.present_failures = 0;
        app.damage = Damage::FULL;
    }
}

#[derive(Clone, Debug, PartialEq)]
enum MenuAction {
    SortBy(SortBy),
    ToggleSortDirection,
    ToggleGroupByDate,
    PinToggle,
    DuplicateNote,
    CopyAsMarkdown,
    DeleteOrRestoreNote,
    DeletePermanently,
    NewNote,
    NewFolder,
    NewSubfolder(FolderId),
    RenameFolder(FolderId),
    DeleteFolder(FolderId),
    NewSmartFolder,
    DeleteSmartFolder(SmartFolderId),
    RenameTag(String),
    DeleteTag(String),
    ToggleViewMode,
    EmptyTrash,
    TableAddRow(usize, usize),
    TableDeleteRow(usize, usize),
    TableAddCol(usize, usize),
    TableDeleteCol(usize, usize),
    TableConvertToText(usize),
    SetMathMode(MathMode),
    ShapePick(ShapeKind),
    MarkupClear,
    MarkupSaveSignature,
    RecordAudio,
    LockToggle,
    ExportNote,
    ImportNote,
    ToggleKeepOnTop,
    OpenSettings,
}

type CompletedImport = Rc<Cell<Option<Option<(String, notes_core::NoteDoc)>>>>;

#[derive(Clone, Debug)]
pub(in crate::notes) struct LockModalState {
    note_id: NoteId,
    creating: bool,
    password: String,
    hint: String,
    hint_focused: bool,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct PendingMenu {
    client_anchor: (f32, f32),
    placement: AnchorPlacement,
    entries: Vec<GlassMenuEntry>,
    actions: Vec<(u32, MenuAction)>,
}

impl PendingMenu {
    fn resolve(&self, id: u32) -> Option<MenuAction> {
        self.actions.iter().find(|(k, _)| *k == id).map(|(_, a)| a.clone())
    }
}

fn menu_item(id: u32, label: &str, checked: bool, destructive: bool) -> GlassMenuEntry {
    GlassMenuEntry::Item {
        id,
        label: label.to_string(),
        icon: GlassMenuIcon::None,
        shortcut_text: None,
        checked,
        destructive,
        enabled: true,
    }
}

pub(super) struct NotesApp {
    scene: Scene,
    db: NotesDb,
    pub(super) appearance: Appearance,
    pub(super) os_dark: bool,
    system_lang: Language,
    pub(super) prefs: NotesPreferences,
    prefs_path: Option<PathBuf>,
    pub(super) width: u32,
    pub(super) height: u32,
    maximized: bool,
    scale: f32,
    pub(super) focused: bool,
    pub(super) list_focused: bool,
    pub(super) editor_focused: bool,
    pub(super) show_caret: bool,
    closing: bool,
    /// What the rows of its menus on the menu bar do.
    menu_actions: Actions<menus::BarAction>,
    lights: Lights,
    chrome_anim: ChromeAnimation,
    lights_tick: Option<Instant>,
    pub(super) folders: Vec<Folder>,
    pub(super) smart_folders: Vec<SmartFolder>,
    pub(super) notes: Vec<Note>,
    next_note_id: NoteId,
    next_folder_id: FolderId,
    next_smart_folder_id: SmartFolderId,
    collapsed_folders: Vec<FolderId>,
    active_quick_filters: Vec<SearchQuickFilter>,
    note_drag: Option<(NoteId, f32, f32, f32, f32, bool)>, // (id, start_x, start_y, cur_x, cur_y, active)
    drag_target_folder: Option<Option<FolderId>>,
    pub(in crate::notes) smart_folder_modal: Option<(SmartFolderModalLayout, SmartFolderDraft)>,
    rename_modal: Option<(RenameTarget, TextField)>,
    // Bloco 6 tables & math state.
    pub(in crate::notes) active_table_cell: Option<(usize, usize, usize)>,
    table_col_drag: Option<(usize, usize, f32, f32)>, // (block_idx, col_idx, last_x, table_w)
    math_results: Vec<MathLineResult>,
    // Bloco 7 attachments & browser state.
    attachments_dir: PathBuf,
    next_attachment_id: notes_core::AttachmentId,
    pub(in crate::notes) thumbs: HashMap<String, Option<IconBitmap>>,
    pub(in crate::notes) browser_tab: AttachmentTab,
    browser_entries: Vec<BrowserEntry>,
    browser_layout: Option<BrowserLayout>,
    pending_attach_dialog: bool,
    completed_attach_path: Rc<Cell<Option<Option<PathBuf>>>>,
    // Bloco 8 Markup / Drawing state.
    pub(in crate::notes) markup_active: bool,
    pub(in crate::notes) markup_block_idx: Option<usize>,
    pub(in crate::notes) markup_mode: MarkupMode,
    pub(in crate::notes) markup_color: u32,
    pub(in crate::notes) markup_width_idx: usize,
    pub(in crate::notes) markup_popover_open: bool,
    pub(in crate::notes) markup_popover_spring: DampedSpring,
    pub(in crate::notes) markup_bar_layout: Option<MarkupBarLayout>,
    markup_bar_hover: Option<MarkupBarHit>,
    markup_bar_press: Option<MarkupBarHit>,
    pub(in crate::notes) markup_popover_layout: Option<MarkupPopoverLayout>,
    markup_popover_hover_tool: Option<DrawingTool>,
    markup_popover_hover_width: Option<usize>,
    markup_color_popover_open: bool,
    markup_color_popover_layout: Option<ColorPopoverLayout>,
    drawing_bitmaps: HashMap<u64, IconBitmap>,
    drawing_bitmap_meta: HashMap<u64, (u64, bool)>,
    drawing_rev: u64,
    note_thumbs: HashMap<NoteId, IconBitmap>,
    note_thumb_meta: HashMap<NoteId, (usize, u64, bool)>,
    active_stroke: Option<Stroke>,
    stroke_started_at: Option<Instant>,
    active_shape: Option<DrawingShape>,
    lasso_poly: Vec<(f32, f32)>,
    lasso_dragging: bool,
    lasso_move_last: Option<(f32, f32)>,
    selected_stroke_ids: Vec<StrokeId>,
    saved_signature: Vec<Stroke>,
    markup_pointer_active: bool,
    // Bloco 9 Audio recording & playback state.
    audio_recorder: Option<AudioRecorder>,
    audio_player: Option<AudioPlayer>,
    pub(in crate::notes) audio_speed_idx: usize,
    pub(in crate::notes) audio_status_msg: Option<String>,
    pending_export_wav: Option<(String, String)>,
    audio_rec_peaks_cache: Vec<u8>,
    audio_last_poll: Option<Instant>,
    // Bloco 10 Security, IO & Window state.
    vault: Option<VaultConfig>,
    vault_key: Option<[u8; 32]>,
    pub(in crate::notes) lock_modal: Option<LockModalState>,
    pub(in crate::notes) keep_on_top: bool,
    pending_keep_on_top: Option<bool>,
    pending_export_note: Option<Note>,
    pending_import_dialog: bool,
    completed_import: CompletedImport,
    // Bloco 11 Notes Settings sheet.
    pub(in crate::notes) settings_open: bool,
    pub(super) active_sidebar: SidebarSelection,
    active_tags: Vec<String>,
    selected_note: Option<NoteId>,
    editor: EditorState,
    doc_layout: DocLayout,
    history: PageHistory<Option<NoteId>>,
    pub(super) search: TextField,
    pub(super) search_expanded: bool,
    pub(super) search_focused: bool,
    pub(in crate::notes) hovered: Option<Hit>,
    pressed: Option<Hit>,
    pub(in crate::notes) keyboard_focus: Option<Hit>,
    hover_heading_idx: Option<usize>,
    show_created_timestamp: bool,
    // Rich editor overlays (Bloco 4).
    format_popover_open: bool,
    format_popover_spring: DampedSpring,
    format_popover_layout: FormatPopoverLayout,
    format_popover_hover: Option<FormatAction>,
    format_popover_press: Option<FormatAction>,
    format_popover_focus: Option<FormatAction>,
    pub(in crate::notes) find_open: bool,
    pub(in crate::notes) replace_open: bool,
    pub(in crate::notes) find_field: TextField,
    pub(in crate::notes) replace_field: TextField,
    find_focused: bool,
    replace_focused: bool,
    find_matches: Vec<(DocPos, DocPos)>,
    active_match: Option<usize>,
    link_modal_open: bool,
    link_field: TextField,
    link_suggest: Option<LinkSuggestState>,
    list_scroller: SmoothScroller,
    editor_scroller: SmoothScroller,
    sidebar_scroller: SmoothScroller,
    sidebar_phys: SidebarPhysics<SidebarKey>,
    last_motion_at: Option<Instant>,
    splitter_drag: Option<SplitterDrag>,
    text_dragging: bool,
    layout: Layout,
    frame_buf: Vec<u32>,
    damage: Damage,
    present_failures: u8,
    pending_save_at: Option<Instant>,
    autosave_timer_dirty: bool,
    pending_menu: Option<PendingMenu>,
    completed_menu_action: Rc<Cell<Option<Option<MenuAction>>>>,
    menu_capture: Option<MenuCapture>,
    wallpaper: WallpaperProbe,
    has_glass_backdrop: bool,
    backdrop_luma: Option<f32>,
    ipc_rx: Option<Receiver<NotesMessage>>,
}

impl NotesApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        fonts: &SystemFonts,
        appearance: Appearance,
        os_dark: bool,
        system_lang: Language,
        prefs: NotesPreferences,
        prefs_path: Option<PathBuf>,
        db: NotesDb,
        width: u32,
        height: u32,
        scale: f32,
        ipc_rx: Receiver<NotesMessage>,
    ) -> Self {
        let lang = appearance.menu_bar.language.resolve(system_lang);
        set_active_language(lang);

        let loaded = db.load_all().unwrap_or_default();
        let vault = db
            .load_vault()
            .and_then(|raw| VaultConfig::from_json(&raw));
        let first_note = loaded
            .notes
            .iter()
            .find(|n| !n.is_deleted())
            .map(|n| n.id);
        let editor = first_note
            .and_then(|id| loaded.notes.iter().find(|n| n.id == id))
            .map(|n| EditorState::new(n.doc.clone()))
            .unwrap_or_default();

        let reduced = appearance.reduce_motion || system_prefers_reduced_motion();
        let mut list_scroller = SmoothScroller::new();
        let mut editor_scroller = SmoothScroller::new();
        let mut sidebar_scroller = SmoothScroller::new();
        let mut sidebar_phys = SidebarPhysics::default();
        list_scroller.set_reduced_motion(reduced);
        editor_scroller.set_reduced_motion(reduced);
        sidebar_scroller.set_reduced_motion(reduced);
        sidebar_phys.set_reduced_motion(reduced);

        let placeholder_layout = Layout::compute(LayoutInput {
            width: width.max(1) as f32,
            height: height.max(1) as f32,
            scale: scale.max(0.5),
            maximized: false,
            sidebar_visible: prefs.sidebar_visible,
            sidebar_width_dip: prefs.sidebar_width_dip,
            list_width_dip: prefs.list_width_dip,
            search_expanded: false,
            search_non_empty: false,
            find_open: false,
            replace_open: false,
            link_modal_open: false,
            view_mode: prefs.view_mode,
            trash_view: false,
            quick_filters: &[],
            sidebar_items: &[],
            tags: &[],
            active_sidebar: &SidebarSelection::System(SystemView::AllNotes),
            active_tags: &[],
            list_sections: &[],
            selected_note: first_note,
            list_scroll: 0.0,
            sidebar_scroll: 0.0,
        });

        let mut app = Self {
            scene: Scene::new(fonts),
            db,
            appearance,
            os_dark,
            system_lang,
            prefs,
            prefs_path,
            width: width.max(1),
            height: height.max(1),
            maximized: false,
            scale: scale.max(0.5),
            focused: true,
            list_focused: true,
            editor_focused: false,
            show_caret: false,
            closing: false,
            menu_actions: Actions::default(),
            lights: Lights::default(),
            chrome_anim: ChromeAnimation::default(),
            lights_tick: None,
            folders: loaded.folders,
            smart_folders: loaded.smart_folders,
            notes: loaded.notes,
            next_note_id: loaded.next_note_id.max(1),
            next_folder_id: loaded.next_folder_id.max(1),
            next_smart_folder_id: loaded.next_smart_folder_id.max(1),
            collapsed_folders: Vec::new(),
            active_quick_filters: Vec::new(),
            note_drag: None,
            drag_target_folder: None,
            smart_folder_modal: None,
            rename_modal: None,
            active_table_cell: None,
            table_col_drag: None,
            math_results: Vec::new(),
            attachments_dir: default_attachments_dir(),
            next_attachment_id: 1,
            thumbs: HashMap::new(),
            browser_tab: AttachmentTab::Photos,
            browser_entries: Vec::new(),
            browser_layout: None,
            pending_attach_dialog: false,
            completed_attach_path: Rc::new(Cell::new(None)),
            markup_active: false,
            markup_block_idx: None,
            markup_mode: MarkupMode::Tool(DrawingTool::Monoline),
            markup_color: MARKUP_COLORS[0],
            markup_width_idx: 1,
            markup_popover_open: false,
            markup_popover_spring: DampedSpring::new(0.0, SpringSpec::CONTROL_POP),
            markup_bar_layout: None,
            markup_bar_hover: None,
            markup_bar_press: None,
            markup_popover_layout: None,
            markup_popover_hover_tool: None,
            markup_popover_hover_width: None,
            markup_color_popover_open: false,
            markup_color_popover_layout: None,
            drawing_bitmaps: HashMap::new(),
            drawing_bitmap_meta: HashMap::new(),
            drawing_rev: 1,
            note_thumbs: HashMap::new(),
            note_thumb_meta: HashMap::new(),
            active_stroke: None,
            stroke_started_at: None,
            active_shape: None,
            lasso_poly: Vec::new(),
            lasso_dragging: false,
            lasso_move_last: None,
            selected_stroke_ids: Vec::new(),
            saved_signature: Vec::new(),
            markup_pointer_active: false,
            audio_recorder: None,
            audio_player: None,
            audio_speed_idx: 0,
            audio_status_msg: None,
            pending_export_wav: None,
            audio_rec_peaks_cache: Vec::new(),
            audio_last_poll: None,
            vault,
            vault_key: None,
            lock_modal: None,
            keep_on_top: false,
            pending_keep_on_top: None,
            pending_export_note: None,
            pending_import_dialog: false,
            completed_import: Rc::new(Cell::new(None)),
            settings_open: false,
            active_sidebar: SidebarSelection::System(SystemView::AllNotes),
            active_tags: Vec::new(),
            selected_note: first_note,
            editor,
            doc_layout: DocLayout::default(),
            history: PageHistory::new(first_note),
            search: TextField::new("", 96),
            search_expanded: false,
            search_focused: false,
            hovered: None,
            pressed: None,
            keyboard_focus: None,
            hover_heading_idx: None,
            show_created_timestamp: false,
            format_popover_open: false,
            format_popover_spring: DampedSpring::new(0.0, SpringSpec::CONTROL_POP),
            format_popover_layout: FormatPopoverLayout::default(),
            format_popover_hover: None,
            format_popover_press: None,
            format_popover_focus: None,
            find_open: false,
            replace_open: false,
            find_field: TextField::new("", 128),
            replace_field: TextField::new("", 128),
            find_focused: false,
            replace_focused: false,
            find_matches: Vec::new(),
            active_match: None,
            link_modal_open: false,
            link_field: TextField::new("", 512),
            link_suggest: None,
            list_scroller,
            editor_scroller,
            sidebar_scroller,
            sidebar_phys,
            last_motion_at: None,
            splitter_drag: None,
            text_dragging: false,
            layout: placeholder_layout,
            frame_buf: Vec::new(),
            damage: Damage::FULL,
            present_failures: 0,
            pending_save_at: None,
            autosave_timer_dirty: false,
            pending_menu: None,
            completed_menu_action: Rc::new(Cell::new(None)),
            menu_capture: None,
            wallpaper: WallpaperProbe::default(),
            has_glass_backdrop: false,
            backdrop_luma: None,
            ipc_rx: Some(ipc_rx),
        };
        app.rebuild_layout();
        app
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_for_test(
        fonts: &SystemFonts,
        appearance: Appearance,
        os_dark: bool,
        lang: Language,
        db: NotesDb,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Self {
        let (_tx, rx) = mpsc::channel();
        let mut prefs = NotesPreferences::default();
        prefs.sanitize();
        let mut app = Self::new(
            fonts,
            appearance,
            os_dark,
            lang,
            prefs,
            None,
            db,
            width,
            height,
            scale,
            rx,
        );
        app.ipc_rx = None;
        app.list_scroller.set_reduced_motion(appearance.reduce_motion);
        app.editor_scroller.set_reduced_motion(appearance.reduce_motion);
        app.sidebar_scroller.set_reduced_motion(appearance.reduce_motion);
        app.sidebar_phys.set_reduced_motion(appearance.reduce_motion);
        app.format_popover_spring.set_target(0.0);
        app.markup_popover_spring.snap(0.0);
        app
    }

    fn lang(&self) -> Language {
        self.appearance.menu_bar.language.resolve(self.system_lang)
    }

    fn strings(&self) -> &'static NotesStrings {
        notes_strings_in(self.lang())
    }

    fn is_dark(&self) -> bool {
        self.appearance.interface.dark(self.os_dark)
    }

    fn set_size_and_scale(&mut self, w: u32, h: u32, scale: f32) {
        let next_w = w.max(1);
        let next_h = h.max(1);
        let next_s = scale.max(0.5);
        if (self.width, self.height) != (next_w, next_h) || (self.scale - next_s).abs() > 0.001 {
            self.width = next_w;
            self.height = next_h;
            self.scale = next_s;
            self.rebuild_layout();
            self.damage = Damage::FULL;
        }
    }

    fn lights_changed(&mut self, changed: bool) {
        if changed {
            self.chrome_anim.sync_targets(&self.lights.state);
            self.lights_tick = Some(Instant::now());
            self.damage = Damage::FULL;
        }
    }

    fn filtered_notes(&self) -> Vec<&Note> {
        let is_deleted_view = matches!(
            self.active_sidebar,
            SidebarSelection::System(SystemView::RecentlyDeleted)
        );
        let now_secs = unix_secs_now();
        let q = self.search.text().trim();
        let search_ids: Option<Vec<NoteId>> = if q.is_empty() && self.active_quick_filters.is_empty()
        {
            None
        } else {
            let mut ids: Vec<NoteId> = search_notes(
                &self.notes,
                &SearchQuery {
                    text: q.to_string(),
                    tags: self.active_tags.clone(),
                    quick_filters: self.active_quick_filters.clone(),
                    include_deleted: is_deleted_view,
                },
            )
            .into_iter()
            .map(|m| m.note_id)
            .collect();
            if !q.is_empty() && self.active_quick_filters.is_empty() && !is_deleted_view {
                for fid in self.db.search_fts(q) {
                    if !ids.contains(&fid) {
                        ids.push(fid);
                    }
                }
            }
            Some(ids)
        };

        self.notes
            .iter()
            .filter(|n| {
                if is_deleted_view {
                    if !n.is_deleted() {
                        return false;
                    }
                } else if n.is_deleted() {
                    return false;
                }
                match &self.active_sidebar {
                    SidebarSelection::System(SystemView::AllNotes)
                    | SidebarSelection::System(SystemView::RecentlyDeleted)
                    | SidebarSelection::System(SystemView::AllTags) => {}
                    SidebarSelection::System(SystemView::QuickNotes) => {
                        if !n.is_quick_note {
                            return false;
                        }
                    }
                    SidebarSelection::System(SystemView::AttachmentsBrowser) => {
                        if n.locked || !n.doc.has_attachment(None) {
                            return false;
                        }
                    }
                    SidebarSelection::Folder(fid) => {
                        if n.folder_id != Some(*fid) {
                            return false;
                        }
                    }
                    SidebarSelection::SmartFolder(sid) => {
                        if let Some(sf) = self.smart_folders.iter().find(|s| s.id == *sid) {
                            if !matches_smart_folder(n, sf, now_secs) {
                                return false;
                            }
                        } else {
                            return false;
                        }
                    }
                    SidebarSelection::Tags(tags) => {
                        if n.locked || !tags.iter().all(|t| n.tags.contains(t)) {
                            return false;
                        }
                    }
                }
                if !self.active_tags.is_empty()
                    && (n.locked || !self.active_tags.iter().all(|t| n.tags.contains(t)))
                {
                    return false;
                }
                if let Some(ref ids) = search_ids {
                    ids.contains(&n.id)
                } else {
                    true
                }
            })
            .collect()
    }

    fn push_folder_tree(
        &self,
        parent: Option<FolderId>,
        depth: u8,
        out: &mut Vec<(SidebarSelection, String, usize, u8, bool, bool)>,
    ) {
        for f in self.folders.iter().filter(|f| f.parent_id == parent) {
            let has_children = self.folders.iter().any(|c| c.parent_id == Some(f.id));
            let collapsed = self.collapsed_folders.contains(&f.id);
            let count = self
                .notes
                .iter()
                .filter(|n| !n.is_deleted() && n.folder_id == Some(f.id))
                .count();
            out.push((
                SidebarSelection::Folder(f.id),
                f.name.clone(),
                count,
                depth.min(4),
                has_children,
                collapsed,
            ));
            if has_children && !collapsed {
                self.push_folder_tree(Some(f.id), depth + 1, out);
            }
        }
    }

    fn sidebar_items(&self) -> Vec<(SidebarSelection, String, usize, u8, bool, bool)> {
        let s = self.strings();
        let now_secs = unix_secs_now();
        let all_count = self.notes.iter().filter(|n| !n.is_deleted()).count();
        let quick_count = self
            .notes
            .iter()
            .filter(|n| !n.is_deleted() && n.is_quick_note)
            .count();
        let del_count = self.notes.iter().filter(|n| n.is_deleted()).count();
        let att_count: usize = self
            .notes
            .iter()
            .filter(|n| !n.is_deleted() && !n.locked)
            .map(|n| {
                n.doc
                    .blocks
                    .iter()
                    .filter(|b| {
                        matches!(
                            b.kind,
                            BlockKind::Attachment(_)
                                | BlockKind::Audio(_)
                                | BlockKind::Drawing(_)
                                | BlockKind::LinkCard(_)
                        )
                    })
                    .count()
            })
            .sum();

        let mut items = vec![
            (
                SidebarSelection::System(SystemView::AllNotes),
                s.sidebar_all_notes.to_string(),
                all_count,
                0,
                false,
                false,
            ),
            (
                SidebarSelection::System(SystemView::QuickNotes),
                s.sidebar_quick_notes.to_string(),
                quick_count,
                0,
                false,
                false,
            ),
            (
                SidebarSelection::System(SystemView::AttachmentsBrowser),
                s.sidebar_attachments.to_string(),
                att_count,
                0,
                false,
                false,
            ),
            (
                SidebarSelection::System(SystemView::RecentlyDeleted),
                s.sidebar_recently_deleted.to_string(),
                del_count,
                0,
                false,
                false,
            ),
        ];
        self.push_folder_tree(None, 0, &mut items);
        for sf in &self.smart_folders {
            let count = self
                .notes
                .iter()
                .filter(|n| matches_smart_folder(n, sf, now_secs))
                .count();
            items.push((
                SidebarSelection::SmartFolder(sf.id),
                sf.name.clone(),
                count,
                0,
                false,
                false,
            ));
        }
        items
    }

    fn quick_filter_items(&self) -> Vec<(SearchQuickFilter, String, bool)> {
        let s = self.strings();
        [
            (SearchQuickFilter::Checklists, s.search_filter_checklists),
            (SearchQuickFilter::Pinned, s.search_filter_pinned),
            (SearchQuickFilter::Links, s.search_filter_links),
            (SearchQuickFilter::Attachments, s.search_filter_attachments),
            (SearchQuickFilter::Locked, s.search_filter_locked),
        ]
        .into_iter()
        .map(|(k, l)| (k, l.to_string(), self.active_quick_filters.contains(&k)))
        .collect()
    }

    fn all_tags(&self) -> Vec<(String, String)> {
        let mut unique: Vec<String> = Vec::new();
        for n in &self.notes {
            if n.is_deleted() || n.locked {
                continue;
            }
            for tag in &n.tags {
                if !unique.contains(tag) {
                    unique.push(tag.clone());
                }
            }
        }
        unique.sort();
        if unique.is_empty() {
            return Vec::new();
        }
        let mut out = vec![(String::new(), self.strings().sidebar_all_tags.to_string())];
        for tag in unique {
            out.push((tag.clone(), format!("#{tag}")));
        }
        out
    }

    fn bucket_label(&self, bucket: DateBucket) -> String {
        let s = self.strings();
        let ui = ui_strings(self.lang());
        match bucket {
            DateBucket::Pinned => s.bucket_pinned.to_string(),
            DateBucket::Today => s.bucket_today.to_string(),
            DateBucket::Yesterday => s.bucket_yesterday.to_string(),
            DateBucket::Previous7Days => s.bucket_last_7_days.to_string(),
            DateBucket::Previous30Days => s.bucket_last_30_days.to_string(),
            DateBucket::Month { month, .. } => {
                ui.months_full[(month.saturating_sub(1) as usize) % 12].to_string()
            }
            DateBucket::Year { year } => year.to_string(),
        }
    }

    fn active_folder_title(&self) -> String {
        let s = self.strings();
        match &self.active_sidebar {
            SidebarSelection::System(SystemView::AllNotes) => s.sidebar_all_notes.to_string(),
            SidebarSelection::System(SystemView::QuickNotes) => s.sidebar_quick_notes.to_string(),
            SidebarSelection::System(SystemView::RecentlyDeleted) => {
                s.sidebar_recently_deleted.to_string()
            }
            SidebarSelection::System(SystemView::AllTags) => s.sidebar_all_tags.to_string(),
            SidebarSelection::System(SystemView::AttachmentsBrowser) => {
                s.sidebar_attachments.to_string()
            }
            SidebarSelection::Folder(fid) => self
                .folders
                .iter()
                .find(|f| f.id == *fid)
                .map_or_else(|| s.sidebar_notes_default.to_string(), |f| f.name.clone()),
            SidebarSelection::SmartFolder(sid) => self
                .smart_folders
                .iter()
                .find(|sf| sf.id == *sid)
                .map_or_else(|| s.sidebar_smart_folders.to_string(), |sf| sf.name.clone()),
            SidebarSelection::Tags(tags) => tags
                .iter()
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    fn format_short_date_with(unix_secs: i64, lang: Language, offset: i32, now_unix: i64) -> String {
        let d = notes_core::civil_date_from_unix(unix_secs, offset);
        let today = notes_core::civil_date_from_unix(now_unix, offset);
        if d == today {
            let local = unix_secs.saturating_add(i64::from(offset));
            let mins = (local.div_euclid(60)).rem_euclid(1440);
            format!("{:02}:{:02}", mins / 60, mins % 60)
        } else {
            match lang {
                Language::PtBr | Language::EsEs | Language::FrFr | Language::ItIt => {
                    format!("{:02}/{:02}/{:02}", d.day, d.month, d.year % 100)
                }
                Language::DeDe => format!("{:02}.{:02}.{:02}", d.day, d.month, d.year % 100),
                Language::EnUs => format!("{}/{}/{:02}", d.month, d.day, d.year % 100),
            }
        }
    }

    fn format_full_timestamp(&self, unix_secs: i64) -> String {
        let offset = local_utc_offset_secs();
        let d = notes_core::civil_date_from_unix(unix_secs, offset);
        let local = unix_secs.saturating_add(i64::from(offset));
        let mins = (local.div_euclid(60)).rem_euclid(1440);
        let ui = ui_strings(self.lang());
        let month = ui.months_full[(d.month.saturating_sub(1) as usize) % 12];
        let date_str = match self.lang() {
            Language::PtBr | Language::EsEs => {
                let month = month.to_lowercase();
                format!("{} de {month} de {} {:02}:{:02}", d.day, d.year, mins / 60, mins % 60)
            }
            Language::FrFr | Language::ItIt => {
                format!("{} {month} {} {:02}:{:02}", d.day, d.year, mins / 60, mins % 60)
            }
            Language::DeDe => format!("{}. {month} {} {:02}:{:02}", d.day, d.year, mins / 60, mins % 60),
            Language::EnUs => format!("{month} {}, {} · {:02}:{:02}", d.day, d.year, mins / 60, mins % 60),
        };
        let template = if self.show_created_timestamp {
            self.strings().created_at
        } else {
            self.strings().edited_at
        };
        fill(template, &[&date_str])
    }

    /// Recomputes window chrome, sidebar, note list, gallery, and browser geometry without
    /// re-laying out the active note document or rasterizing drawing caches.
    fn rebuild_chrome_layout(&mut self) {
        let offset = local_utc_offset_secs();
        let today = notes_core::civil_date_from_unix(unix_secs_now(), offset);
        let pins_first = !matches!(
            self.active_sidebar,
            SidebarSelection::System(SystemView::RecentlyDeleted)
        );
        let filtered = self.filtered_notes();
        let grouped = group_notes(&filtered, self.prefs.default_sort, today, offset, pins_first);
        let sections: Vec<(DateBucket, String, Vec<NoteId>)> = grouped
            .into_iter()
            .map(|(b, list)| {
                let label = self.bucket_label(b);
                let ids = list.into_iter().map(|n| n.id).collect();
                (b, label, ids)
            })
            .collect();
        let sidebar_items = self.sidebar_items();
        let tags = self.all_tags();
        let quick_filters = self.quick_filter_items();
        let trash_view = matches!(
            self.active_sidebar,
            SidebarSelection::System(SystemView::RecentlyDeleted)
        );

        self.layout = Layout::compute(LayoutInput {
            width: self.width as f32,
            height: self.height as f32,
            scale: self.scale,
            maximized: self.maximized,
            sidebar_visible: self.prefs.sidebar_visible,
            sidebar_width_dip: self.prefs.sidebar_width_dip,
            list_width_dip: self.prefs.list_width_dip,
            search_expanded: self.search_expanded,
            search_non_empty: !self.search.is_empty(),
            find_open: self.find_open,
            replace_open: self.replace_open,
            link_modal_open: self.link_modal_open,
            view_mode: self.prefs.view_mode,
            trash_view,
            quick_filters: &quick_filters,
            sidebar_items: &sidebar_items,
            tags: &tags,
            active_sidebar: &self.active_sidebar,
            active_tags: &self.active_tags,
            list_sections: &sections,
            selected_note: self.selected_note,
            list_scroll: self.list_scroller.offset(),
            sidebar_scroll: self.sidebar_scroller.offset(),
        });
        if let Some((_, ref draft)) = self.smart_folder_modal {
            let ml = SmartFolderModalLayout::compute(
                self.width as f32,
                self.height as f32,
                draft,
                self.strings(),
                self.scale,
            );
            self.smart_folder_modal = Some((ml, draft.clone()));
        }

        self.list_scroller
            .set_bounds(self.layout.list_content_h, self.layout.list_viewport.height);
        self.sidebar_scroller
            .set_bounds(self.layout.sidebar_content_h, self.layout.sidebar_viewport.height);

        if self.active_sidebar == SidebarSelection::System(SystemView::AttachmentsBrowser) {
            self.browser_entries = collect_browser_entries(&self.notes, self.browser_tab);
            let pane = RectF::new(
                self.layout.list_rect.x,
                0.0,
                (self.width as f32 - self.layout.list_rect.x).max(200.0),
                self.height as f32,
            );
            self.browser_layout = Some(BrowserLayout::compute(
                pane,
                &self.browser_entries,
                self.strings(),
                self.scale,
            ));
        } else {
            self.browser_layout = None;
        }
    }

    pub(super) fn rebuild_layout(&mut self) {
        self.rebuild_chrome_layout();
        self.ensure_thumbs_loaded();
        self.ensure_drawing_caches();
        self.rebuild_doc_layout();
        self.rebuild_markup_layouts();
    }

    fn rebuild_markup_layouts(&mut self) {
        if self.markup_active
            && self.selected_note.is_some()
            && self.active_sidebar != SidebarSelection::System(SystemView::AttachmentsBrowser)
        {
            let pane = RectF::new(
                self.layout.editor_rect.x,
                0.0,
                self.layout.editor_rect.width,
                self.height as f32,
            );
            let bar = MarkupBarLayout::compute(pane, self.scale);
            self.markup_popover_layout = Some(MarkupPopoverLayout::compute(bar.tool_btn, self.scale));
            self.markup_color_popover_layout = self
                .markup_color_popover_open
                .then(|| ColorPopoverLayout::compute(bar.color_btn, self.scale));
            self.markup_bar_layout = Some(bar);
        } else {
            self.markup_bar_layout = None;
            self.markup_popover_layout = None;
            self.markup_color_popover_layout = None;
        }
    }

    fn ensure_drawing_caches(&mut self) {
        let dark = self.is_dark();
        let rev = self.drawing_rev;
        if self.selected_note.is_some() {
            for block in &self.editor.doc.blocks {
                if let BlockKind::Drawing(d) = &block.kind {
                    let fresh = self
                        .drawing_bitmap_meta
                        .get(&block.id)
                        .is_some_and(|&(r, dk)| r == rev && dk == dark);
                    if !fresh {
                        let out_w = (d.width * self.scale).round().clamp(64.0, 1400.0) as u32;
                        let out_h = (d.height * self.scale).round().clamp(48.0, 900.0) as u32;
                        let bmp = rasterize_drawing(d, out_w, out_h, dark);
                        self.drawing_bitmaps.insert(block.id, bmp);
                        self.drawing_bitmap_meta.insert(block.id, (rev, dark));
                    }
                }
            }
        }
        // Cache list-card thumbnails for non-locked notes containing drawings (ref. 4).
        let side = (44.0 * self.scale).round().clamp(32.0, 128.0) as u32;
        for note in &self.notes {
            if note.locked || note.is_deleted() {
                continue;
            }
            let Some(d) = note.doc.blocks.iter().find_map(|b| match &b.kind {
                BlockKind::Drawing(d) if !d.is_empty() => Some(d),
                _ => None,
            }) else {
                self.note_thumbs.remove(&note.id);
                self.note_thumb_meta.remove(&note.id);
                continue;
            };
            let count = d.strokes.len() + d.shapes.len() + d.text_boxes.len();
            let fresh = self
                .note_thumb_meta
                .get(&note.id)
                .is_some_and(|&(c, r, dk)| c == count && r == rev && dk == dark);
            if !fresh {
                let bmp = rasterize_thumbnail(d, side, dark);
                self.note_thumbs.insert(note.id, bmp);
                self.note_thumb_meta.insert(note.id, (count, rev, dark));
            }
        }
    }

    fn toggle_markup_mode(&mut self) {
        if self.selected_note.is_none() {
            return;
        }
        if self.markup_active {
            self.exit_markup_mode();
            return;
        }
        let existing_idx = self
            .editor
            .doc
            .blocks
            .iter()
            .rposition(|b| matches!(b.kind, BlockKind::Drawing(_)));
        let idx = if let Some(bi) = existing_idx {
            bi
        } else {
            self.editor.insert_drawing(560.0, 260.0);
            self.drawing_rev = self.drawing_rev.wrapping_add(1);
            self.schedule_autosave();
            self.editor
                .doc
                .blocks
                .iter()
                .rposition(|b| matches!(b.kind, BlockKind::Drawing(_)))
                .unwrap_or(0)
        };
        self.markup_active = true;
        self.markup_block_idx = Some(idx);
        self.markup_color_popover_open = false;
        self.active_table_cell = None;
        self.set_format_popover_open(false);
        self.selected_stroke_ids.clear();
        self.rebuild_markup_layouts();
        self.damage = Damage::FULL;
    }

    fn exit_markup_mode(&mut self) {
        self.markup_active = false;
        self.markup_block_idx = None;
        self.set_markup_popover_open(false);
        self.markup_color_popover_open = false;
        self.active_stroke = None;
        self.active_shape = None;
        self.lasso_poly.clear();
        self.selected_stroke_ids.clear();
        self.markup_pointer_active = false;
        self.rebuild_markup_layouts();
        self.damage = Damage::FULL;
    }

    pub(super) fn set_markup_popover_open(&mut self, open: bool) {
        self.markup_popover_open = open;
        self.markup_popover_hover_tool = None;
        self.markup_popover_hover_width = None;
        if open {
            self.markup_color_popover_open = false;
        }
        let target = if open { 1.0 } else { 0.0 };
        if self.appearance.reduce_motion || system_prefers_reduced_motion() {
            self.markup_popover_spring.snap(target);
        } else {
            self.markup_popover_spring.set_target(target);
            self.last_motion_at = Some(Instant::now());
        }
        self.rebuild_markup_layouts();
        self.damage = Damage::FULL;
    }

    fn drawing_block_rect(&self, block_idx: usize) -> Option<(RectF, f32, f32)> {
        let bv = self
            .doc_layout
            .blocks
            .iter()
            .find(|b| b.block_idx == block_idx)?;
        let BlockKind::Drawing(d) = &self.editor.doc.blocks.get(block_idx)?.kind else {
            return None;
        };
        let sy = self.editor_scroller.offset();
        let card = RectF::new(
            bv.rect.x,
            bv.rect.y - sy + (4.0 * self.scale).round(),
            bv.rect.width,
            (bv.rect.height - (8.0 * self.scale).round()).max(80.0),
        );
        Some((card, d.width, d.height))
    }

    fn trigger_lock_toggle(&mut self) {
        let Some(note_id) = self.selected_note else {
            return;
        };
        let Some(is_locked) = self.notes.iter().find(|n| n.id == note_id).map(|n| n.locked) else {
            return;
        };
        if is_locked {
            if let Some(key) = self.vault_key
                && self.unlock_note_with_key(note_id, &key)
            {
                return;
            }
            self.lock_modal = Some(LockModalState {
                note_id,
                creating: false,
                password: String::new(),
                hint: String::new(),
                hint_focused: false,
                error: None,
            });
            self.editor_focused = false;
            self.show_caret = false;
            self.damage = Damage::FULL;
        } else if let Some(key) = self.vault_key {
            self.lock_note_with_key(note_id, &key);
        } else if self.vault.is_none() {
            self.lock_modal = Some(LockModalState {
                note_id,
                creating: true,
                password: String::new(),
                hint: String::new(),
                hint_focused: false,
                error: None,
            });
            self.editor_focused = false;
            self.show_caret = false;
            self.damage = Damage::FULL;
        } else {
            self.lock_modal = Some(LockModalState {
                note_id,
                creating: false,
                password: String::new(),
                hint: String::new(),
                hint_focused: false,
                error: None,
            });
            self.editor_focused = false;
            self.show_caret = false;
            self.damage = Damage::FULL;
        }
    }

    fn lock_note_with_key(&mut self, note_id: NoteId, key: &[u8; 32]) -> bool {
        let Some(idx) = self.notes.iter().position(|n| n.id == note_id) else {
            return false;
        };
        if self.selected_note == Some(note_id) && !self.notes[idx].locked {
            self.notes[idx].doc = self.editor.doc.clone();
            self.notes[idx].sync_derived_metadata();
        }
        let Ok(plain_json) = serde_json::to_vec(&self.notes[idx].doc) else {
            return false;
        };
        let Ok(env) = crypto::encrypt_bytes(key, &plain_json) else {
            return false;
        };
        let packed = crypto::encode_envelope(&env);
        self.notes[idx].locked = true;
        self.notes[idx].doc = notes_core::NoteDoc::default();
        self.notes[idx].tags.clear();
        self.notes[idx].modified_at = unix_secs_now();
        let snapshot = self.notes[idx].clone();
        let _ = self.db.save_note(&snapshot);
        let _ = self.db.save_encrypted_note(&snapshot, &packed);
        if self.selected_note == Some(note_id) {
            self.editor = EditorState::default();
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
        true
    }

    fn unlock_note_with_key(&mut self, note_id: NoteId, key: &[u8; 32]) -> bool {
        let Some(raw) = self.db.load_raw_doc_json(note_id) else {
            return false;
        };
        let Some(env) = crypto::decode_envelope(&raw) else {
            return false;
        };
        let Ok(plain) = crypto::decrypt_bytes(key, &env) else {
            return false;
        };
        let Ok(doc) = serde_json::from_slice::<notes_core::NoteDoc>(&plain) else {
            return false;
        };
        if let Some(note) = self.notes.iter_mut().find(|n| n.id == note_id) {
            note.locked = false;
            note.doc = doc.clone();
            note.sync_derived_metadata();
            let cloned = note.clone();
            let _ = self.db.save_note(&cloned);
        }
        if self.selected_note == Some(note_id) {
            self.editor.set_doc(doc);
            self.editor_focused = true;
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
        true
    }

    fn apply_lock_modal(&mut self) {
        let Some(mut lm) = self.lock_modal.take() else {
            return;
        };
        if lm.password.is_empty() {
            lm.error = Some(self.strings().locked_wrong_password.to_string());
            self.lock_modal = Some(lm);
            self.damage = Damage::FULL;
            return;
        }
        if lm.creating {
            match crypto::create_vault(&lm.password, lm.hint.clone()) {
                Ok((vault, key)) => {
                    let _ = self.db.save_vault(&vault.to_json());
                    self.vault = Some(vault);
                    self.vault_key = Some(key);
                    self.lock_note_with_key(lm.note_id, &key);
                }
                Err(_) => {
                    lm.error = Some(self.strings().locked_wrong_password.to_string());
                    self.lock_modal = Some(lm);
                }
            }
        } else if let Some(ref vault) = self.vault {
            match crypto::unlock_vault(vault, &lm.password) {
                Ok(key) => {
                    self.vault_key = Some(key);
                    let is_locked = self
                        .notes
                        .iter()
                        .find(|n| n.id == lm.note_id)
                        .is_some_and(|n| n.locked);
                    if is_locked {
                        if !self.unlock_note_with_key(lm.note_id, &key) {
                            lm.error = Some(self.strings().locked_wrong_password.to_string());
                            self.lock_modal = Some(lm);
                        }
                    } else {
                        self.lock_note_with_key(lm.note_id, &key);
                    }
                }
                Err(_) => {
                    lm.error = Some(self.strings().locked_wrong_password.to_string());
                    self.lock_modal = Some(lm);
                }
            }
        }
        self.damage = Damage::FULL;
    }

    fn start_audio_recording(&mut self) {
        if self.selected_note.is_none() || self.audio_recorder.is_some() {
            return;
        }
        if let Some(p) = self.audio_player.take() {
            p.stop();
        }
        match AudioRecorder::start() {
            Ok(rec) => {
                self.audio_rec_peaks_cache = vec![0; 24];
                self.audio_recorder = Some(rec);
                self.audio_status_msg = None;
                self.audio_last_poll = Some(Instant::now());
            }
            Err(_) => {
                self.audio_status_msg = Some(self.strings().audio_mic_unavailable.to_string());
            }
        }
        self.damage = Damage::FULL;
    }

    fn stop_audio_recording(&mut self) {
        let Some(rec) = self.audio_recorder.take() else {
            return;
        };
        let id = self.next_attachment_id;
        self.next_attachment_id += 1;
        let title = self.strings().audio_recording_title.to_string();
        match rec.stop_and_save(&self.attachments_dir, id, title) {
            Ok(meta) => {
                self.editor.insert_audio(meta);
                self.audio_status_msg = None;
                self.schedule_autosave();
            }
            Err(_) => {
                self.audio_status_msg = Some(self.strings().audio_mic_unavailable.to_string());
                self.damage = Damage::FULL;
            }
        }
    }

    fn toggle_audio_play(&mut self, block_id: u64, file_name: &str, seek_frac: f32) {
        if let Some(ref cur) = self.audio_player
            && cur.block_id == block_id
            && seek_frac <= 0.0
        {
            if let Some(p) = self.audio_player.take() {
                p.stop();
            }
            self.damage = Damage::FULL;
            return;
        }
        if let Some(p) = self.audio_player.take() {
            p.stop();
        }
        let speed = PLAYBACK_SPEEDS[self.audio_speed_idx % PLAYBACK_SPEEDS.len()];
        match AudioPlayer::play(&self.attachments_dir, block_id, file_name, seek_frac, speed) {
            Ok(player) => {
                self.audio_player = Some(player);
                self.audio_status_msg = None;
                self.audio_last_poll = Some(Instant::now());
            }
            Err(_) => {
                self.audio_status_msg = Some(self.strings().audio_mic_unavailable.to_string());
            }
        }
        self.damage = Damage::FULL;
    }

    fn bump_drawing_dirty(&mut self) {
        self.drawing_rev = self.drawing_rev.wrapping_add(1);
        self.editor.dirty = true;
        self.schedule_autosave();
        self.ensure_drawing_caches();
    }

    fn queue_shapes_menu(&mut self, anchor: RectF) {
        let s = self.strings();
        self.pending_menu = Some(PendingMenu {
            client_anchor: (anchor.center_x(), anchor.y),
            placement: AnchorPlacement::Above,
            entries: vec![
                menu_item(1, s.shape_line, matches!(self.markup_mode, MarkupMode::Shape(ShapeKind::Line)), false),
                menu_item(2, s.shape_arrow, matches!(self.markup_mode, MarkupMode::Shape(ShapeKind::Arrow)), false),
                menu_item(3, s.shape_rect, matches!(self.markup_mode, MarkupMode::Shape(ShapeKind::Rect)), false),
                menu_item(4, s.shape_ellipse, matches!(self.markup_mode, MarkupMode::Shape(ShapeKind::Ellipse)), false),
                GlassMenuEntry::Separator,
                menu_item(5, s.markup_save_signature, false, false),
                menu_item(6, s.markup_clear, false, true),
            ],
            actions: vec![
                (1, MenuAction::ShapePick(ShapeKind::Line)),
                (2, MenuAction::ShapePick(ShapeKind::Arrow)),
                (3, MenuAction::ShapePick(ShapeKind::Rect)),
                (4, MenuAction::ShapePick(ShapeKind::Ellipse)),
                (5, MenuAction::MarkupSaveSignature),
                (6, MenuAction::MarkupClear),
            ],
        });
    }

    fn apply_markup_bar_hit(&mut self, hit: MarkupBarHit, anchor: RectF) {
        match hit {
            MarkupBarHit::Lasso => {
                self.markup_mode = MarkupMode::Lasso;
                self.set_markup_popover_open(false);
                self.markup_color_popover_open = false;
            }
            MarkupBarHit::ToolPicker => {
                if matches!(self.markup_mode, MarkupMode::Tool(_)) {
                    let open = !self.markup_popover_open;
                    self.set_markup_popover_open(open);
                } else {
                    self.markup_mode = MarkupMode::Tool(DrawingTool::Monoline);
                    self.set_markup_popover_open(true);
                }
            }
            MarkupBarHit::ColorSwatch => {
                self.markup_color_popover_open = !self.markup_color_popover_open;
                if self.markup_color_popover_open {
                    self.set_markup_popover_open(false);
                }
                self.rebuild_markup_layouts();
            }
            MarkupBarHit::Shapes => {
                self.set_markup_popover_open(false);
                self.markup_color_popover_open = false;
                self.queue_shapes_menu(anchor);
            }
            MarkupBarHit::TextBox => {
                self.markup_mode = MarkupMode::TextBox;
                self.set_markup_popover_open(false);
                self.markup_color_popover_open = false;
            }
            MarkupBarHit::Signature => {
                self.markup_mode = MarkupMode::Signature;
                self.set_markup_popover_open(false);
                self.markup_color_popover_open = false;
            }
            MarkupBarHit::Done => self.exit_markup_mode(),
        }
        self.damage = Damage::FULL;
    }

    fn ensure_thumbs_loaded(&mut self) {
        if self.selected_note.is_some() {
            for block in &self.editor.doc.blocks {
                if let BlockKind::Attachment(att) = &block.kind
                    && att.kind == notes_core::AttachmentKind::Image
                    && !self.thumbs.contains_key(&att.file_name)
                {
                    let bmp = attachments::load_thumbnail(&self.attachments_dir, att, 1024);
                    self.thumbs.insert(att.file_name.clone(), bmp);
                }
            }
        }
    }

    fn ingest_attachment_paths(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        if self.selected_note.is_none() {
            self.create_note(false);
        }
        for path in paths {
            let id = self.next_attachment_id;
            self.next_attachment_id += 1;
            if let Ok(att) = attachments::ingest_file(&self.attachments_dir, path, id) {
                self.editor.insert_attachment(att);
            }
        }
        self.schedule_autosave();
    }

    fn rebuild_doc_layout(&mut self) {
        if self.selected_note.is_some() {
            self.doc_layout = layout_doc(
                &self.editor.doc,
                &mut self.scene.text,
                self.layout.editor_text_origin_x,
                self.layout.editor_viewport.y + (8.0 * self.scale).round(),
                self.layout.editor_text_width,
                self.scale,
            );
            self.editor_scroller.set_bounds(
                self.doc_layout.content_height + (48.0 * self.scale).round(),
                self.layout.editor_viewport.height,
            );
            self.math_results = if self.prefs.math_mode == MathMode::Off {
                Vec::new()
            } else {
                evaluate_note_math(&self.editor.doc)
            };
        } else {
            self.doc_layout = DocLayout::default();
            self.math_results.clear();
            self.editor_scroller.set_bounds(0.0, self.layout.editor_viewport.height);
        }
        if (self.format_popover_open || self.format_popover_spring.value > 0.01)
            && let Some(anchor) = self.layout.format_aa_btn
        {
            let active_kind = self.editor.active_block_kind();
            let active_align = self.editor.active_block_align();
            let active_style = self.editor.active_inline_style();
            let has_sel = !self.editor.selection.is_collapsed();
            self.format_popover_layout = FormatPopoverLayout::compute(
                anchor,
                self.width as f32,
                self.height as f32,
                self.scale,
                self.strings(),
                active_kind,
                active_align,
                &active_style,
                has_sel,
                self.is_dark(),
            );
        }
    }

    pub(super) fn refresh_find_matches(&mut self) {
        let q = self.find_field.text();
        if !self.find_open || q.is_empty() {
            self.find_matches.clear();
            self.active_match = None;
            return;
        }
        self.find_matches = find_in_doc(&self.editor.doc, q);
        if self.find_matches.is_empty() {
            self.active_match = None;
        } else {
            let idx = self
                .active_match
                .map_or(0, |i| i.min(self.find_matches.len() - 1));
            self.active_match = Some(idx);
        }
    }

    fn step_find_match(&mut self, forward: bool) {
        if self.find_matches.is_empty() {
            return;
        }
        let len = self.find_matches.len();
        let next = match (self.active_match, forward) {
            (Some(i), true) => (i + 1) % len,
            (Some(i), false) => (i + len - 1) % len,
            (None, _) => 0,
        };
        self.active_match = Some(next);
        let (m_start, m_end) = self.find_matches[next];
        self.editor.selection = DocSelection {
            anchor: m_start,
            cursor: m_end,
        };
        self.ensure_caret_visible();
        self.damage = Damage::FULL;
    }

    fn ensure_caret_visible(&mut self) {
        if let Some(cr) = caret_rect(
            &self.doc_layout,
            &mut self.scene.text,
            self.editor.selection.cursor,
            0.0,
        ) {
            let top = cr.y - self.layout.editor_viewport.y - 24.0 * self.scale;
            let bot = cr.bottom() - self.layout.editor_viewport.y + 24.0 * self.scale;
            self.editor_scroller
                .ensure_visible(top.max(0.0), bot.max(0.0), self.layout.editor_viewport.height);
        }
    }

    fn update_link_suggest(&mut self) {
        if !self.editor_focused || self.selected_note.is_none() {
            self.link_suggest = None;
            return;
        }
        let pos = self.editor.selection.cursor;
        let Some(block) = self.editor.doc.blocks.get(pos.block_idx) else {
            self.link_suggest = None;
            return;
        };
        let plain = block.plain_text();
        let byte_idx: usize = plain
            .char_indices()
            .nth(pos.char_offset)
            .map_or(plain.len(), |(b, _)| b);
        let Some((trig_byte, query)) = find_note_link_trigger(&plain, byte_idx) else {
            self.link_suggest = None;
            return;
        };
        let trig_char = plain[..trig_byte].chars().count();
        let q_low = query.to_lowercase();
        let mut candidates: Vec<(NoteId, String)> = self
            .notes
            .iter()
            .filter(|n| !n.is_deleted() && !n.locked && Some(n.id) != self.selected_note)
            .filter(|n| q_low.is_empty() || n.title.to_lowercase().contains(&q_low))
            .map(|n| (n.id, n.title.clone()))
            .collect();
        candidates.truncate(6);
        if candidates.is_empty() {
            self.link_suggest = None;
            return;
        }
        let anchor = caret_rect(
            &self.doc_layout,
            &mut self.scene.text,
            pos,
            self.editor_scroller.offset(),
        )
        .map_or(
            (self.layout.editor_text_origin_x, self.layout.editor_viewport.y + 48.0),
            |r| (r.x, r.bottom() + 4.0 * self.scale),
        );
        self.link_suggest = Some(LinkSuggestState {
            block_idx: pos.block_idx,
            trigger_char: trig_char,
            end_char: pos.char_offset,
            candidates,
            selected_idx: 0,
            anchor,
        });
    }

    fn accept_link_suggest(&mut self) -> bool {
        let Some(ls) = self.link_suggest.take() else {
            return false;
        };
        let Some((note_id, title)) = ls.candidates.get(ls.selected_idx).cloned() else {
            return false;
        };
        if self.editor.replace_char_range_with_link(
            ls.block_idx,
            ls.trigger_char,
            ls.end_char,
            &title,
            LinkTarget::Note(note_id),
        ) {
            self.schedule_autosave();
            return true;
        }
        false
    }

    fn apply_format_action(&mut self, action: FormatAction) {
        if self.selected_note.is_none() {
            return;
        }
        let changed = match action {
            FormatAction::Paragraph(kind) => self.editor.set_paragraph_kind(kind),
            FormatAction::ToggleBold => self.editor.toggle_bold(),
            FormatAction::ToggleItalic => self.editor.toggle_italic(),
            FormatAction::ToggleUnderline => self.editor.toggle_underline(),
            FormatAction::ToggleStrike => self.editor.toggle_strikethrough(),
            FormatAction::Align(align) => self.editor.set_align(align),
            FormatAction::Indent => self.editor.indent_blocks(1),
            FormatAction::Outdent => self.editor.indent_blocks(-1),
            FormatAction::Highlight(color) => self.editor.set_highlight(color),
            FormatAction::InsertDivider => {
                self.editor.insert_divider();
                true
            }
            FormatAction::OpenLink => {
                self.set_format_popover_open(false);
                self.open_link_modal();
                return;
            }
        };
        if changed {
            self.schedule_autosave();
        } else {
            self.rebuild_doc_layout();
            self.damage = Damage::FULL;
        }
    }

    pub(super) fn set_format_popover_open(&mut self, open: bool) {
        self.format_popover_open = open;
        self.format_popover_hover = None;
        self.format_popover_press = None;
        if !open {
            self.format_popover_focus = None;
        }
        let target = if open { 1.0 } else { 0.0 };
        if self.appearance.reduce_motion || system_prefers_reduced_motion() {
            self.format_popover_spring.snap(target);
        } else {
            self.format_popover_spring.set_target(target);
            self.last_motion_at = Some(Instant::now());
        }
        self.rebuild_doc_layout();
        self.damage = Damage::FULL;
    }

    fn open_link_modal(&mut self) {
        if self.selected_note.is_none() {
            return;
        }
        let existing = match self.editor.active_inline_style().link {
            Some(LinkTarget::Url(u)) => u,
            Some(LinkTarget::Note(id)) => self
                .notes
                .iter()
                .find(|n| n.id == id)
                .map_or_else(String::new, |n| n.title.clone()),
            None => String::new(),
        };
        self.link_field.set_text(&existing);
        self.link_modal_open = true;
        self.editor_focused = false;
        self.find_focused = false;
        self.replace_focused = false;
        self.search_focused = false;
        self.show_caret = false;
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn apply_link_modal(&mut self) {
        let raw = self.link_field.text().trim().to_string();
        if raw.is_empty() {
            return;
        }
        let lower = raw.to_ascii_lowercase();
        let target = if lower.starts_with("https://")
            || lower.starts_with("http://")
            || lower.starts_with("mailto:")
        {
            LinkTarget::Url(raw.clone())
        } else if let Some(note) = self
            .notes
            .iter()
            .find(|n| !n.is_deleted() && !n.locked && n.title.eq_ignore_ascii_case(&raw))
        {
            LinkTarget::Note(note.id)
        } else {
            LinkTarget::Url(format!("https://{raw}"))
        };
        if self.editor.selection.is_collapsed() {
            let pos = self.editor.selection.cursor;
            self.editor.replace_char_range_with_link(
                pos.block_idx,
                pos.char_offset,
                pos.char_offset,
                &raw,
                target,
            );
        } else {
            self.editor.set_link(Some(target));
        }
        self.link_modal_open = false;
        self.editor_focused = true;
        self.show_caret = self.focused;
        self.schedule_autosave();
    }

    pub(super) fn select_note(&mut self, note_id: Option<NoteId>) {
        if self.selected_note == note_id {
            return;
        }
        self.flush_dirty_note();
        self.history.visit(note_id, self.editor_scroller.offset());
        self.selected_note = note_id;
        if let Some(note) = note_id.and_then(|id| self.notes.iter().find(|n| n.id == id)) {
            self.editor.set_doc(note.doc.clone());
        } else {
            self.editor = EditorState::default();
        }
        self.editor_scroller.jump_to(0.0);
        self.link_suggest = None;
        self.refresh_find_matches();
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn create_note(&mut self, is_quick: bool) {
        self.flush_dirty_note();
        let now = unix_secs_now();
        let folder_id = match self.active_sidebar {
            SidebarSelection::Folder(fid) => Some(fid),
            _ => None,
        };
        let id = self.next_note_id;
        self.next_note_id += 1;
        let mut note = Note::new(
            id,
            folder_id,
            self.prefs.new_note_start.to_paragraph_kind(),
            now,
        );
        note.is_quick_note = is_quick;
        let _ = self.db.save_note(&note);
        self.notes.insert(0, note);
        self.selected_note = Some(id);
        self.history.visit(Some(id), self.editor_scroller.offset());
        self.editor.set_doc(self.notes[0].doc.clone());
        self.editor_focused = true;
        self.list_focused = false;
        self.search_focused = false;
        self.show_caret = self.focused;
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn create_folder(&mut self) {
        self.create_folder_with_parent(None);
    }

    fn create_folder_with_parent(&mut self, parent_id: Option<FolderId>) {
        let now = unix_secs_now();
        let id = self.next_folder_id;
        self.next_folder_id += 1;
        let base_name = self.strings().sidebar_new_folder;
        let count = self.folders.len() + 1;
        let name = if self.folders.iter().any(|f| f.name == base_name) {
            format!("{base_name} {count}")
        } else {
            base_name.to_string()
        };
        let folder = Folder {
            id,
            parent_id,
            name,
            sort_order: self.folders.len() as i32,
            created_at: now,
            sort_override: None,
        };
        let _ = self.db.save_folder(&folder);
        self.folders.push(folder);
        if let Some(pid) = parent_id {
            self.collapsed_folders.retain(|&c| c != pid);
        }
        self.active_sidebar = SidebarSelection::Folder(id);
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn delete_folder(&mut self, folder_id: FolderId) {
        let _ = self.db.delete_folder(folder_id);
        for n in &mut self.notes {
            if n.folder_id == Some(folder_id) {
                n.folder_id = None;
            }
        }
        for f in &mut self.folders {
            if f.parent_id == Some(folder_id) {
                f.parent_id = None;
            }
        }
        self.folders.retain(|f| f.id != folder_id);
        if self.active_sidebar == SidebarSelection::Folder(folder_id) {
            self.active_sidebar = SidebarSelection::System(SystemView::AllNotes);
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn empty_trash(&mut self) {
        let trashed: Vec<NoteId> = self
            .notes
            .iter()
            .filter(|n| n.is_deleted())
            .map(|n| n.id)
            .collect();
        for id in &trashed {
            let _ = self.db.delete_note_permanently(*id);
        }
        self.notes.retain(|n| !n.is_deleted());
        let _ = attachments::gc_orphans(&self.attachments_dir, &self.notes);
        if self.selected_note.is_some_and(|id| trashed.contains(&id)) {
            self.selected_note = None;
            self.editor = EditorState::default();
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn open_smart_folder_modal(&mut self) {
        let draft = SmartFolderDraft::new(self.strings().sidebar_new_smart_folder);
        let ml = SmartFolderModalLayout::compute(
            self.width as f32,
            self.height as f32,
            &draft,
            self.strings(),
            self.scale,
        );
        self.smart_folder_modal = Some((ml, draft));
        self.editor_focused = false;
        self.search_focused = false;
        self.find_focused = false;
        self.show_caret = false;
        self.damage = Damage::FULL;
    }

    fn save_smart_folder_modal(&mut self) {
        let Some((_, draft)) = self.smart_folder_modal.take() else {
            return;
        };
        let id = draft.editing_id.unwrap_or_else(|| {
            let next = self.next_smart_folder_id;
            self.next_smart_folder_id += 1;
            next
        });
        let sf = draft.build(id);
        if sf.name.is_empty() || sf.filters.is_empty() {
            return;
        }
        let _ = self.db.save_smart_folder(&sf);
        if let Some(slot) = self.smart_folders.iter_mut().find(|s| s.id == id) {
            *slot = sf;
        } else {
            self.smart_folders.push(sf);
        }
        self.active_sidebar = SidebarSelection::SmartFolder(id);
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn apply_rename_modal(&mut self) {
        let Some((target, field)) = self.rename_modal.take() else {
            return;
        };
        let new_name = field.text().trim().to_string();
        if new_name.is_empty() {
            self.damage = Damage::FULL;
            return;
        }
        match target {
            RenameTarget::Folder(fid) => {
                if let Some(f) = self.folders.iter_mut().find(|f| f.id == fid) {
                    f.name = new_name;
                    let cloned = f.clone();
                    let _ = self.db.save_folder(&cloned);
                }
            }
            RenameTarget::Tag(old_tag) => {
                for n in &mut self.notes {
                    if !n.locked && replace_tag_in_note(n, &old_tag, Some(&new_name)) {
                        let _ = self.db.save_note(n);
                    }
                }
                self.active_tags.retain(|t| t != &old_tag);
            }
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn move_note_to_folder(&mut self, note_id: NoteId, folder_id: Option<FolderId>) {
        if let Some(note) = self.notes.iter_mut().find(|n| n.id == note_id) {
            note.folder_id = folder_id;
            if note.is_deleted() {
                note.deleted_at = None;
            }
            let cloned = note.clone();
            let _ = self.db.save_note(&cloned);
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn schedule_autosave(&mut self) {
        self.pending_save_at = Some(Instant::now() + AUTOSAVE_DELAY);
        self.autosave_timer_dirty = true;
        let mut chrome_dirty = self.layout.link_modal.is_some() != self.link_modal_open
            || !self.search.is_empty()
            || matches!(self.active_sidebar, SidebarSelection::SmartFolder(_));
        if let Some(id) = self.selected_note
            && let Some(note) = self.notes.iter_mut().find(|n| n.id == id)
            && !note.locked
        {
            let old_title = note.title.clone();
            let old_tags = note.tags.clone();
            let old_preview_att = note.preview_attachment;
            let old_has_checklist = note.doc.has_checklist();
            let old_has_open_checklist = note.doc.has_open_checklist();
            let old_has_links = note.doc.has_links();
            let old_has_drawing = note.doc.has_drawing();
            let old_has_audio = note.doc.has_audio();
            let old_non_text_blocks = note
                .doc
                .blocks
                .iter()
                .filter(|b| !matches!(b.kind, BlockKind::Text { .. }))
                .count();
            let old_modified_at = note.modified_at;

            let now_secs = unix_secs_now();
            note.doc = self.editor.doc.clone();
            note.modified_at = now_secs;
            note.sync_derived_metadata();

            let new_non_text_blocks = note
                .doc
                .blocks
                .iter()
                .filter(|b| !matches!(b.kind, BlockKind::Text { .. }))
                .count();
            let media_dirty = new_non_text_blocks != old_non_text_blocks
                || note.doc.has_drawing() != old_has_drawing
                || note.preview_attachment != old_preview_att;

            let bucket_changed = {
                let offset = local_utc_offset_secs();
                let today = notes_core::civil_date_from_unix(now_secs, offset);
                notes_core::date_bucket_for(old_modified_at, offset, today)
                    != notes_core::date_bucket_for(now_secs, offset, today)
            };
            chrome_dirty |= note.title != old_title
                || note.tags != old_tags
                || note.doc.has_checklist() != old_has_checklist
                || note.doc.has_open_checklist() != old_has_open_checklist
                || note.doc.has_links() != old_has_links
                || note.doc.has_audio() != old_has_audio
                || media_dirty
                || bucket_changed;
        }
        if !chrome_dirty
            && self.prefs.default_sort.by == SortBy::DateEdited
            && let Some(id) = self.selected_note
        {
            let already_top = self
                .layout
                .list_entries
                .iter()
                .find_map(|entry| match entry {
                    layout::ListEntryLayout::Note { note_id, .. } => Some(*note_id),
                    layout::ListEntryLayout::Header { .. } => None,
                })
                .is_some_and(|first_id| first_id == id);
            if !already_top && self.layout.list_entries.len() > 1 {
                chrome_dirty = true;
            }
        }
        if chrome_dirty {
            self.rebuild_layout();
        } else {
            self.rebuild_doc_layout();
        }
        self.damage = Damage::FULL;
    }

    fn flush_dirty_note(&mut self) {
        if self.pending_save_at.take().is_some() {
            self.autosave_timer_dirty = true;
        }
        if let Some(id) = self.selected_note
            && let Some(note) = self.notes.iter().find(|n| n.id == id)
            && self.editor.dirty
        {
            let _ = self.db.save_note(note);
            self.editor.dirty = false;
        }
    }

    fn toggle_pin_selected(&mut self) {
        let Some(id) = self.selected_note else {
            return;
        };
        if let Some(note) = self.notes.iter_mut().find(|n| n.id == id) {
            note.pinned = !note.pinned;
            let cloned = note.clone();
            let _ = self.db.save_note(&cloned);
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn duplicate_selected(&mut self) {
        let Some(id) = self.selected_note else {
            return;
        };
        let Some(orig) = self.notes.iter().find(|n| n.id == id).cloned() else {
            return;
        };
        let new_id = self.next_note_id;
        self.next_note_id += 1;
        let now = unix_secs_now();
        let mut copy = orig;
        copy.id = new_id;
        copy.created_at = now;
        copy.modified_at = now;
        copy.pinned = false;
        let _ = self.db.save_note(&copy);
        self.notes.insert(0, copy);
        self.select_note(Some(new_id));
    }

    fn delete_or_restore_selected(&mut self) {
        let Some(id) = self.selected_note else {
            return;
        };
        let now = unix_secs_now();
        if let Some(note) = self.notes.iter_mut().find(|n| n.id == id) {
            if note.is_deleted() {
                note.deleted_at = None;
            } else {
                note.deleted_at = Some(now);
                note.pinned = false;
            }
            let cloned = note.clone();
            let _ = self.db.save_note(&cloned);
        }
        let next = self.filtered_notes().first().map(|n| n.id);
        self.selected_note = next;
        if let Some(nid) = next
            && let Some(n) = self.notes.iter().find(|n| n.id == nid)
        {
            self.editor.set_doc(n.doc.clone());
        } else {
            self.editor = EditorState::default();
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn delete_selected_permanently(&mut self) {
        let Some(id) = self.selected_note else {
            return;
        };
        let _ = self.db.delete_note_permanently(id);
        self.notes.retain(|n| n.id != id);
        let next = self.filtered_notes().first().map(|n| n.id);
        self.selected_note = next;
        self.editor = next
            .and_then(|nid| self.notes.iter().find(|n| n.id == nid))
            .map(|n| EditorState::new(n.doc.clone()))
            .unwrap_or_default();
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn copy_selected_as_markdown(&mut self) {
        let Some(id) = self.selected_note else {
            return;
        };
        if let Some(note) = self.notes.iter().find(|n| n.id == id)
            && !note.locked
        {
            let md = doc_to_markdown(&self.editor.doc);
            SystemClipboard.set_text(&md);
        }
    }

    fn go_history(&mut self, forward: bool) {
        let cur = self.editor_scroller.offset();
        let target = if forward {
            self.history.go_forward(cur)
        } else {
            self.history.go_back(cur)
        };
        if let Some((note_id, scroll)) = target {
            self.flush_dirty_note();
            self.selected_note = note_id;
            if let Some(note) = note_id.and_then(|id| self.notes.iter().find(|n| n.id == id)) {
                self.editor.set_doc(note.doc.clone());
            } else {
                self.editor = EditorState::default();
            }
            self.editor_scroller.jump_to(scroll);
            self.rebuild_layout();
            self.damage = Damage::FULL;
        }
    }

    fn queue_sort_menu(&mut self) {
        let s = self.strings();
        let sort = self.prefs.default_sort;
        let entries = vec![
            menu_item(1, s.sort_date_edited, sort.by == SortBy::DateEdited, false),
            menu_item(2, s.sort_date_created, sort.by == SortBy::DateCreated, false),
            menu_item(3, s.sort_title, sort.by == SortBy::Title, false),
            GlassMenuEntry::Separator,
            menu_item(
                4,
                if sort.direction == SortDirection::Descending {
                    s.sort_newest_first
                } else {
                    s.sort_oldest_first
                },
                false,
                false,
            ),
            menu_item(5, s.sort_group_by_date, sort.group_by_date, false),
        ];
        let actions = vec![
            (1, MenuAction::SortBy(SortBy::DateEdited)),
            (2, MenuAction::SortBy(SortBy::DateCreated)),
            (3, MenuAction::SortBy(SortBy::Title)),
            (4, MenuAction::ToggleSortDirection),
            (5, MenuAction::ToggleGroupByDate),
        ];
        let r = self.layout.sort_pill_rect;
        self.pending_menu = Some(PendingMenu {
            client_anchor: (r.x, r.bottom()),
            placement: AnchorPlacement::BelowLeft,
            entries,
            actions,
        });
    }

    fn accept_math_on_active_block(&mut self) -> bool {
        if self.prefs.math_mode == MathMode::Off {
            return false;
        }
        let b_idx = self.editor.selection.cursor.block_idx;
        let Some(res) = self
            .math_results
            .iter()
            .find(|m| m.block_idx == b_idx)
            .cloned()
        else {
            return false;
        };
        let plain = self
            .editor
            .doc
            .blocks
            .get(b_idx)
            .map_or_else(String::new, notes_core::Block::plain_text);
        if !plain.trim_end().ends_with('=') {
            return false;
        }
        let insert = format!(" {}", res.formatted);
        let len = plain.chars().count();
        self.editor.selection = DocSelection::collapsed(DocPos::new(b_idx, len));
        self.editor.insert_text(&insert);
        self.schedule_autosave();
        true
    }

    fn queue_table_menu(&mut self, block_idx: usize, row: usize, col: usize, x: f32, y: f32) {
        let s = self.strings();
        self.pending_menu = Some(PendingMenu {
            client_anchor: (x, y),
            placement: AnchorPlacement::Cursor,
            entries: vec![
                menu_item(1, s.table_add_row, false, false),
                menu_item(2, s.table_delete_row, false, true),
                GlassMenuEntry::Separator,
                menu_item(3, s.table_add_col, false, false),
                menu_item(4, s.table_delete_col, false, true),
                GlassMenuEntry::Separator,
                menu_item(5, s.table_convert_to_text, false, false),
            ],
            actions: vec![
                (1, MenuAction::TableAddRow(block_idx, row + 1)),
                (2, MenuAction::TableDeleteRow(block_idx, row)),
                (3, MenuAction::TableAddCol(block_idx, col + 1)),
                (4, MenuAction::TableDeleteCol(block_idx, col)),
                (5, MenuAction::TableConvertToText(block_idx)),
            ],
        });
    }

    fn queue_more_menu(&mut self, anchor: RectF, placement: AnchorPlacement) {
        let s = self.strings();
        let mut entries = vec![
            menu_item(1, s.new_note, false, false),
            menu_item(2, s.sidebar_new_folder, false, false),
            menu_item(8, s.sidebar_new_smart_folder, false, false),
            GlassMenuEntry::Separator,
            menu_item(
                9,
                if self.prefs.view_mode == ViewMode::Gallery {
                    s.view_as_list
                } else {
                    s.view_as_gallery
                },
                false,
                false,
            ),
        ];
        let mut actions = vec![
            (1, MenuAction::NewNote),
            (2, MenuAction::NewFolder),
            (8, MenuAction::NewSmartFolder),
            (9, MenuAction::ToggleViewMode),
        ];
        if matches!(
            self.active_sidebar,
            SidebarSelection::System(SystemView::RecentlyDeleted)
        ) {
            entries.push(menu_item(10, s.action_empty_trash, false, true));
            actions.push((10, MenuAction::EmptyTrash));
        }
        if let Some(note) = self
            .selected_note
            .and_then(|id| self.notes.iter().find(|n| n.id == id))
        {
            entries.push(GlassMenuEntry::Separator);
            entries.push(menu_item(
                3,
                if note.pinned {
                    s.action_unpin
                } else {
                    s.action_pin
                },
                false,
                false,
            ));
            actions.push((3, MenuAction::PinToggle));
            entries.push(menu_item(4, s.action_duplicate, false, false));
            actions.push((4, MenuAction::DuplicateNote));
            if !note.locked {
                entries.push(menu_item(5, s.action_copy_as_markdown, false, false));
                actions.push((5, MenuAction::CopyAsMarkdown));
                entries.push(menu_item(14, s.audio_record, false, false));
                actions.push((14, MenuAction::RecordAudio));
                entries.push(menu_item(16, s.action_export, false, false));
                actions.push((16, MenuAction::ExportNote));
            }
            entries.push(menu_item(17, s.action_import, false, false));
            actions.push((17, MenuAction::ImportNote));
            entries.push(menu_item(
                15,
                if note.locked {
                    s.action_unlock_note
                } else {
                    s.action_lock_note
                },
                false,
                false,
            ));
            actions.push((15, MenuAction::LockToggle));
            entries.push(menu_item(18, s.action_keep_on_top, self.keep_on_top, false));
            actions.push((18, MenuAction::ToggleKeepOnTop));
            entries.push(GlassMenuEntry::Separator);
            entries.push(menu_item(19, s.settings_title, false, false));
            actions.push((19, MenuAction::OpenSettings));
            entries.push(GlassMenuEntry::Separator);
            entries.push(GlassMenuEntry::section(s.settings_math_results));
            entries.push(menu_item(11, s.settings_math_suggest, self.prefs.math_mode == MathMode::Suggest, false));
            actions.push((11, MenuAction::SetMathMode(MathMode::Suggest)));
            entries.push(menu_item(12, s.settings_math_insert, self.prefs.math_mode == MathMode::Insert, false));
            actions.push((12, MenuAction::SetMathMode(MathMode::Insert)));
            entries.push(menu_item(13, s.settings_math_off, self.prefs.math_mode == MathMode::Off, false));
            actions.push((13, MenuAction::SetMathMode(MathMode::Off)));
            entries.push(GlassMenuEntry::Separator);
            if note.is_deleted() {
                entries.push(menu_item(6, s.action_restore, false, false));
                actions.push((6, MenuAction::DeleteOrRestoreNote));
                entries.push(menu_item(7, s.action_delete_permanently, false, true));
                actions.push((7, MenuAction::DeletePermanently));
            } else {
                entries.push(menu_item(6, s.action_delete, false, true));
                actions.push((6, MenuAction::DeleteOrRestoreNote));
            }
        }
        self.pending_menu = Some(PendingMenu {
            client_anchor: (anchor.x, anchor.bottom()),
            placement,
            entries,
            actions,
        });
    }

    fn queue_folder_menu(&mut self, folder_id: FolderId, x: f32, y: f32) {
        let s = self.strings();
        self.pending_menu = Some(PendingMenu {
            client_anchor: (x, y),
            placement: AnchorPlacement::Cursor,
            entries: vec![
                menu_item(1, s.sidebar_new_subfolder, false, false),
                menu_item(2, s.action_rename, false, false),
                GlassMenuEntry::Separator,
                menu_item(3, s.sidebar_delete_folder, false, true),
            ],
            actions: vec![
                (1, MenuAction::NewSubfolder(folder_id)),
                (2, MenuAction::RenameFolder(folder_id)),
                (3, MenuAction::DeleteFolder(folder_id)),
            ],
        });
    }

    fn queue_smart_folder_menu(&mut self, id: SmartFolderId, x: f32, y: f32) {
        let s = self.strings();
        self.pending_menu = Some(PendingMenu {
            client_anchor: (x, y),
            placement: AnchorPlacement::Cursor,
            entries: vec![menu_item(1, s.sidebar_delete_smart_folder, false, true)],
            actions: vec![(1, MenuAction::DeleteSmartFolder(id))],
        });
    }

    fn queue_tag_menu(&mut self, tag: String, x: f32, y: f32) {
        let s = self.strings();
        self.pending_menu = Some(PendingMenu {
            client_anchor: (x, y),
            placement: AnchorPlacement::Cursor,
            entries: vec![
                menu_item(1, s.sidebar_rename_tag, false, false),
                menu_item(2, s.sidebar_delete_tag, false, true),
            ],
            actions: vec![
                (1, MenuAction::RenameTag(tag.clone())),
                (2, MenuAction::DeleteTag(tag)),
            ],
        });
    }

    fn apply_menu_action(&mut self, action: MenuAction) {
        match action {
            MenuAction::SortBy(by) => {
                self.prefs.default_sort.by = by;
                self.persist_prefs();
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            MenuAction::ToggleSortDirection => {
                self.prefs.default_sort.direction = match self.prefs.default_sort.direction {
                    SortDirection::Descending => SortDirection::Ascending,
                    SortDirection::Ascending => SortDirection::Descending,
                };
                self.persist_prefs();
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            MenuAction::ToggleGroupByDate => {
                self.prefs.default_sort.group_by_date = !self.prefs.default_sort.group_by_date;
                self.persist_prefs();
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            MenuAction::PinToggle => self.toggle_pin_selected(),
            MenuAction::DuplicateNote => self.duplicate_selected(),
            MenuAction::CopyAsMarkdown => self.copy_selected_as_markdown(),
            MenuAction::DeleteOrRestoreNote => self.delete_or_restore_selected(),
            MenuAction::DeletePermanently => self.delete_selected_permanently(),
            MenuAction::NewNote => self.create_note(false),
            MenuAction::NewFolder => self.create_folder(),
            MenuAction::NewSubfolder(pid) => self.create_folder_with_parent(Some(pid)),
            MenuAction::RenameFolder(fid) => {
                let cur = self
                    .folders
                    .iter()
                    .find(|f| f.id == fid)
                    .map_or_else(String::new, |f| f.name.clone());
                self.rename_modal = Some((RenameTarget::Folder(fid), TextField::new(&cur, 64)));
                self.editor_focused = false;
                self.show_caret = false;
                self.damage = Damage::FULL;
            }
            MenuAction::DeleteFolder(fid) => self.delete_folder(fid),
            MenuAction::NewSmartFolder => self.open_smart_folder_modal(),
            MenuAction::DeleteSmartFolder(id) => {
                let _ = self.db.delete_smart_folder(id);
                self.smart_folders.retain(|sf| sf.id != id);
                if self.active_sidebar == SidebarSelection::SmartFolder(id) {
                    self.active_sidebar = SidebarSelection::System(SystemView::AllNotes);
                }
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            MenuAction::RenameTag(tag) => {
                self.rename_modal = Some((RenameTarget::Tag(tag.clone()), TextField::new(&tag, 48)));
                self.editor_focused = false;
                self.show_caret = false;
                self.damage = Damage::FULL;
            }
            MenuAction::DeleteTag(tag) => {
                for n in &mut self.notes {
                    if !n.locked && replace_tag_in_note(n, &tag, None) {
                        let _ = self.db.save_note(n);
                    }
                }
                self.active_tags.retain(|t| t != &tag);
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            MenuAction::ToggleViewMode => {
                self.prefs.view_mode = match self.prefs.view_mode {
                    ViewMode::List => ViewMode::Gallery,
                    ViewMode::Gallery => ViewMode::List,
                };
                self.persist_prefs();
                self.list_scroller.jump_to(0.0);
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            MenuAction::EmptyTrash => self.empty_trash(),
            MenuAction::TableAddRow(bi, at) => {
                if self.editor.table_mutate(bi, |t| {
                    t.add_row(at);
                    true
                }) {
                    self.schedule_autosave();
                }
            }
            MenuAction::TableDeleteRow(bi, row) => {
                if self.editor.table_mutate(bi, |t| t.remove_row(row)) {
                    self.active_table_cell = None;
                    self.schedule_autosave();
                }
            }
            MenuAction::TableAddCol(bi, at) => {
                if self.editor.table_mutate(bi, |t| {
                    t.add_col(at);
                    true
                }) {
                    self.schedule_autosave();
                }
            }
            MenuAction::TableDeleteCol(bi, col) => {
                if self.editor.table_mutate(bi, |t| t.remove_col(col)) {
                    self.active_table_cell = None;
                    self.schedule_autosave();
                }
            }
            MenuAction::TableConvertToText(bi) => {
                if self.editor.convert_table_to_text(bi) {
                    self.active_table_cell = None;
                    self.schedule_autosave();
                }
            }
            MenuAction::SetMathMode(mode) => {
                self.prefs.math_mode = mode;
                self.persist_prefs();
                self.rebuild_doc_layout();
                self.damage = Damage::FULL;
            }
            MenuAction::ShapePick(kind) => {
                self.markup_mode = MarkupMode::Shape(kind);
                self.damage = Damage::FULL;
            }
            MenuAction::MarkupClear => {
                if let Some(bi) = self.markup_block_idx
                    && let Some(BlockKind::Drawing(d)) =
                        self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
                {
                    d.strokes.clear();
                    d.shapes.clear();
                    d.text_boxes.clear();
                    self.selected_stroke_ids.clear();
                    self.bump_drawing_dirty();
                }
            }
            MenuAction::MarkupSaveSignature => {
                if let Some(bi) = self.markup_block_idx
                    && let Some(BlockKind::Drawing(d)) =
                        self.editor.doc.blocks.get(bi).map(|b| &b.kind)
                {
                    let picked: Vec<Stroke> = d
                        .strokes
                        .iter()
                        .filter(|s| self.selected_stroke_ids.contains(&s.id))
                        .cloned()
                        .collect();
                    if !picked.is_empty() {
                        self.saved_signature = picked;
                    }
                }
            }
            MenuAction::RecordAudio => self.start_audio_recording(),
            MenuAction::LockToggle => self.trigger_lock_toggle(),
            MenuAction::ExportNote => {
                if let Some(id) = self.selected_note
                    && let Some(n) = self.notes.iter().find(|n| n.id == id && !n.locked)
                {
                    self.pending_export_note = Some(n.clone());
                }
            }
            MenuAction::ImportNote => {
                self.pending_import_dialog = true;
            }
            MenuAction::ToggleKeepOnTop => {
                self.keep_on_top = !self.keep_on_top;
                self.pending_keep_on_top = Some(self.keep_on_top);
            }
            MenuAction::OpenSettings => {
                self.settings_open = true;
                self.damage = Damage::FULL;
            }
        }
    }

    fn persist_prefs(&self) {
        if let Some(ref path) = self.prefs_path {
            save_prefs(path, &self.prefs);
        }
    }

    fn set_appearance(&mut self, appearance: Appearance) {
        self.appearance = appearance;
        let lang = self.lang();
        set_active_language(lang);
        let reduced = self.appearance.reduce_motion || system_prefers_reduced_motion();
        self.list_scroller.set_reduced_motion(reduced);
        self.editor_scroller.set_reduced_motion(reduced);
        self.sidebar_scroller.set_reduced_motion(reduced);
        self.sidebar_phys.set_reduced_motion(reduced);
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn sidebar_adapter(&self) -> SidebarAdapter {
        let rows = self
            .layout
            .sidebar_rows
            .iter()
            .filter_map(|r| SidebarKey::from_selection(&r.selection).map(|k| (k, r.rect.center_y())))
            .collect();
        SidebarAdapter {
            current: SidebarKey::from_selection(&self.active_sidebar)
                .unwrap_or(SidebarKey::AllNotes),
            rows,
        }
    }

    pub(super) fn needs_frame(&self, anim_override: bool) -> bool {
        let adapter = self.sidebar_adapter();
        anim_override
            || self.lights_tick.is_some()
            || self.list_scroller.is_animating()
            || self.editor_scroller.is_animating()
            || self.sidebar_scroller.is_animating()
            || self.sidebar_phys.is_moving(&adapter)
            || self.format_popover_spring.is_moving()
            || self.markup_popover_spring.is_moving()
            || self.audio_recorder.as_ref().is_some_and(|r| !r.is_paused())
            || self.audio_player.is_some()
    }

    fn step_motion(&mut self, now: Instant) -> bool {
        let mut moved = false;
        if let Some(prev) = self.lights_tick {
            let dt = now.duration_since(prev).as_secs_f32().min(0.05);
            let active = self.chrome_anim.step(dt);
            self.lights.anim = self.chrome_anim.snapshot();
            self.lights_tick = active.then_some(now);
            moved = true;
        }
        let dt = self
            .last_motion_at
            .map_or(1.0 / 120.0, |prev| now.duration_since(prev).as_secs_f32())
            .clamp(0.0, 0.05);
        let s1 = self.list_scroller.step(dt);
        let s2 = self.editor_scroller.step(dt);
        let s3 = self.sidebar_scroller.step(dt);
        let adapter = self.sidebar_adapter();
        let sp = self.sidebar_phys.step(now, &adapter);
        let motion_pref =
            MotionPreference::from_reduced(self.appearance.reduce_motion || system_prefers_reduced_motion());
        let pop = self.format_popover_spring.step_with_motion(dt, motion_pref);
        let mpop = self.markup_popover_spring.step_with_motion(dt, motion_pref);
        let mut audio_tick = false;
        if let Some(ref player) = self.audio_player {
            if player.is_finished() {
                if let Some(p) = self.audio_player.take() {
                    p.stop();
                }
                audio_tick = true;
            } else if self
                .audio_last_poll
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(60))
            {
                self.audio_last_poll = Some(now);
                audio_tick = true;
            }
        }
        if let Some(ref rec) = self.audio_recorder
            && !rec.is_paused()
            && self
                .audio_last_poll
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(80))
        {
            self.audio_rec_peaks_cache = rec.live_peaks();
            self.audio_last_poll = Some(now);
            audio_tick = true;
        }
        if s1 || s2 || s3 || sp || pop || mpop || audio_tick {
            self.last_motion_at = Some(now);
            if s1 || s3 {
                self.rebuild_chrome_layout();
            }
            moved = true;
        } else {
            self.last_motion_at = None;
        }
        if let Some(due) = self.pending_save_at
            && now >= due
        {
            self.flush_dirty_note();
        }
        moved
    }

    pub(super) fn render_into(&mut self, pixels: &mut [u32], dirty: ScreenRect) {
        let nav = NavState {
            can_back: self.history.can_go_back(),
            can_forward: self.history.can_go_forward(),
            hovered: match self.hovered {
                Some(Hit::Nav(b)) => Some(b),
                _ => None,
            },
            pressed: match self.pressed {
                Some(Hit::Nav(b)) => Some(b),
                _ => None,
            },
            focused: match self.keyboard_focus {
                Some(Hit::Nav(b)) => Some(b),
                _ => None,
            },
        };
        let folder_title = self.active_folder_title();
        let note_count = self.filtered_notes().len();
        let selected_note = self
            .selected_note
            .and_then(|id| self.notes.iter().find(|n| n.id == id));
        let timestamp_label = selected_note
            .map(|n| {
                let ts = if self.show_created_timestamp {
                    n.created_at
                } else {
                    n.modified_at
                };
                self.format_full_timestamp(ts)
            })
            .unwrap_or_default();
        let lang = self.lang();
        let tz_offset = local_utc_offset_secs();
        let now_unix = unix_secs_now();
        let offset_fmt = |ts: i64| Self::format_short_date_with(ts, lang, tz_offset, now_unix);
        let note_titles = &self.notes;
        let note_title_fn = |nid: NoteId| -> Option<&str> {
            note_titles
                .iter()
                .find(|n| n.id == nid && !n.is_deleted())
                .map(|n| n.title.as_str())
        };
        let link_has_existing = self.editor.active_inline_style().link.is_some();
        let pop_progress = self.format_popover_spring.value;
        let format_popover = (self.format_popover_open || pop_progress > 0.01)
            .then_some(&self.format_popover_layout);
        let view = NotesView {
            appearance: self.appearance,
            os_dark: self.os_dark,
            has_glass_backdrop: self.layout.sidebar_shown && self.has_glass_backdrop,
            backdrop_luma: self.backdrop_luma,
            focused: self.focused,
            list_focused: self.list_focused,
            lights: self.lights,
            strings: self.strings(),
            accent_mode: self.prefs.accent_mode,
            nav,
            sidebar_motion: self.sidebar_phys.motion(),
            hovered: self.hovered.as_ref(),
            pressed: self.pressed.as_ref(),
            keyboard_focus: self.keyboard_focus.as_ref(),
            active_sidebar: &self.active_sidebar,
            folder_title: &folder_title,
            note_count,
            sort_by: self.prefs.default_sort.by,
            notes: &self.notes,
            folders: &self.folders,
            selected_note,
            doc_layout: &self.doc_layout,
            editor_doc: selected_note.map(|_| &self.editor.doc),
            editor_selection: self.editor.selection,
            editor_show_caret: self.editor_focused && self.show_caret,
            editor_scroll: self.editor_scroller.offset(),
            list_scroll: self.list_scroller.offset(),
            sidebar_scroll: self.sidebar_scroller.offset(),
            scrollbar_alpha_list: self.list_scroller.scrollbar_alpha,
            scrollbar_alpha_editor: self.editor_scroller.scrollbar_alpha,
            search: &self.search,
            search_expanded: self.search_expanded,
            search_focused: self.search_focused,
            timestamp_label: &timestamp_label,
            format_time_fn: &offset_fmt,
            note_title_fn: &note_title_fn,
            find_field: &self.find_field,
            replace_field: &self.replace_field,
            find_focused: self.find_focused,
            replace_focused: self.replace_focused,
            find_matches: &self.find_matches,
            active_match: self.active_match,
            hover_heading_idx: self.hover_heading_idx,
            format_popover,
            format_popover_progress: pop_progress,
            format_popover_hover: self.format_popover_hover,
            format_popover_press: self.format_popover_press,
            format_popover_focus: self.format_popover_focus,
            link_field: &self.link_field,
            link_has_existing,
            link_suggest: self.link_suggest.as_ref(),
            view_mode: self.prefs.view_mode,
            drag_target_folder: self.drag_target_folder,
            dragging_note: self.note_drag.and_then(|(id, _, _, cx, cy, active)| {
                if !active {
                    return None;
                }
                let untitled = notes_strings_in(lang).untitled_note;
                let t = self
                    .notes
                    .iter()
                    .find(|n| n.id == id)
                    .map_or(untitled, |n| {
                        if n.title.is_empty() {
                            untitled
                        } else {
                            n.title.as_str()
                        }
                    });
                Some((t, cx, cy))
            }),
            smart_folder_modal: self.smart_folder_modal.as_ref().map(|(l, d)| (l, d)),
            rename_modal: self.rename_modal.as_ref().map(|(t, f)| (t, f)),
            now_secs: now_unix,
            smart_folders: &self.smart_folders,
            active_table_cell: self.active_table_cell,
            math_mode: self.prefs.math_mode,
            math_results: &self.math_results,
            thumbs: &self.thumbs,
            browser_active: self.active_sidebar
                == SidebarSelection::System(SystemView::AttachmentsBrowser),
            browser_tab: self.browser_tab,
            browser_entries: &self.browser_entries,
            browser_layout: self.browser_layout.as_ref(),
            drawing_bitmaps: &self.drawing_bitmaps,
            note_thumbs: &self.note_thumbs,
            markup_active: self.markup_active,
            markup_block_idx: self.markup_block_idx,
            markup_mode: self.markup_mode,
            markup_color: self.markup_color,
            markup_width_idx: self.markup_width_idx,
            markup_bar: self.markup_bar_layout.as_ref(),
            markup_bar_hover: self.markup_bar_hover,
            markup_bar_press: self.markup_bar_press,
            markup_popover: (self.markup_popover_open || self.markup_popover_spring.value > 0.01)
                .then_some(self.markup_popover_layout.as_ref())
                .flatten(),
            markup_popover_progress: self.markup_popover_spring.value,
            markup_popover_hover_tool: self.markup_popover_hover_tool,
            markup_popover_hover_width: self.markup_popover_hover_width,
            markup_color_popover: self
                .markup_color_popover_open
                .then_some(self.markup_color_popover_layout.as_ref())
                .flatten(),
            active_stroke: self.active_stroke.as_ref(),
            active_shape: self.active_shape.as_ref(),
            lasso_poly: &self.lasso_poly,
            selected_stroke_ids: &self.selected_stroke_ids,
            audio_playing_block_id: self.audio_player.as_ref().map(|p| p.block_id),
            audio_progress: self.audio_player.as_ref().map_or(0.0, AudioPlayer::progress),
            audio_current_ms: self.audio_player.as_ref().map_or(0, AudioPlayer::current_ms),
            audio_speed: PLAYBACK_SPEEDS[self.audio_speed_idx % PLAYBACK_SPEEDS.len()],
            audio_recording: self.audio_recorder.is_some(),
            audio_paused: self.audio_recorder.as_ref().is_some_and(AudioRecorder::is_paused),
            audio_rec_elapsed_ms: self.audio_recorder.as_ref().map_or(0, AudioRecorder::elapsed_ms),
            audio_rec_peaks: &self.audio_rec_peaks_cache,
            audio_status_msg: self.audio_status_msg.as_deref(),
            lock_modal: self.lock_modal.as_ref().map(|lm| LockModalView {
                creating: lm.creating,
                password_len: lm.password.chars().count(),
                hint: &lm.hint,
                hint_focused: lm.hint_focused,
                error: lm.error.as_deref(),
            }),
            settings_open: self.settings_open,
            auto_sort_checklists: self.prefs.auto_sort_checklists,
            fetch_link_previews: self.prefs.fetch_link_previews,
        };
        self.scene.render_rect(
            pixels,
            self.width as usize,
            self.height as usize,
            &self.layout,
            &view,
            dirty,
        );
    }

    fn paint(&mut self, window: &mut MakoAppWindow) {
        if self.closing || window.is_minimized() || !self.damage.is_dirty() {
            return;
        }
        let needed = (self.width as usize) * (self.height as usize);
        if self.frame_buf.len() != needed {
            self.frame_buf.resize(needed, 0);
            self.damage = Damage::FULL;
        }
        self.has_glass_backdrop = window.has_glass_backdrop();
        if self.layout.sidebar_shown && self.has_glass_backdrop {
            let (sx, sy) =
                window.client_to_screen(self.layout.sidebar_rect.x, self.layout.sidebar_rect.y);
            self.backdrop_luma = self.wallpaper.luminance(ScreenRect::new(
                sx,
                sy,
                self.layout.sidebar_rect.width.round() as i32,
                self.layout.sidebar_rect.height.round() as i32,
            ));
        }
        let dirty = ScreenRect::new(0, 0, self.width as i32, self.height as i32);
        let glass_w = if self.layout.sidebar_shown {
            self.layout.sidebar_rect.width
        } else {
            0.0
        };
        window.set_glass_width(glass_w);
        let mut pixels = std::mem::take(&mut self.frame_buf);
        self.render_into(&mut pixels, dirty);
        self.frame_buf = pixels;
        if window
            .present_rects(self.width, self.height, &self.frame_buf, &[dirty])
            .is_ok()
        {
            self.present_failures = 0;
        } else {
            self.present_failures = self.present_failures.saturating_add(1);
        }
        self.damage = Damage::default();
    }

    fn activate_hit(&mut self, hit: Hit, x: f32, y: f32) {
        match hit {
            Hit::ToggleSidebar => {
                self.prefs.sidebar_visible = !self.prefs.sidebar_visible;
                self.persist_prefs();
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::NewFolder => self.create_folder(),
            Hit::NewNote => self.create_note(false),
            Hit::SidebarItem(sel) => {
                self.active_sidebar = sel;
                self.active_tags.clear();
                self.list_scroller.jump_to(0.0);
                let first = self.filtered_notes().first().map(|n| n.id);
                self.select_note(first);
                self.list_focused = true;
                self.editor_focused = false;
                self.show_caret = false;
            }
            Hit::TagChip(tag) => {
                if tag.is_empty() {
                    self.active_tags.clear();
                    self.active_sidebar = SidebarSelection::System(SystemView::AllNotes);
                } else if let Some(pos) = self.active_tags.iter().position(|t| t == &tag) {
                    self.active_tags.remove(pos);
                } else {
                    self.active_tags.push(tag);
                }
                self.list_scroller.jump_to(0.0);
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::NoteRow(id) => {
                self.select_note(Some(id));
                self.list_focused = true;
                self.editor_focused = false;
                self.search_focused = false;
                self.show_caret = false;
            }
            Hit::Nav(NavButton::Back) => self.go_history(false),
            Hit::Nav(NavButton::Forward) => self.go_history(true),
            Hit::SortToggle => self.queue_sort_menu(),
            Hit::ListMore => {
                self.queue_more_menu(self.layout.list_more_btn, AnchorPlacement::BelowRight)
            }
            Hit::EditorMore => {
                if let Some(r) = self.layout.editor_more_btn {
                    self.queue_more_menu(r, AnchorPlacement::BelowRight);
                }
            }
            Hit::Share => self.copy_selected_as_markdown(),
            Hit::Checklist => {
                if self.selected_note.is_some() {
                    let cur = self
                        .editor
                        .doc
                        .blocks
                        .get(self.editor.selection.cursor.block_idx)
                        .and_then(|b| b.paragraph_kind());
                    let next = if cur.is_some_and(ParagraphKind::is_checklist) {
                        ParagraphKind::Body
                    } else {
                        ParagraphKind::Checklist {
                            indent: 0,
                            checked: false,
                        }
                    };
                    self.editor.set_paragraph_kind(next);
                    self.schedule_autosave();
                }
            }
            Hit::Table => {
                if self.selected_note.is_some() {
                    self.editor.insert_table(2, 2);
                    self.schedule_autosave();
                }
            }
            Hit::Attach => {
                if self.selected_note.is_some() {
                    self.pending_attach_dialog = true;
                }
            }
            Hit::Markup => self.toggle_markup_mode(),
            Hit::FormatAa => {
                if self.selected_note.is_some() {
                    let next = !self.format_popover_open;
                    self.set_format_popover_open(next);
                }
            }
            Hit::FindInput => {
                self.find_focused = true;
                self.replace_focused = false;
                self.editor_focused = false;
                self.search_focused = false;
                self.show_caret = false;
                self.damage = Damage::FULL;
            }
            Hit::ReplaceInput => {
                self.replace_focused = true;
                self.find_focused = false;
                self.editor_focused = false;
                self.search_focused = false;
                self.show_caret = false;
                self.damage = Damage::FULL;
            }
            Hit::FindPrev => self.step_find_match(false),
            Hit::FindNext => self.step_find_match(true),
            Hit::FindToggleReplace => {
                self.replace_open = !self.replace_open;
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::FindClose => {
                self.find_open = false;
                self.replace_open = false;
                self.find_focused = false;
                self.replace_focused = false;
                self.find_matches.clear();
                self.active_match = None;
                self.editor_focused = true;
                self.show_caret = self.focused;
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::ReplaceOne => {
                if let Some(i) = self.active_match
                    && let Some(&(s, e)) = self.find_matches.get(i)
                {
                    let rep = self.replace_field.text().to_string();
                    if self.editor.replace_match(s, e, &rep) {
                        self.schedule_autosave();
                        self.refresh_find_matches();
                    }
                }
            }
            Hit::ReplaceAll => {
                let q = self.find_field.text().to_string();
                let rep = self.replace_field.text().to_string();
                if self.editor.replace_all_matches(&q, &rep) > 0 {
                    self.schedule_autosave();
                    self.refresh_find_matches();
                }
            }
            Hit::LinkInput => {}
            Hit::LinkApply => self.apply_link_modal(),
            Hit::LinkRemove => {
                self.editor.set_link(None);
                self.link_modal_open = false;
                self.editor_focused = true;
                self.show_caret = self.focused;
                self.schedule_autosave();
            }
            Hit::LinkCancel => {
                self.link_modal_open = false;
                self.editor_focused = true;
                self.show_caret = self.focused;
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::EmptyTrash => self.empty_trash(),
            Hit::QuickFilterChip(kind) => {
                if let Some(pos) = self.active_quick_filters.iter().position(|k| *k == kind) {
                    self.active_quick_filters.remove(pos);
                } else {
                    self.active_quick_filters.push(kind);
                }
                self.list_scroller.jump_to(0.0);
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::FolderChevron(fid) => {
                if let Some(pos) = self.collapsed_folders.iter().position(|&id| id == fid) {
                    self.collapsed_folders.remove(pos);
                } else {
                    self.collapsed_folders.push(fid);
                }
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::Search => {
                self.search_expanded = true;
                self.search_focused = true;
                self.editor_focused = false;
                self.show_caret = false;
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::SearchClear => {
                self.search.set_text("");
                self.list_scroller.jump_to(0.0);
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            Hit::Timestamp => {
                self.show_created_timestamp = !self.show_created_timestamp;
                self.damage = Damage::FULL;
            }
            Hit::EditorBody if self.selected_note.is_some() => {
                // 1. Interactive checklist circle click.
                let sy = self.editor_scroller.offset();
                let toggled = self.doc_layout.blocks.iter().find_map(|bv| {
                    let cr = bv.checkbox_rect?;
                    let hit_r = RectF::new(cr.x - 4.0, cr.y - sy - 4.0, cr.width + 8.0, cr.height + 8.0);
                    hit_r.contains(x, y).then_some(bv.block_idx)
                });
                if let Some(block_idx) = toggled {
                    self.editor
                        .toggle_checklist_item(block_idx, self.prefs.auto_sort_checklists);
                    self.schedule_autosave();
                    return;
                }
                // 2. Collapsible heading/subheading chevron click.
                let collapsed_hit = self.doc_layout.blocks.iter().find_map(|bv| {
                    let cv = bv.chevron_rect?;
                    let hit_r = RectF::new(cv.x - 4.0, cv.y - sy - 4.0, cv.width + 8.0, cv.height + 8.0);
                    hit_r.contains(x, y).then_some(bv.block_idx)
                });
                if let Some(block_idx) = collapsed_hit {
                    if self.editor.toggle_section_collapsed(block_idx) {
                        self.schedule_autosave();
                    }
                    return;
                }
                // 3. Native table cell or +row/+col handle click.
                let doc_y = y + sy;
                // 3b. Attachment click toggles image size (Large <-> Small).
                for bv in &self.doc_layout.blocks {
                    if bv.rect.contains(x, doc_y)
                        && let Some(BlockKind::Attachment(att)) =
                            self.editor.doc.blocks.get(bv.block_idx).map(|b| &b.kind)
                        && att.kind == notes_core::AttachmentKind::Image
                        && self.editor.toggle_attachment_display_size(bv.block_idx)
                    {
                        self.schedule_autosave();
                        return;
                    }
                }
                // 3c. Clicking a Drawing block enters Markup mode on it.
                for bv in &self.doc_layout.blocks {
                    if let Some(ref av) = bv.audio {
                        if av.play_btn.contains(x, doc_y) {
                            let fname = match self.editor.doc.blocks.get(av.block_idx).map(|b| &b.kind) {
                                Some(BlockKind::Audio(m)) => m.file_name.clone(),
                                _ => continue,
                            };
                            self.toggle_audio_play(av.block_id, &fname, 0.0);
                            return;
                        }
                        if av.speed_btn.contains(x, doc_y) {
                            self.audio_speed_idx = (self.audio_speed_idx + 1) % PLAYBACK_SPEEDS.len();
                            if let Some(p) = self.audio_player.take() {
                                let bid = p.block_id;
                                let prog = p.progress();
                                p.stop();
                                if let Some(BlockKind::Audio(m)) =
                                    self.editor.doc.blocks.get(av.block_idx).map(|b| &b.kind)
                                {
                                    self.toggle_audio_play(bid, &m.file_name.clone(), prog);
                                }
                            }
                            self.damage = Damage::FULL;
                            return;
                        }
                        if av.export_btn.contains(x, doc_y) {
                            if let Some(BlockKind::Audio(m)) =
                                self.editor.doc.blocks.get(av.block_idx).map(|b| &b.kind)
                            {
                                self.pending_export_wav =
                                    Some((m.file_name.clone(), format!("{}.wav", m.title)));
                            }
                            return;
                        }
                        if av.waveform_rect.contains(x, doc_y) {
                            let frac = ((x - av.waveform_rect.x) / av.waveform_rect.width.max(1.0))
                                .clamp(0.0, 0.99);
                            let fname = match self.editor.doc.blocks.get(av.block_idx).map(|b| &b.kind) {
                                Some(BlockKind::Audio(m)) => m.file_name.clone(),
                                _ => continue,
                            };
                            self.toggle_audio_play(av.block_id, &fname, frac);
                            return;
                        }
                    }
                    if bv.rect.contains(x, doc_y)
                        && matches!(
                            self.editor.doc.blocks.get(bv.block_idx).map(|b| &b.kind),
                            Some(BlockKind::Drawing(_))
                        )
                    {
                        self.markup_active = true;
                        self.markup_block_idx = Some(bv.block_idx);
                        self.active_table_cell = None;
                        self.rebuild_markup_layouts();
                        self.damage = Damage::FULL;
                        return;
                    }
                }
                for bv in &self.doc_layout.blocks {
                    if let Some(ref tv) = bv.table {
                        if tv.add_row_btn.contains(x, doc_y)
                            && self.active_table_cell.is_some_and(|(bi, _, _)| bi == tv.block_idx)
                        {
                            self.editor.table_mutate(tv.block_idx, |t| {
                                t.add_row(t.row_count());
                                true
                            });
                            self.schedule_autosave();
                            return;
                        }
                        if tv.add_col_btn.contains(x, doc_y)
                            && self.active_table_cell.is_some_and(|(bi, _, _)| bi == tv.block_idx)
                        {
                            self.editor.table_mutate(tv.block_idx, |t| {
                                t.add_col(t.col_count());
                                true
                            });
                            self.schedule_autosave();
                            return;
                        }
                        for r in 0..tv.rows {
                            for c in 0..tv.cols {
                                if tv.cell_rect(r, c).is_some_and(|cr| cr.contains(x, doc_y)) {
                                    self.active_table_cell = Some((tv.block_idx, r, c));
                                    self.editor_focused = true;
                                    self.list_focused = false;
                                    self.show_caret = true;
                                    self.damage = Damage::FULL;
                                    return;
                                }
                            }
                        }
                    }
                }
                self.active_table_cell = None;
                let pos = hit_test_pos(
                    &self.doc_layout,
                    &mut self.scene.text,
                    x,
                    y + sy,
                );
                self.editor.selection = DocSelection::collapsed(pos);
                self.editor_focused = true;
                self.list_focused = false;
                self.search_focused = false;
                self.find_focused = false;
                self.replace_focused = false;
                self.show_caret = true;
                self.update_link_suggest();
                self.damage = Damage::FULL;
            }
            _ => {}
        }
    }

    fn drain_ipc<W: NotesWindowHost>(&mut self, window: &mut W) {
        let mut msgs = Vec::new();
        if let Some(rx) = &self.ipc_rx {
            while let Ok(msg) = rx.try_recv() {
                msgs.push(msg);
            }
        }
        for msg in msgs {
            match msg {
                NotesMessage::Focus => window.focus_and_restore(),
                NotesMessage::OpenNote { note_id } => {
                    self.select_note(Some(note_id));
                    window.focus_and_restore();
                }
                NotesMessage::CreateQuickNote { title, body } => {
                    self.create_note(true);
                    if !title.is_empty() || !body.is_empty() {
                        let combined = if body.is_empty() {
                            title
                        } else {
                            format!("{title}\n{body}")
                        };
                        self.editor.insert_text(&combined);
                        self.schedule_autosave();
                    }
                    window.focus_and_restore();
                }
                NotesMessage::ShowAttachmentsBrowser => window.focus_and_restore(),
                NotesMessage::AppearanceChanged { appearance } => {
                    self.set_appearance(appearance);
                    window.set_dark_mode(self.is_dark());
                    window.set_glass(self.appearance.glass, self.is_dark());
                }
                NotesMessage::ReloadData => {
                    if let Ok(loaded) = self.db.load_all() {
                        self.folders = loaded.folders;
                        self.notes = loaded.notes;
                        self.rebuild_layout();
                        self.damage = Damage::FULL;
                    }
                }
            }
        }
    }

    fn handle_key(&mut self, key: u16, mods: WinModifiers) {
        // Navigation shortcuts (complete-system).
        if (mods.alt && key == vk::LEFT)
            || (mods.ctrl && key == VK_OEM_4)
            || key == VK_BROWSER_BACK
        {
            self.go_history(false);
            return;
        }
        if (mods.alt && key == vk::RIGHT)
            || (mods.ctrl && key == VK_OEM_6)
            || key == VK_BROWSER_FORWARD
        {
            self.go_history(true);
            return;
        }

        // Global Notes shortcuts.
        if mods.ctrl && mods.shift && key == VK_N {
            self.create_folder();
            return;
        }
        if mods.ctrl && !mods.shift && key == VK_N {
            self.create_note(false);
            return;
        }
        if mods.ctrl && mods.shift && key == VK_S {
            self.prefs.sidebar_visible = !self.prefs.sidebar_visible;
            self.persist_prefs();
            self.rebuild_layout();
            self.damage = Damage::FULL;
            return;
        }
        if mods.ctrl && key == VK_F && !mods.shift {
            if self.selected_note.is_some() && !self.search_focused {
                self.find_open = true;
                self.find_focused = true;
                self.replace_focused = false;
                self.editor_focused = false;
                self.search_focused = false;
                self.show_caret = false;
                self.refresh_find_matches();
            } else {
                self.search_expanded = true;
                self.search_focused = true;
                self.editor_focused = false;
                self.show_caret = false;
            }
            self.rebuild_layout();
            self.damage = Damage::FULL;
            return;
        }
        if mods.ctrl && mods.shift && key == VK_F {
            self.search_expanded = true;
            self.search_focused = true;
            self.find_focused = false;
            self.replace_focused = false;
            self.editor_focused = false;
            self.show_caret = false;
            self.rebuild_layout();
            self.damage = Damage::FULL;
            return;
        }
        if mods.ctrl && key == VK_H && self.selected_note.is_some() {
            self.find_open = true;
            self.replace_open = true;
            self.find_focused = true;
            self.replace_focused = false;
            self.editor_focused = false;
            self.search_focused = false;
            self.show_caret = false;
            self.refresh_find_matches();
            self.rebuild_layout();
            self.damage = Damage::FULL;
            return;
        }
        if mods.ctrl && key == VK_K && !mods.shift && self.selected_note.is_some() {
            self.open_link_modal();
            return;
        }
        if mods.ctrl && mods.shift && key == VK_K && self.selected_note.is_some() {
            self.trigger_lock_toggle();
            return;
        }
        if mods.ctrl && key == b'3' as u16 {
            self.active_sidebar = if self.active_sidebar
                == SidebarSelection::System(SystemView::AttachmentsBrowser)
            {
                SidebarSelection::System(SystemView::AllNotes)
            } else {
                SidebarSelection::System(SystemView::AttachmentsBrowser)
            };
            self.rebuild_layout();
            self.damage = Damage::FULL;
            return;
        }
        if key == vk::ESCAPE {
            if self.settings_open {
                self.settings_open = false;
                self.damage = Damage::FULL;
            } else if self.lock_modal.take().is_some() || self.audio_status_msg.take().is_some() {
                self.damage = Damage::FULL;
            } else if self.markup_color_popover_open {
                self.markup_color_popover_open = false;
                self.rebuild_markup_layouts();
                self.damage = Damage::FULL;
            } else if self.markup_popover_open {
                self.set_markup_popover_open(false);
            } else if self.markup_active {
                self.exit_markup_mode();
            } else if self.active_table_cell.is_some() {
                self.active_table_cell = None;
                self.damage = Damage::FULL;
            } else if self.smart_folder_modal.is_some() {
                self.smart_folder_modal = None;
                self.damage = Damage::FULL;
            } else if self.rename_modal.is_some() {
                self.rename_modal = None;
                self.damage = Damage::FULL;
            } else if self.link_modal_open {
                self.link_modal_open = false;
                self.editor_focused = true;
                self.show_caret = self.focused;
                self.rebuild_layout();
                self.damage = Damage::FULL;
            } else if self.link_suggest.is_some() {
                self.link_suggest = None;
                self.damage = Damage::FULL;
            } else if self.format_popover_open {
                self.set_format_popover_open(false);
            } else if self.find_open {
                self.activate_hit(Hit::FindClose, 0.0, 0.0);
            } else if self.search_focused || self.search_expanded {
                self.search_focused = false;
                if self.search.is_empty() {
                    self.search_expanded = false;
                }
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            return;
        }

        if self.markup_active
            && !self.selected_stroke_ids.is_empty()
            && matches!(key, vk::DELETE | vk::BACKSPACE)
            && let Some(bi) = self.markup_block_idx
            && let Some(BlockKind::Drawing(d)) =
                self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
        {
            let ids = std::mem::take(&mut self.selected_stroke_ids);
            d.remove_by_ids(&ids);
            self.bump_drawing_dirty();
            return;
        }

        if let Some(ref mut lm) = self.lock_modal {
            match key {
                vk::ENTER => self.apply_lock_modal(),
                vk::TAB if lm.creating => {
                    lm.hint_focused = !lm.hint_focused;
                    self.damage = Damage::FULL;
                }
                vk::BACKSPACE => {
                    if lm.hint_focused {
                        lm.hint.pop();
                    } else {
                        lm.password.pop();
                    }
                    lm.error = None;
                    self.damage = Damage::FULL;
                }
                _ => {}
            }
            return;
        }

        // Smart Folder modal keyboard routing.
        if let Some((_, ref mut draft)) = self.smart_folder_modal {
            if key == vk::ENTER {
                self.save_smart_folder_modal();
                return;
            }
            if key == vk::TAB {
                draft.name_focused = !draft.name_focused;
                self.damage = Damage::FULL;
                return;
            }
            let f = if draft.name_focused {
                &mut draft.name
            } else {
                &mut draft.tag
            };
            if matches!(
                f.key(to_ui_key(key), to_ui_modifiers(mods), &mut SystemClipboard),
                FieldEvent::Edited | FieldEvent::Moved
            ) {
                self.damage = Damage::FULL;
            }
            return;
        }

        // Rename modal keyboard routing.
        if let Some((_, ref mut field)) = self.rename_modal {
            if key == vk::ENTER {
                self.apply_rename_modal();
                return;
            }
            if matches!(
                field.key(to_ui_key(key), to_ui_modifiers(mods), &mut SystemClipboard),
                FieldEvent::Edited | FieldEvent::Moved
            ) {
                self.damage = Damage::FULL;
            }
            return;
        }

        // Link modal keyboard routing.
        if self.link_modal_open {
            if key == vk::ENTER {
                self.apply_link_modal();
                return;
            }
            let ev = self.link_field.key(
                to_ui_key(key),
                to_ui_modifiers(mods),
                &mut SystemClipboard,
            );
            if matches!(ev, FieldEvent::Edited | FieldEvent::Moved) {
                self.damage = Damage::FULL;
            }
            return;
        }

        // Find / Replace bar keyboard routing.
        if self.find_focused || self.replace_focused {
            if key == vk::ENTER {
                self.step_find_match(!mods.shift);
                return;
            }
            if key == vk::TAB && self.replace_open {
                std::mem::swap(&mut self.find_focused, &mut self.replace_focused);
                self.damage = Damage::FULL;
                return;
            }
            let field = if self.find_focused {
                &mut self.find_field
            } else {
                &mut self.replace_field
            };
            let ev = field.key(to_ui_key(key), to_ui_modifiers(mods), &mut SystemClipboard);
            if matches!(ev, FieldEvent::Edited | FieldEvent::Moved) {
                if self.find_focused {
                    self.refresh_find_matches();
                }
                self.damage = Damage::FULL;
            }
            return;
        }

        // `>>` note-link autocomplete keyboard routing.
        if let Some(ref mut ls) = self.link_suggest {
            match key {
                vk::DOWN => {
                    ls.selected_idx = (ls.selected_idx + 1) % ls.candidates.len().min(6);
                    self.damage = Damage::FULL;
                    return;
                }
                vk::UP => {
                    let count = ls.candidates.len().min(6);
                    ls.selected_idx = (ls.selected_idx + count - 1) % count;
                    self.damage = Damage::FULL;
                    return;
                }
                vk::ENTER | vk::TAB => {
                    let _ = self.accept_link_suggest();
                    return;
                }
                _ => {}
            }
        }

        // Search input routing.
        if self.search_focused {
            let ev = self.search.key(
                to_ui_key(key),
                to_ui_modifiers(mods),
                &mut SystemClipboard,
            );
            if matches!(ev, FieldEvent::Edited | FieldEvent::Moved) {
                self.list_scroller.jump_to(0.0);
                self.rebuild_layout();
                self.damage = Damage::FULL;
            }
            return;
        }

        // Tab traversal across toolbar/chrome when editor isn't capturing Tab.
        if key == vk::TAB && !self.editor_focused && !self.layout.focus_order.is_empty() {
            let len = self.layout.focus_order.len();
            let cur = self
                .keyboard_focus
                .as_ref()
                .and_then(|f| self.layout.focus_order.iter().position(|x| x == f));
            let next_idx = match (cur, mods.shift) {
                (Some(i), false) => (i + 1) % len,
                (Some(i), true) => (i + len - 1) % len,
                (None, false) => 0,
                (None, true) => len - 1,
            };
            self.keyboard_focus = Some(self.layout.focus_order[next_idx].clone());
            self.damage = Damage::FULL;
            return;
        }

        // Editor keyboard input.
        if self.editor_focused && self.selected_note.is_some() {
            if mods.ctrl {
                match key {
                    VK_Z if mods.shift => {
                        if self.editor.redo() {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    VK_Z => {
                        if self.editor.undo() {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    VK_Y => {
                        if self.editor.redo() {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    VK_B => {
                        if self.editor.toggle_bold() {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    VK_I => {
                        if self.editor.toggle_italic() {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    VK_U => {
                        if self.editor.toggle_underline() {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    VK_X if mods.shift => {
                        if self.editor.toggle_strikethrough() {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    VK_L if mods.shift => {
                        self.activate_hit(Hit::Checklist, 0.0, 0.0);
                        return;
                    }
                    VK_L => {
                        self.editor.insert_divider();
                        self.schedule_autosave();
                        return;
                    }
                    k if k == b'A' as u16 => {
                        self.editor.select_all();
                        self.damage = Damage::FULL;
                        return;
                    }
                    k if k == b'C' as u16 => {
                        SystemClipboard.set_text(&self.editor.selected_text());
                        return;
                    }
                    k if k == b'X' as u16 => {
                        SystemClipboard.set_text(&self.editor.selected_text());
                        self.editor.backspace();
                        self.schedule_autosave();
                        return;
                    }
                    k if k == b'V' as u16 => {
                        if let Some(txt) = SystemClipboard.editor_text() {
                            self.editor.insert_text(&txt);
                            self.schedule_autosave();
                        }
                        return;
                    }
                    _ => {}
                }
            }
            if mods.alt {
                match key {
                    vk::UP => {
                        if self.editor.move_block(-1) {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    vk::DOWN => {
                        if self.editor.move_block(1) {
                            self.schedule_autosave();
                        }
                        return;
                    }
                    _ => {}
                }
            }
            if let Some((bi, r, c)) = self.active_table_cell {
                let dims = match self.editor.doc.blocks.get(bi).map(|b| &b.kind) {
                    Some(BlockKind::Table(t)) => Some((t.row_count(), t.col_count())),
                    _ => None,
                };
                if let Some((rows, cols)) = dims {
                    match key {
                        vk::TAB => {
                            let (mut nr, mut nc) = (r, c);
                            if mods.shift {
                                if nc > 0 {
                                    nc -= 1;
                                } else if nr > 0 {
                                    nr -= 1;
                                    nc = cols - 1;
                                }
                            } else if nc + 1 < cols {
                                nc += 1;
                            } else if nr + 1 < rows {
                                nr += 1;
                                nc = 0;
                            } else {
                                self.editor.table_mutate(bi, |t| {
                                    t.add_row(rows);
                                    true
                                });
                                nr += 1;
                                nc = 0;
                                self.schedule_autosave();
                            }
                            self.active_table_cell = Some((bi, nr, nc));
                            self.damage = Damage::FULL;
                            return;
                        }
                        vk::UP if r > 0 => {
                            self.active_table_cell = Some((bi, r - 1, c));
                            self.damage = Damage::FULL;
                            return;
                        }
                        vk::DOWN if r + 1 < rows => {
                            self.active_table_cell = Some((bi, r + 1, c));
                            self.damage = Damage::FULL;
                            return;
                        }
                        vk::BACKSPACE => {
                            let cur = match self.editor.doc.blocks.get(bi).map(|b| &b.kind) {
                                Some(BlockKind::Table(t)) => {
                                    t.rows.get(r).and_then(|row| row.get(c)).map(notes_core::TableCell::plain_text).unwrap_or_default()
                                }
                                _ => String::new(),
                            };
                            let total = cur.chars().count();
                            if total > 0 {
                                let keep = shell_core::prev_cluster_char_offset(&cur, total);
                                let next: String = cur.chars().take(keep).collect();
                                self.editor.table_set_cell(bi, r, c, &next);
                                self.schedule_autosave();
                            }
                            return;
                        }
                        _ => {}
                    }
                }
            }
            match key {
                vk::TAB => {
                    if self.accept_math_on_active_block() {
                        return;
                    }
                    let delta = if mods.shift { -1 } else { 1 };
                    if self.editor.indent_blocks(delta) {
                        self.schedule_autosave();
                    }
                }
                vk::ENTER => {
                    if self.prefs.math_mode == MathMode::Suggest && self.accept_math_on_active_block() {
                        return;
                    }
                    self.editor.insert_newline();
                    self.link_suggest = None;
                    self.schedule_autosave();
                }
                vk::BACKSPACE => {
                    if self.editor.backspace() {
                        self.schedule_autosave();
                        self.update_link_suggest();
                    }
                }
                vk::DELETE => {
                    if self.editor.delete_forward() {
                        self.schedule_autosave();
                        self.update_link_suggest();
                    }
                }
                vk::HOME => {
                    let b = if mods.ctrl { 0 } else { self.editor.selection.cursor.block_idx };
                    let next = DocPos::new(b, 0);
                    self.editor.selection = if mods.shift {
                        DocSelection { anchor: self.editor.selection.anchor, cursor: next }
                    } else {
                        DocSelection::collapsed(next)
                    };
                    self.ensure_caret_visible();
                    self.damage = Damage::FULL;
                }
                vk::END => {
                    let b = if mods.ctrl {
                        self.editor.doc.blocks.len().saturating_sub(1)
                    } else {
                        self.editor.selection.cursor.block_idx
                    };
                    let len = self.editor.doc.blocks[b].text_char_len();
                    let next = DocPos::new(b, len);
                    self.editor.selection = if mods.shift {
                        DocSelection { anchor: self.editor.selection.anchor, cursor: next }
                    } else {
                        DocSelection::collapsed(next)
                    };
                    self.ensure_caret_visible();
                    self.damage = Damage::FULL;
                }
                vk::UP | vk::DOWN => {
                    if let Some(cr) = caret_rect(&self.doc_layout, &mut self.scene.text, self.editor.selection.cursor, 0.0) {
                        let target_y = if key == vk::UP {
                            cr.y - cr.height * 0.6
                        } else {
                            cr.bottom() + cr.height * 0.6
                        };
                        let next = hit_test_pos(&self.doc_layout, &mut self.scene.text, cr.x, target_y);
                        self.editor.selection = if mods.shift {
                            DocSelection { anchor: self.editor.selection.anchor, cursor: next }
                        } else {
                            DocSelection::collapsed(next)
                        };
                        self.ensure_caret_visible();
                        self.damage = Damage::FULL;
                    }
                }
                vk::PAGE_UP | vk::PAGE_DOWN => {
                    let dir = if key == vk::PAGE_UP { -1.0 } else { 1.0 };
                    self.editor_scroller
                        .scroll_by(dir * self.layout.editor_viewport.height * 0.85);
                    self.damage = Damage::FULL;
                }
                vk::LEFT => {
                    self.editor.move_cursor_left(mods.shift);
                    self.damage = Damage::FULL;
                }
                vk::RIGHT => {
                    self.editor.move_cursor_right(mods.shift);
                    self.damage = Damage::FULL;
                }
                _ => {}
            }
        }
    }
}

trait NotesWindowHost {
    fn capture_pointer(&self);
    fn release_pointer(&self);
    fn request_close(&self);
    fn minimize(&self);
    fn toggle_maximize(&self);
    fn window_rect(&self) -> ScreenRect;
    fn wake_handle(&self) -> crate::app_window::AppWakeHandle;
    fn set_dark_mode(&mut self, dark: bool);
    fn set_glass(&mut self, glass: shell_core::GlassProfile, dark: bool);
    fn focus_and_restore(&self);
    fn set_topmost(&mut self, topmost: bool);
    fn arm_autosave_timer(&mut self, delay_ms: u32);
    fn cancel_autosave_timer(&mut self);
    fn set_animating(&mut self, active: bool);
    fn paint_notes(&mut self, app: &mut NotesApp);
}

impl NotesWindowHost for MakoAppWindow {
    fn capture_pointer(&self) {
        MakoAppWindow::capture_pointer(self);
    }

    fn release_pointer(&self) {
        MakoAppWindow::release_pointer(self);
    }

    fn request_close(&self) {
        MakoAppWindow::request_close(self);
    }

    fn minimize(&self) {
        MakoAppWindow::minimize(self);
    }

    fn toggle_maximize(&self) {
        MakoAppWindow::toggle_maximize(self);
    }

    fn window_rect(&self) -> ScreenRect {
        MakoAppWindow::window_rect(self)
    }

    fn wake_handle(&self) -> crate::app_window::AppWakeHandle {
        MakoAppWindow::wake_handle(self)
    }

    fn set_dark_mode(&mut self, dark: bool) {
        MakoAppWindow::set_dark_mode(self, dark);
    }

    fn set_glass(&mut self, glass: shell_core::GlassProfile, dark: bool) {
        MakoAppWindow::set_glass(self, glass, dark);
    }

    fn focus_and_restore(&self) {
        MakoAppWindow::focus_and_restore(self);
    }

    fn set_topmost(&mut self, topmost: bool) {
        let hwnd = self.hwnd();
        let after = if topmost {
            windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST
        } else {
            windows::Win32::UI::WindowsAndMessaging::HWND_NOTOPMOST
        };
        // SAFETY: Standard Win32 z-order toggle for our own top-level window.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                hwnd,
                Some(after),
                0,
                0,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
            );
        }
    }

    fn set_animating(&mut self, active: bool) {
        MakoAppWindow::set_animating(self, active);
    }

    fn arm_autosave_timer(&mut self, delay_ms: u32) {
        let hwnd = self.hwnd();
        // SAFETY: Standard Win32 one-shot timer on our own window; `SetTimer` with the same ID
        // resets any pending deadline without leaking timers.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(
                Some(hwnd),
                AUTOSAVE_TIMER_ID,
                delay_ms.max(1),
                None,
            );
        }
    }

    fn cancel_autosave_timer(&mut self) {
        let hwnd = self.hwnd();
        // SAFETY: Cancels our own window's autosave timer if currently armed.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(
                Some(hwnd),
                AUTOSAVE_TIMER_ID,
            );
        }
    }

    fn paint_notes(&mut self, app: &mut NotesApp) {
        app.paint(self);
    }
}

impl NotesApp {
    fn sync_autosave_timer<W: NotesWindowHost>(&mut self, window: &mut W) {
        if !self.autosave_timer_dirty {
            return;
        }
        self.autosave_timer_dirty = false;
        if self.pending_save_at.is_some() {
            window.arm_autosave_timer(AUTOSAVE_DELAY.as_millis() as u32);
        } else {
            window.cancel_autosave_timer();
        }
    }

    /// Processes a single window event and always runs the post-event epilogue (keep-on-top,
    /// autosave timer sync, animation pacer update, and dirty repaint) so early returns inside
    /// event handlers can never freeze the displayed frame.
    fn handle_event<W: NotesWindowHost>(&mut self, window: &mut W, event: AppWindowEvent) {
        self.dispatch_event(window, event);
        self.settle(window);
    }

    /// Has the window show and do what an event, or a row of the menu bar, left to be done.
    fn settle<W: NotesWindowHost>(&mut self, window: &mut W) {
        if let Some(topmost) = self.pending_keep_on_top.take() {
            window.set_topmost(topmost);
        }
        self.sync_autosave_timer(window);
        let animating = self.needs_frame(false);
        window.set_animating(animating);
        if self.damage.is_dirty() {
            window.paint_notes(self);
        }
    }

    fn dispatch_event<W: NotesWindowHost>(&mut self, window: &mut W, event: AppWindowEvent) {
        match event {
            AppWindowEvent::MouseMove { x, y, .. } => {
                if let Some(drag) = self.splitter_drag {
                    match drag {
                        SplitterDrag::Sidebar { start_x, start_width_dip } => {
                            let dx_dip = (x - start_x) / self.scale;
                            self.prefs.sidebar_width_dip =
                                (start_width_dip + dx_dip).clamp(SIDEBAR_MIN_DIP, SIDEBAR_MAX_DIP);
                        }
                        SplitterDrag::List { start_x, start_width_dip } => {
                            let dx_dip = (x - start_x) / self.scale;
                            self.prefs.list_width_dip =
                                (start_width_dip + dx_dip).clamp(LIST_MIN_DIP, LIST_MAX_DIP);
                        }
                    }
                    self.rebuild_layout();
                    self.damage = Damage::FULL;
                    return;
                }
                if self.text_dragging && self.selected_note.is_some() {
                    let pos = hit_test_pos(
                        &self.doc_layout,
                        &mut self.scene.text,
                        x,
                        y + self.editor_scroller.offset(),
                    );
                    self.editor.selection.cursor = pos;
                    self.damage = Damage::FULL;
                    return;
                }
                if let Some((bi, ci, last_x, tbl_w)) = self.table_col_drag {
                    let dx = x - last_x;
                    if dx.abs() > 0.5 {
                        let dw = dx / tbl_w.max(60.0);
                        self.editor.table_mutate(bi, |t| t.resize_col(ci, dw));
                        self.table_col_drag = Some((bi, ci, x, tbl_w));
                        self.schedule_autosave();
                    }
                    return;
                }
                if let Some((nid, sx, sy, _, _, mut active)) = self.note_drag {
                    if !active && ((x - sx).abs() > 6.0 * self.scale || (y - sy).abs() > 6.0 * self.scale) {
                        active = true;
                    }
                    self.note_drag = Some((nid, sx, sy, x, y, active));
                    if active {
                        let target = if self.layout.sidebar_shown && self.layout.sidebar_viewport.contains(x, y) {
                            self.layout.sidebar_rows.iter().find_map(|r| {
                                if !r.rect.contains(x, y) {
                                    return None;
                                }
                                match r.selection {
                                    SidebarSelection::Folder(fid) => Some(Some(fid)),
                                    SidebarSelection::System(SystemView::AllNotes) => Some(None),
                                    _ => None,
                                }
                            })
                        } else {
                            None
                        };
                        self.drag_target_folder = target;
                        self.damage = Damage::FULL;
                    }
                    return;
                }
                if self.markup_pointer_active
                    && let Some(bi) = self.markup_block_idx
                    && let Some((card, dw, dh)) = self.drawing_block_rect(bi)
                {
                    let lx = ((x - card.x) / card.width.max(1.0) * dw).clamp(0.0, dw);
                    let ly = ((y - card.y) / card.height.max(1.0) * dh).clamp(0.0, dh);
                    match self.markup_mode {
                        MarkupMode::Tool(DrawingTool::Eraser) => {
                            let radius = STROKE_WIDTH_PRESETS[self.markup_width_idx.min(4)].max(4.0);
                            if let Some(BlockKind::Drawing(d)) =
                                self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
                                && !d.erase_at(lx, ly, radius).is_empty()
                            {
                                self.bump_drawing_dirty();
                            }
                        }
                        MarkupMode::Tool(_) => {
                            if let Some(ref mut st) = self.active_stroke {
                                let t_ms = self
                                    .stroke_started_at
                                    .map_or(0, |st0| st0.elapsed().as_millis() as u32);
                                st.points.push(StrokePoint::new(lx, ly, 0.55, t_ms));
                            }
                        }
                        MarkupMode::Shape(_) => {
                            if let Some(ref mut sh) = self.active_shape {
                                sh.x1 = lx;
                                sh.y1 = ly;
                            }
                        }
                        MarkupMode::Lasso => {
                            if let Some((px, py)) = self.lasso_move_last {
                                let dx = lx - px;
                                let dy = ly - py;
                                if let Some(BlockKind::Drawing(d)) =
                                    self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
                                {
                                    d.translate_by_ids(&self.selected_stroke_ids, dx, dy);
                                }
                                self.lasso_move_last = Some((lx, ly));
                                self.drawing_rev = self.drawing_rev.wrapping_add(1);
                                self.ensure_drawing_caches();
                            } else if self.lasso_dragging {
                                self.lasso_poly.push((lx, ly));
                            }
                        }
                        _ => {}
                    }
                    self.damage = Damage::FULL;
                    return;
                }
                if self.markup_active {
                    let bar_hit = self
                        .markup_bar_layout
                        .as_ref()
                        .and_then(|b| b.hit(x, y));
                    let mut changed = false;
                    if self.markup_bar_hover != bar_hit {
                        self.markup_bar_hover = bar_hit;
                        changed = true;
                    }
                    if self.markup_popover_open
                        && let Some(ref mp) = self.markup_popover_layout
                    {
                        let ht = mp.tools.iter().find(|(_, r)| r.contains(x, y)).map(|(t, _)| *t);
                        let hw = mp.widths.iter().find(|(_, r)| r.contains(x, y)).map(|(i, _)| *i);
                        if self.markup_popover_hover_tool != ht
                            || self.markup_popover_hover_width != hw
                        {
                            self.markup_popover_hover_tool = ht;
                            self.markup_popover_hover_width = hw;
                            changed = true;
                        }
                    }
                    if changed {
                        self.damage = Damage::FULL;
                    }
                }
                let l_changed = self
                    .lights
                    .state
                    .on_pointer_move(&self.layout.traffic_lights, x, y);
                self.lights_changed(l_changed);
                if self.format_popover_open {
                    let hit = self.format_popover_layout.hit_test(x, y);
                    if self.format_popover_hover != hit {
                        self.format_popover_hover = hit;
                        self.damage = Damage::FULL;
                    }
                    return;
                }
                let next_heading = if self.layout.editor_viewport.contains(x, y) {
                    let sy = self.editor_scroller.offset();
                    self.doc_layout.blocks.iter().find_map(|bv| {
                        bv.chevron_rect?;
                        let yr = bv.rect.y - sy;
                        (y >= yr && y <= yr + bv.rect.height + 6.0 * self.scale)
                            .then_some(bv.block_idx)
                    })
                } else {
                    None
                };
                if self.hover_heading_idx != next_heading {
                    self.hover_heading_idx = next_heading;
                    self.damage = Damage::FULL;
                }
                let next = self.layout.hit_test(x, y);
                if self.hovered != next {
                    self.hovered = next.clone();
                    if let Some(Hit::SidebarItem(sel)) = next {
                        self.sidebar_phys
                            .set_hovered(SidebarKey::from_selection(&sel));
                    } else {
                        self.sidebar_phys.set_hovered(None);
                    }
                    self.damage = Damage::FULL;
                }
            }
            AppWindowEvent::MouseLeave => {
                let l_changed = self.lights.state.on_pointer_leave();
                self.lights_changed(l_changed);
                self.hovered = None;
                self.format_popover_hover = None;
                self.sidebar_phys.set_hovered(None);
                self.damage = Damage::FULL;
            }
            AppWindowEvent::CaptureLost => {
                self.splitter_drag = None;
                self.text_dragging = false;
                self.note_drag = None;
                self.table_col_drag = None;
                self.drag_target_folder = None;
                self.markup_pointer_active = false;
                self.active_stroke = None;
                self.active_shape = None;
                self.lasso_poly.clear();
                self.lasso_dragging = false;
                self.lasso_move_last = None;
                self.markup_bar_press = None;
                self.format_popover_press = None;
                self.pressed = None;
            }
            AppWindowEvent::MouseDown { x, y, button: 0, mods } => {
                if self.settings_open {
                    let px = |d: f32| (d * self.scale).round();
                    let w = self.width as f32;
                    let h = self.height as f32;
                    let pw = px(420.0);
                    let ph = px(256.0);
                    let panel = RectF::new(((w - pw) * 0.5).round(), ((h - ph) * 0.5).round(), pw, ph);
                    let y0 = panel.y + px(54.0);
                    let row_hit = |ry: f32| RectF::new(panel.x + px(22.0), ry, panel.width - px(44.0), px(34.0)).contains(x, y);
                    let done_r = RectF::new(panel.right() - px(22.0) - px(82.0), panel.bottom() - px(44.0), px(82.0), px(28.0));
                    if done_r.contains(x, y) || !panel.contains(x, y) {
                        self.settings_open = false;
                    } else if row_hit(y0) {
                        self.prefs.accent_mode = if self.prefs.accent_mode == notes_core::NotesAccentMode::NotesYellow {
                            notes_core::NotesAccentMode::SystemAccent
                        } else {
                            notes_core::NotesAccentMode::NotesYellow
                        };
                        self.persist_prefs();
                    } else if row_hit(y0 + px(38.0)) {
                        self.prefs.auto_sort_checklists = !self.prefs.auto_sort_checklists;
                        self.persist_prefs();
                    } else if row_hit(y0 + px(76.0)) {
                        self.prefs.fetch_link_previews = !self.prefs.fetch_link_previews;
                        self.persist_prefs();
                    } else if row_hit(y0 + px(116.0)) {
                        self.prefs.math_mode = match self.prefs.math_mode {
                            MathMode::Suggest => MathMode::Insert,
                            MathMode::Insert => MathMode::Off,
                            MathMode::Off => MathMode::Suggest,
                        };
                        self.persist_prefs();
                        self.rebuild_doc_layout();
                    }
                    self.damage = Damage::FULL;
                    return;
                }
                if let Some(ref lm) = self.lock_modal {
                    let px = |d: f32| (d * self.scale).round();
                    let w = self.width as f32;
                    let h = self.height as f32;
                    let pw = px(360.0);
                    let ph = px(if lm.creating { 214.0 } else { 172.0 });
                    let panel = RectF::new(((w - pw) * 0.5).round(), ((h - ph) * 0.5).round(), pw, ph);
                    let ok_w = px(104.0);
                    let btn_h = px(28.0);
                    let ok_r = RectF::new(panel.right() - px(20.0) - ok_w, panel.bottom() - px(44.0), ok_w, btn_h);
                    let cancel_r = RectF::new(ok_r.x - px(8.0) - px(78.0), ok_r.y, px(78.0), btn_h);
                    let pass_r = RectF::new(panel.x + px(20.0), panel.y + px(68.0), panel.width - px(40.0), px(32.0));
                    if ok_r.contains(x, y) {
                        self.apply_lock_modal();
                    } else if cancel_r.contains(x, y) {
                        self.lock_modal = None;
                        self.damage = Damage::FULL;
                    } else if pass_r.contains(x, y) {
                        if let Some(ref mut lm_mut) = self.lock_modal {
                            lm_mut.hint_focused = false;
                        }
                        self.damage = Damage::FULL;
                    } else if lm.creating {
                        let hint_r = RectF::new(panel.x + px(20.0), pass_r.bottom() + px(10.0), panel.width - px(40.0), px(30.0));
                        if hint_r.contains(x, y) {
                            if let Some(ref mut lm_mut) = self.lock_modal {
                                lm_mut.hint_focused = true;
                            }
                            self.damage = Damage::FULL;
                        }
                    }
                    return;
                }
                if let Some((ref ml, ref mut draft)) = self.smart_folder_modal {
                    if ml.cancel_btn.contains(x, y) {
                        self.smart_folder_modal = None;
                        self.damage = Damage::FULL;
                        return;
                    }
                    if ml.save_btn.contains(x, y) {
                        self.save_smart_folder_modal();
                        return;
                    }
                    if ml.name_input.contains(x, y) {
                        draft.name_focused = true;
                        self.damage = Damage::FULL;
                        return;
                    }
                    if ml.tag_input.contains(x, y) {
                        draft.name_focused = false;
                        self.damage = Damage::FULL;
                        return;
                    }
                    for (key, r, _, _) in &ml.rules {
                        if r.contains(x, y) {
                            match key {
                                SfRuleKey::MatchAll => draft.match_mode = MatchMode::All,
                                SfRuleKey::MatchAny => draft.match_mode = MatchMode::Any,
                                SfRuleKey::Checklist => draft.has_checklist = !draft.has_checklist,
                                SfRuleKey::Pinned => draft.pinned_only = !draft.pinned_only,
                                SfRuleKey::Links => draft.has_links = !draft.has_links,
                                SfRuleKey::Attachments => draft.has_attachments = !draft.has_attachments,
                                SfRuleKey::Drawings => draft.has_drawings = !draft.has_drawings,
                                SfRuleKey::Locked => draft.locked_only = !draft.locked_only,
                                SfRuleKey::NoTags => draft.no_tags = !draft.no_tags,
                                SfRuleKey::Last7Days => draft.last_7_days = !draft.last_7_days,
                            }
                            self.rebuild_layout();
                            self.damage = Damage::FULL;
                            return;
                        }
                    }
                    return;
                }
                if let Some((_, ref field)) = self.rename_modal {
                    let _ = field;
                    let w = self.width as f32;
                    let h = self.height as f32;
                    let px = |d: f32| (d * self.scale).round();
                    let panel = RectF::new(((w - px(320.0)) * 0.5).round(), ((h - px(120.0)) * 0.5).round(), px(320.0), px(120.0));
                    let save_btn = RectF::new(panel.right() - px(16.0) - px(74.0), panel.bottom() - px(38.0), px(74.0), px(26.0));
                    let cancel_btn = RectF::new(save_btn.x - px(8.0) - px(74.0), save_btn.y, px(74.0), px(26.0));
                    if save_btn.contains(x, y) {
                        self.apply_rename_modal();
                    } else if cancel_btn.contains(x, y) {
                        self.rename_modal = None;
                        self.damage = Damage::FULL;
                    }
                    return;
                }
                if self.audio_recorder.is_some() || self.audio_status_msg.is_some() {
                    let px = |d: f32| (d * self.scale).round();
                    let bw = px(380.0).min(self.layout.editor_rect.width - px(32.0));
                    let bh = px(44.0);
                    let br = RectF::new(
                        (self.layout.editor_rect.center_x() - bw * 0.5).round(),
                        self.layout.editor_rect.bottom() - bh - px(16.0),
                        bw,
                        bh,
                    );
                    if br.contains(x, y) {
                        if let Some(ref rec) = self.audio_recorder {
                            let stop_r = RectF::new(br.right() - px(62.0), br.y + px(8.0), px(52.0), bh - px(16.0));
                            let pause_r = RectF::new(stop_r.x - px(60.0), stop_r.y, px(54.0), bh - px(16.0));
                            if stop_r.contains(x, y) {
                                self.stop_audio_recording();
                            } else if pause_r.contains(x, y) {
                                rec.toggle_pause();
                                self.damage = Damage::FULL;
                            }
                        } else {
                            self.audio_status_msg = None;
                            self.damage = Damage::FULL;
                        }
                        return;
                    }
                }
                if self.markup_active
                    && self.markup_color_popover_open
                    && let Some(ref cp) = self.markup_color_popover_layout
                {
                    if let Some((col, _)) = cp.swatches.iter().find(|(_, r)| r.contains(x, y)) {
                        self.markup_color = *col;
                        self.markup_color_popover_open = false;
                        self.rebuild_markup_layouts();
                        self.damage = Damage::FULL;
                        return;
                    }
                    if !cp.rect.contains(x, y) {
                        self.markup_color_popover_open = false;
                        self.rebuild_markup_layouts();
                        self.damage = Damage::FULL;
                    }
                }
                if self.markup_active
                    && self.markup_popover_open
                    && let Some(ref mp) = self.markup_popover_layout
                {
                    if let Some((wi, _)) = mp.widths.iter().find(|(_, r)| r.contains(x, y)) {
                        self.markup_width_idx = *wi;
                        self.damage = Damage::FULL;
                        return;
                    }
                    if let Some((tool, _)) = mp.tools.iter().find(|(_, r)| r.contains(x, y)) {
                        self.markup_mode = MarkupMode::Tool(*tool);
                        self.set_markup_popover_open(false);
                        return;
                    }
                    if !mp.rect.contains(x, y)
                        && !self
                            .markup_bar_layout
                            .as_ref()
                            .is_some_and(|b| b.tool_btn.contains(x, y))
                    {
                        self.set_markup_popover_open(false);
                    }
                }
                if self.markup_active
                    && let Some(ref bar) = self.markup_bar_layout
                    && let Some(hit) = bar.hit(x, y)
                {
                    let anchor = match hit {
                        MarkupBarHit::Shapes => bar.shapes_btn,
                        MarkupBarHit::ToolPicker => bar.tool_btn,
                        _ => bar.bar_rect,
                    };
                    self.markup_bar_press = Some(hit);
                    self.apply_markup_bar_hit(hit, anchor);
                    return;
                }
                if self.markup_active
                    && let Some(bi) = self.markup_block_idx
                    && let Some((card, dw, dh)) = self.drawing_block_rect(bi)
                    && card.contains(x, y)
                {
                    let lx = ((x - card.x) / card.width.max(1.0) * dw).clamp(0.0, dw);
                    let ly = ((y - card.y) / card.height.max(1.0) * dh).clamp(0.0, dh);
                    let width = STROKE_WIDTH_PRESETS[self.markup_width_idx.min(4)];
                    match self.markup_mode {
                        MarkupMode::Tool(DrawingTool::Eraser) => {
                            if let Some(BlockKind::Drawing(d)) =
                                self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
                                && !d.erase_at(lx, ly, width.max(4.0)).is_empty()
                            {
                                self.bump_drawing_dirty();
                            }
                            self.markup_pointer_active = true;
                            window.capture_pointer();
                        }
                        MarkupMode::Tool(tool) => {
                            self.stroke_started_at = Some(Instant::now());
                            self.active_stroke = Some(Stroke {
                                id: 0,
                                tool,
                                color: self.markup_color,
                                width,
                                opacity: tool.default_opacity(),
                                points: vec![StrokePoint::new(lx, ly, 0.55, 0)],
                            });
                            self.markup_pointer_active = true;
                            window.capture_pointer();
                        }
                        MarkupMode::Shape(kind) => {
                            self.active_shape = Some(DrawingShape {
                                id: 0,
                                kind,
                                color: self.markup_color,
                                width,
                                fill: None,
                                x0: lx,
                                y0: ly,
                                x1: lx,
                                y1: ly,
                            });
                            self.markup_pointer_active = true;
                            window.capture_pointer();
                        }
                        MarkupMode::Lasso => {
                            let hit_sel = if !self.selected_stroke_ids.is_empty() {
                                self.editor.doc.blocks.get(bi).and_then(|b| match &b.kind {
                                    BlockKind::Drawing(d) => Some(d.strokes.iter().any(|s| {
                                        self.selected_stroke_ids.contains(&s.id)
                                            && s.bounding_box()
                                                .is_some_and(|bb| bb.contains_point(lx, ly))
                                    })),
                                    _ => None,
                                })
                                .unwrap_or(false)
                            } else {
                                false
                            };
                            if hit_sel {
                                self.lasso_move_last = Some((lx, ly));
                            } else {
                                self.selected_stroke_ids.clear();
                                self.lasso_poly.clear();
                                self.lasso_poly.push((lx, ly));
                                self.lasso_dragging = true;
                            }
                            self.markup_pointer_active = true;
                            window.capture_pointer();
                        }
                        MarkupMode::TextBox => {
                            let label = self.strings().tool_text_box.to_string();
                            if let Some(BlockKind::Drawing(d)) =
                                self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
                            {
                                d.add_text_box(label, lx, ly, 160.0, self.markup_color, 14.0);
                                self.bump_drawing_dirty();
                            }
                        }
                        MarkupMode::Signature => {
                            let strokes = if self.saved_signature.is_empty() {
                                default_signature_strokes(lx, ly, self.markup_color)
                            } else {
                                self.saved_signature.clone()
                            };
                            if let Some(BlockKind::Drawing(d)) =
                                self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
                            {
                                for s in strokes {
                                    d.add_stroke(s.tool, s.color, s.width, s.opacity, s.points);
                                }
                                self.bump_drawing_dirty();
                            }
                        }
                    }
                    self.damage = Damage::FULL;
                    return;
                }
                if self.format_popover_open {
                    if let Some(action) = self.format_popover_layout.hit_test(x, y) {
                        self.format_popover_press = Some(action);
                        self.damage = Damage::FULL;
                        return;
                    }
                    if !self.format_popover_layout.contains(x, y)
                        && !self.layout.format_aa_btn.is_some_and(|r| r.contains(x, y))
                    {
                        self.set_format_popover_open(false);
                    }
                }
                if let Some(ref bl) = self.browser_layout {
                    for (tab, tr) in &bl.tabs {
                        if tr.contains(x, y) {
                            self.browser_tab = *tab;
                            self.rebuild_layout();
                            self.damage = Damage::FULL;
                            return;
                        }
                    }
                    for (nid, cr) in &bl.cards {
                        if cr.contains(x, y) {
                            self.active_sidebar = SidebarSelection::System(SystemView::AllNotes);
                            self.select_note(Some(*nid));
                            return;
                        }
                    }
                }
                if self.layout.traffic_lights.hit_button(x, y).is_some() {
                    let c = self
                        .lights
                        .state
                        .on_pointer_down(&self.layout.traffic_lights, x, y);
                    self.lights_changed(c);
                    window.capture_pointer();
                } else if let Some(hit) = self.layout.hit_test(x, y) {
                    match hit {
                        Hit::SplitterSidebar => {
                            self.splitter_drag = Some(SplitterDrag::Sidebar {
                                start_x: x,
                                start_width_dip: self.prefs.sidebar_width_dip,
                            });
                            window.capture_pointer();
                        }
                        Hit::SplitterList => {
                            self.splitter_drag = Some(SplitterDrag::List {
                                start_x: x,
                                start_width_dip: self.prefs.list_width_dip,
                            });
                            window.capture_pointer();
                        }
                        Hit::EditorBody => {
                            if mods.ctrl
                                && let Some(bv) = self
                                    .doc_layout
                                    .blocks
                                    .iter()
                                    .find(|bv| bv.rect.contains(x, y + self.editor_scroller.offset()))
                            {
                                match self.editor.doc.blocks.get(bv.block_idx).map(|b| &b.kind) {
                                    Some(BlockKind::Attachment(att)) => {
                                        attachments::open_attachment(&self.attachments_dir, att);
                                        return;
                                    }
                                    Some(BlockKind::LinkCard(card)) => {
                                        open_external_url(&card.url);
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                            if mods.ctrl
                                && let Some(target) =
                                    link_at(&self.doc_layout, x, y + self.editor_scroller.offset())
                            {
                                match target {
                                    LinkTarget::Url(url) => open_external_url(&url),
                                    LinkTarget::Note(nid) => self.select_note(Some(nid)),
                                }
                                return;
                            }
                            let doc_y = y + self.editor_scroller.offset();
                            let divider_hit = self.doc_layout.blocks.iter().find_map(|bv| {
                                let tv = bv.table.as_ref()?;
                                tv.col_dividers
                                    .iter()
                                    .enumerate()
                                    .find(|(_, dr)| dr.contains(x, doc_y))
                                    .map(|(ci, _)| (tv.block_idx, ci, x, tv.rect.width))
                            });
                            if let Some(drag) = divider_hit {
                                self.table_col_drag = Some(drag);
                                window.capture_pointer();
                                return;
                            }
                            self.activate_hit(hit, x, y);
                            self.text_dragging = self.selected_note.is_some() && self.active_table_cell.is_none();
                            if self.text_dragging {
                                window.capture_pointer();
                            }
                        }
                        Hit::NoteRow(id) => {
                            self.note_drag = Some((id, x, y, x, y, false));
                            self.pressed = Some(Hit::NoteRow(id));
                            window.capture_pointer();
                            self.damage = Damage::FULL;
                        }
                        other => {
                            self.pressed = Some(other);
                            self.damage = Damage::FULL;
                        }
                    }
                }
            }
            AppWindowEvent::MouseDown { x, y, button: 1, .. } => {
                match self.layout.hit_test(x, y) {
                    Some(Hit::EditorBody) => {
                        let doc_y = y + self.editor_scroller.offset();
                        let cell_hit = self.doc_layout.blocks.iter().find_map(|bv| {
                            let tv = bv.table.as_ref()?;
                            for r in 0..tv.rows {
                                for c in 0..tv.cols {
                                    if tv.cell_rect(r, c).is_some_and(|cr| cr.contains(x, doc_y)) {
                                        return Some((tv.block_idx, r, c));
                                    }
                                }
                            }
                            None
                        });
                        if let Some((bi, r, c)) = cell_hit {
                            self.active_table_cell = Some((bi, r, c));
                            self.queue_table_menu(bi, r, c, x, y);
                        }
                    }
                    Some(Hit::NoteRow(id)) => {
                        self.select_note(Some(id));
                        self.queue_more_menu(RectF::new(x, y, 1.0, 1.0), AnchorPlacement::Cursor);
                    }
                    Some(Hit::SidebarItem(SidebarSelection::Folder(fid))) => {
                        self.queue_folder_menu(fid, x, y);
                    }
                    Some(Hit::SidebarItem(SidebarSelection::SmartFolder(sid))) => {
                        self.queue_smart_folder_menu(sid, x, y);
                    }
                    Some(Hit::TagChip(tag)) if !tag.is_empty() => {
                        self.queue_tag_menu(tag, x, y);
                    }
                    _ => {}
                }
            }
            AppWindowEvent::MouseDown { button: 3, .. } => self.go_history(false),
            AppWindowEvent::MouseDown { button: 4, .. } => self.go_history(true),
            AppWindowEvent::MouseUp { x, y, button: 0, .. } => {
                if self.markup_pointer_active {
                    self.markup_pointer_active = false;
                    self.markup_bar_press = None;
                    window.release_pointer();
                    if let Some(bi) = self.markup_block_idx {
                        if let Some(st) = self.active_stroke.take()
                            && let Some(BlockKind::Drawing(d)) =
                                self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
                        {
                            d.add_stroke(st.tool, st.color, st.width, st.opacity, st.points);
                            self.bump_drawing_dirty();
                        }
                        if let Some(sh) = self.active_shape.take()
                            && let Some(BlockKind::Drawing(d)) =
                                self.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
                        {
                            d.add_shape(sh);
                            self.bump_drawing_dirty();
                        }
                        if self.lasso_dragging {
                            self.lasso_dragging = false;
                            let poly = std::mem::take(&mut self.lasso_poly);
                            if let Some(BlockKind::Drawing(d)) =
                                self.editor.doc.blocks.get(bi).map(|b| &b.kind)
                            {
                                self.selected_stroke_ids = d.select_in_lasso(&poly);
                            }
                        }
                        if self.lasso_move_last.take().is_some() {
                            self.bump_drawing_dirty();
                        }
                    }
                    self.stroke_started_at = None;
                    self.damage = Damage::FULL;
                    return;
                }
                self.markup_bar_press = None;
                if let Some(drag) = self.splitter_drag.take() {
                    let _ = drag;
                    window.release_pointer();
                    self.persist_prefs();
                }
                if self.text_dragging {
                    self.text_dragging = false;
                    window.release_pointer();
                }
                if let Some(action) = self
                    .lights
                    .state
                    .on_pointer_up(&self.layout.traffic_lights, x, y)
                    .action
                {
                    window.release_pointer();
                    match action {
                        ChromeAction::Close => {
                            self.closing = true;
                            window.request_close();
                        }
                        ChromeAction::Minimize => window.minimize(),
                        ChromeAction::ToggleMaximize => window.toggle_maximize(),
                    }
                    return;
                }
                if self.table_col_drag.take().is_some() {
                    window.release_pointer();
                    self.schedule_autosave();
                    return;
                }
                if let Some((nid, _, _, _, _, active)) = self.note_drag.take() {
                    let target = self.drag_target_folder.take();
                    window.release_pointer();
                    if active {
                        if let Some(folder_id) = target {
                            self.move_note_to_folder(nid, folder_id);
                        }
                        self.pressed = None;
                        self.damage = Damage::FULL;
                        return;
                    }
                }
                if let Some(pressed_act) = self.format_popover_press.take() {
                    if self.format_popover_layout.hit_test(x, y) == Some(pressed_act) {
                        self.apply_format_action(pressed_act);
                    }
                    self.damage = Damage::FULL;
                    return;
                }
                if let Some(pressed) = self.pressed.take() {
                    if self.layout.hit_test(x, y).as_ref() == Some(&pressed) {
                        self.activate_hit(pressed, x, y);
                    }
                    self.damage = Damage::FULL;
                }
            }
            AppWindowEvent::Wheel { x, y, delta_y, .. } => {
                if self.splitter_drag.is_some() {
                    return;
                }
                let step = -delta_y * WHEEL_STEP * self.scale;
                if self.layout.sidebar_shown && self.layout.sidebar_viewport.contains(x, y) {
                    self.sidebar_scroller.scroll_by(step);
                } else if self.layout.list_viewport.contains(x, y) {
                    self.list_scroller.scroll_by(step);
                } else if self.layout.editor_viewport.contains(x, y) {
                    self.editor_scroller.scroll_by(step);
                }
                self.damage = Damage::FULL;
            }
            AppWindowEvent::KeyDown { vk, mods } => self.handle_key(vk, mods),
            AppWindowEvent::Char(ch) => {
                if ch.is_control() {
                    return;
                }
                if let Some(ref mut lm) = self.lock_modal {
                    if lm.hint_focused {
                        if lm.hint.chars().count() < 64 {
                            lm.hint.push(ch);
                        }
                    } else if lm.password.chars().count() < 64 {
                        lm.password.push(ch);
                    }
                    lm.error = None;
                    self.damage = Damage::FULL;
                    return;
                }
                if let Some((_, ref mut draft)) = self.smart_folder_modal {
                    let f = if draft.name_focused {
                        &mut draft.name
                    } else {
                        &mut draft.tag
                    };
                    if f.char(ch) == FieldEvent::Edited {
                        self.damage = Damage::FULL;
                    }
                } else if let Some((_, ref mut field)) = self.rename_modal {
                    if field.char(ch) == FieldEvent::Edited {
                        self.damage = Damage::FULL;
                    }
                } else if self.link_modal_open {
                    if self.link_field.char(ch) == FieldEvent::Edited {
                        self.damage = Damage::FULL;
                    }
                } else if self.find_focused {
                    if self.find_field.char(ch) == FieldEvent::Edited {
                        self.refresh_find_matches();
                        self.damage = Damage::FULL;
                    }
                } else if self.replace_focused {
                    if self.replace_field.char(ch) == FieldEvent::Edited {
                        self.damage = Damage::FULL;
                    }
                } else if self.search_focused {
                    if self.search.char(ch) == FieldEvent::Edited {
                        self.list_scroller.jump_to(0.0);
                        self.rebuild_layout();
                        self.damage = Damage::FULL;
                    }
                } else if self.editor_focused && self.selected_note.is_some() {
                    if let Some((bi, r, c)) = self.active_table_cell {
                        let mut cur = match self.editor.doc.blocks.get(bi).map(|b| &b.kind) {
                            Some(BlockKind::Table(t)) => t
                                .rows
                                .get(r)
                                .and_then(|row| row.get(c))
                                .map(notes_core::TableCell::plain_text)
                                .unwrap_or_default(),
                            _ => String::new(),
                        };
                        cur.push(ch);
                        self.editor.table_set_cell(bi, r, c, &cur);
                        self.schedule_autosave();
                    } else {
                        let mut buf = [0u8; 4];
                        self.editor.insert_text(ch.encode_utf8(&mut buf));
                        self.schedule_autosave();
                        if ch == '=' && self.prefs.math_mode == MathMode::Insert {
                            let _ = self.accept_math_on_active_block();
                        }
                        self.update_link_suggest();
                    }
                }
            }
            AppWindowEvent::Resized {
                width,
                height,
                dpi_scale,
                maximized,
            } => {
                self.maximized = maximized;
                let c = self.lights.state.on_maximized_changed(maximized);
                self.lights_changed(c);
                self.set_size_and_scale(width, height, dpi_scale);
                self.wallpaper.follow(window.window_rect(), window.wake_handle());
            }
            AppWindowEvent::FocusChanged(focused) => {
                self.focused = focused;
                self.show_caret = focused && self.editor_focused;
                let c = self.lights.state.on_focus_changed(focused);
                self.lights_changed(c);
                self.damage = Damage::FULL;
            }
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.os_dark = dark;
                window.set_dark_mode(self.is_dark());
                self.damage = Damage::FULL;
            }
            AppWindowEvent::SystemMotionChanged(_) => {
                let reduced = self.appearance.reduce_motion || system_prefers_reduced_motion();
                self.list_scroller.set_reduced_motion(reduced);
                self.editor_scroller.set_reduced_motion(reduced);
                self.sidebar_scroller.set_reduced_motion(reduced);
                self.sidebar_phys.set_reduced_motion(reduced);
            }
            AppWindowEvent::WallpaperChanged => {
                self.wallpaper.load(window.window_rect(), window.wake_handle());
                if let Some(ref capture) = self.menu_capture {
                    refresh_menu_capture_wallpaper(capture);
                }
                self.damage = Damage::FULL;
            }
            AppWindowEvent::WorkerWake => {
                self.drain_ipc(window);
                self.damage = Damage::FULL;
            }
            AppWindowEvent::AnimationTick => {
                if self.step_motion(Instant::now()) {
                    self.damage = Damage::FULL;
                }
            }
            AppWindowEvent::Minimized => {
                // Release the CPU framebuffer while minimized; restored cleanly on Resized/PaintRequested.
                self.frame_buf = Vec::new();
                self.damage = Damage::default();
            }
            AppWindowEvent::PaintRequested => {
                self.damage = Damage::FULL;
            }
            AppWindowEvent::ExternalDrop(paths) => {
                self.ingest_attachment_paths(&paths);
            }
            AppWindowEvent::CloseRequested => {
                self.flush_dirty_note();
                self.closing = true;
                window.request_close();
            }
            _ => {}
        }
    }
}

impl AppWindowHandler for NotesApp {
    fn menus(&mut self) -> Vec<AppMenu> {
        self.app_menus()
    }

    fn menu_command(&mut self, window: &mut MakoAppWindow, command: u32) {
        if let Some(action) = self.menu_actions.get(command) {
            self.run_bar_action(action);
        }
        self.settle(window);
    }

    fn chrome_hit_test(&self, local_x: f32, local_y: f32) -> ChromeHitTarget {
        let light = self.layout.traffic_lights.hit_button(local_x, local_y);
        standard_chrome_hit_test(
            self.width as f32,
            self.height as f32,
            self.scale,
            true,
            self.maximized,
            local_x,
            local_y,
            light,
            self.layout.is_drag_area(local_x, local_y),
        )
    }

    fn cursor_shape(&self) -> WinCursor {
        if self.splitter_drag.is_some() {
            return WinCursor::ResizeEw;
        }
        match self.hovered {
            Some(Hit::SplitterSidebar | Hit::SplitterList) => WinCursor::ResizeEw,
            Some(Hit::EditorBody) => WinCursor::Text,
            Some(Hit::Search) if self.search_expanded => WinCursor::Text,
            _ => WinCursor::Arrow,
        }
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        self.handle_event(window, event);
    }

    fn raw_message(
        &mut self,
        window: &mut MakoAppWindow,
        msg: u32,
        wparam: usize,
        _lparam: isize,
    ) -> Option<isize> {
        if msg == windows::Win32::UI::WindowsAndMessaging::WM_TIMER && wparam == AUTOSAVE_TIMER_ID {
            window.cancel_autosave_timer();
            self.flush_dirty_note();
            self.autosave_timer_dirty = false;
            return Some(0);
        }
        None
    }

    fn take_deferred_modal(&mut self, window: &mut MakoAppWindow) -> Option<ModalTask> {
        if let Some(note) = self.pending_export_note.take() {
            let default_name = format!(
                "{}.md",
                if note.title.trim().is_empty() { "note" } else { note.title.trim() }
            );
            return Some(Box::new(move || {
                let filters = [
                    ("Markdown", "*.md"),
                    ("PDF", "*.pdf"),
                    ("HTML", "*.html"),
                    ("Text", "*.txt"),
                ];
                if let Some(dest) = crate::app_kit::file_dialog::pick_save_path(
                    &filters,
                    Some("md"),
                    Some(&default_name),
                ) {
                    let ext = dest.extension().and_then(|e| e.to_str()).unwrap_or("md");
                    if let Ok(bytes) = export::export_note(&note, ext) {
                        let _ = std::fs::write(dest, bytes);
                    }
                }
                None
            }));
        }
        if let Some(imported) = self.completed_import.take() {
            if let Some((title, doc)) = imported {
                self.create_note(false);
                if let Some(id) = self.selected_note {
                    self.editor.set_doc(doc);
                    if let Some(n) = self.notes.iter_mut().find(|n| n.id == id) {
                        n.title = title;
                    }
                    self.schedule_autosave();
                }
            }
            self.sync_autosave_timer(window);
            self.paint(window);
            window.set_animating(self.needs_frame(false));
        }
        if self.pending_import_dialog {
            self.pending_import_dialog = false;
            let completed = Rc::clone(&self.completed_import);
            return Some(Box::new(move || {
                let filters = [
                    ("Markdown", "*.md"),
                    ("HTML", "*.html"),
                    ("ENEX", "*.enex"),
                    ("Text", "*.txt"),
                ];
                let result = crate::app_kit::file_dialog::pick_open_path(&filters).and_then(|path| {
                    let raw = std::fs::read_to_string(&path).ok()?;
                    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("txt");
                    let doc = export::import_document(ext, &raw);
                    let title = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Imported")
                        .to_string();
                    Some((title, doc))
                });
                completed.set(Some(result));
                Some(Box::new(|win, handler| {
                    let _ = handler.take_deferred_modal(win);
                }))
            }));
        }
        if let Some((src_name, default_name)) = self.pending_export_wav.take() {
            let src_path = self.attachments_dir.join(src_name);
            let label = self.strings().audio_export_wav;
            return Some(Box::new(move || {
                let filters = [(label, "*.wav")];
                if let Some(dest) = crate::app_kit::file_dialog::pick_save_path(
                    &filters,
                    Some("wav"),
                    Some(&default_name),
                ) {
                    let _ = std::fs::copy(src_path, dest);
                }
                None
            }));
        }
        if let Some(picked) = self.completed_attach_path.take() {
            if let Some(path) = picked {
                self.ingest_attachment_paths(&[path]);
            }
            self.sync_autosave_timer(window);
            self.paint(window);
            window.set_animating(self.needs_frame(false));
        }
        if self.pending_attach_dialog {
            self.pending_attach_dialog = false;
            let completed = Rc::clone(&self.completed_attach_path);
            let s = self.strings();
            let img_label = s.att_photos;
            let pdf_label = s.att_pdfs;
            let all_label = s.sidebar_attachments;
            return Some(Box::new(move || {
                let filters = [
                    (img_label, "*.png;*.jpg;*.jpeg;*.webp;*.bmp"),
                    (pdf_label, "*.pdf"),
                    (all_label, "*.*"),
                ];
                let picked = crate::app_kit::file_dialog::pick_open_path(&filters);
                completed.set(Some(picked));
                Some(Box::new(|win, handler| {
                    let _ = handler.take_deferred_modal(win);
                }))
            }));
        }
        if let Some(outcome) = self.completed_menu_action.take() {
            if let Some(action) = outcome {
                self.apply_menu_action(action);
            }
            self.sync_autosave_timer(window);
            self.paint(window);
            window.set_animating(self.needs_frame(false));
        }

        let menu = self.pending_menu.take()?;
        window.release_pointer();
        let anchor = window.client_to_screen(menu.client_anchor.0, menu.client_anchor.1);
        let monitor_rect = window.monitor_rect();
        let theme = DockTheme::from_mode(self.appearance.glass_mode(self.os_dark))
            .with_appearance(self.appearance, self.os_dark);
        let scale = self.scale;
        let dcomp_ctx = window.ensure_dcomp_ctx();
        let completed = Rc::clone(&self.completed_menu_action);
        if self.menu_capture.is_none() {
            self.menu_capture = dcomp_ctx.as_deref().map(start_menu_capture);
        }
        let capture = self.menu_capture.clone();
        Some(Box::new(move || {
            let capture = capture.as_ref().and_then(wait_for_menu_capture);
            let cmd = show_glass_menu(
                anchor,
                monitor_rect,
                menu.placement,
                &theme,
                scale,
                &menu.entries,
                GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture.as_ref(),
                    dock_material: true,
                    ..Default::default()
                },
            );
            completed.set(Some(cmd.and_then(|id| menu.resolve(id))));
            Some(Box::new(|win, handler| {
                let _ = handler.take_deferred_modal(win);
            }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(reduced: bool) -> NotesApp {
        let fonts = Win32FontSource.load_ui_fonts();
        let db = NotesDb::open_in_memory().unwrap();
        let appearance = Appearance {
            reduce_motion: reduced,
            ..Appearance::default()
        };
        NotesApp::new_for_test(&fonts, appearance, false, Language::EnUs, db, 1180, 760, 1.0)
    }

    #[test]
    fn settled_notes_app_does_not_request_frames_at_idle() {
        let mut app = test_app(false);
        let now = Instant::now();
        for i in 1..=200 {
            app.step_motion(now + Duration::from_millis(i * 8));
        }
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn note_crud_history_and_sidebar_collapse_work() {
        let mut app = test_app(true);
        app.create_note(false);
        let id1 = app.selected_note.unwrap();
        app.editor.insert_text("First Note\nBody one");
        app.schedule_autosave();
        app.flush_dirty_note();

        app.create_note(false);
        let id2 = app.selected_note.unwrap();
        assert_ne!(id1, id2);
        app.editor.insert_text("Second Note");
        app.schedule_autosave();
        app.flush_dirty_note();

        // Back/Forward history restores previous note.
        assert!(app.history.can_go_back());
        app.go_history(false);
        assert_eq!(app.selected_note, Some(id1));
        app.go_history(true);
        assert_eq!(app.selected_note, Some(id2));

        // Sidebar collapse toggles cleanly.
        assert!(app.layout.sidebar_shown);
        app.activate_hit(Hit::ToggleSidebar, 0.0, 0.0);
        assert!(!app.layout.sidebar_shown);

        // Delete moves note to Recently Deleted.
        app.delete_or_restore_selected();
        assert!(app.notes.iter().find(|n| n.id == id2).unwrap().is_deleted());
    }

    #[test]
    fn menu_actions_sort_pin_and_duplicate() {
        let mut app = test_app(true);
        app.create_note(false);
        let id1 = app.selected_note.unwrap();
        app.apply_menu_action(MenuAction::PinToggle);
        assert!(app.notes.iter().find(|n| n.id == id1).unwrap().pinned);
        app.apply_menu_action(MenuAction::DuplicateNote);
        assert_eq!(app.notes.len(), 2);
        app.apply_menu_action(MenuAction::SortBy(SortBy::Title));
        assert_eq!(app.prefs.default_sort.by, SortBy::Title);
    }

    #[test]
    fn format_popover_find_replace_and_link_suggest_settle_to_idle() {
        let mut app = test_app(false);
        app.create_note(false);
        let target_id = app.selected_note.unwrap();
        app.editor.insert_text("Recipe Note");
        app.schedule_autosave();

        app.create_note(false);
        app.editor.insert_text("Heading\nAlpha beta alpha\n>>rec");
        app.schedule_autosave();

        // Format popover spring animates and settles cleanly to 0% idle.
        app.set_format_popover_open(true);
        let now = Instant::now();
        for i in 1..=200 {
            app.step_motion(now + Duration::from_millis(i * 8));
        }
        assert!(!app.format_popover_spring.is_moving());
        assert!(!app.needs_frame(false));
        app.apply_format_action(FormatAction::Align(notes_core::TextAlign::Center));
        assert_eq!(app.editor.active_block_align(), notes_core::TextAlign::Center);

        // Find & Replace finds both occurrences and replaces all.
        app.find_open = true;
        app.replace_open = true;
        app.find_field.set_text("alpha");
        app.replace_field.set_text("gamma");
        app.refresh_find_matches();
        assert_eq!(app.find_matches.len(), 2);
        app.activate_hit(Hit::ReplaceAll, 0.0, 0.0);
        assert_eq!(app.find_matches.len(), 0);
        assert!(app.editor.doc.plain_text().contains("gamma"));

        // `>>rec` note-link autocomplete finds and inserts link to Recipe Note.
        let last_b = app.editor.doc.blocks.len() - 1;
        let last_len = app.editor.doc.blocks[last_b].text_char_len();
        app.editor.selection = DocSelection::collapsed(DocPos::new(last_b, last_len));
        app.editor_focused = true;
        app.update_link_suggest();
        assert!(app.link_suggest.is_some());
        assert!(app.accept_link_suggest());
        assert_eq!(app.editor.doc.note_links(), vec![target_id]);
    }

    #[test]
    fn subfolders_smart_folders_gallery_drag_and_trash_work() {
        let mut app = test_app(true);
        app.create_folder_with_parent(None);
        let parent_id = app.folders[0].id;
        app.create_folder_with_parent(Some(parent_id));
        let child_id = app.folders[1].id;
        assert_eq!(app.folders[1].parent_id, Some(parent_id));

        // Hierarchical sidebar shows child; collapsing parent hides it.
        assert!(app.sidebar_items().iter().any(|it| it.0 == SidebarSelection::Folder(child_id)));
        app.activate_hit(Hit::FolderChevron(parent_id), 0.0, 0.0);
        assert!(!app.sidebar_items().iter().any(|it| it.0 == SidebarSelection::Folder(child_id)));

        // Create note with tag, move to folder, verify Smart Folder matches.
        app.create_note(false);
        let n1 = app.selected_note.unwrap();
        app.editor.insert_text("Soup #recipes");
        app.schedule_autosave();
        app.move_note_to_folder(n1, Some(parent_id));
        assert_eq!(app.notes[0].folder_id, Some(parent_id));

        app.open_smart_folder_modal();
        if let Some((_, ref mut draft)) = app.smart_folder_modal {
            draft.name.set_text("Cookbook");
            draft.tag.set_text("recipes");
        }
        app.save_smart_folder_modal();
        assert_eq!(app.smart_folders.len(), 1);
        assert_eq!(app.filtered_notes().len(), 1);

        // Gallery toggle updates layout.
        app.apply_menu_action(MenuAction::ToggleViewMode);
        assert!(app.layout.gallery_viewport.is_some());

        // Rename tag updates note and persists cleanly.
        app.rename_modal = Some((RenameTarget::Tag("recipes".into()), TextField::new("food", 48)));
        app.apply_rename_modal();
        assert!(app.notes[0].tags.contains(&"food".to_string()));

        // Delete & empty trash removes note permanently.
        app.delete_or_restore_selected();
        app.empty_trash();
        assert!(app.notes.is_empty());
    }

    #[test]
    fn tables_and_inline_math_work() {
        let mut app = test_app(true);
        app.create_note(false);
        app.editor.insert_text("Trip Budget\nflight = 1200\nhotel = 800\nflight + hotel =");
        app.schedule_autosave();
        assert_eq!(app.math_results.len(), 1);
        assert_eq!(app.math_results[0].formatted, "2000");

        // Accepting suggestion inserts result right after `=`.
        let last_b = app.editor.doc.blocks.len() - 1;
        app.editor.selection = DocSelection::collapsed(DocPos::new(
            last_b,
            app.editor.doc.blocks[last_b].text_char_len(),
        ));
        assert!(app.accept_math_on_active_block());
        assert!(app.editor.doc.plain_text().contains("flight + hotel = 2000"));

        // Native table insertion, cell edit, resize, and convert to text.
        app.editor.insert_table(2, 2);
        let tbl_idx = app.editor.doc.blocks.len() - 2;
        assert!(app.editor.table_set_cell(tbl_idx, 0, 0, "City"));
        assert!(app.editor.table_set_cell(tbl_idx, 0, 1, "Days"));
        assert!(app.editor.table_mutate(tbl_idx, |t| t.resize_col(0, 0.1)));
        assert!(app.editor.convert_table_to_text(tbl_idx));
        assert!(app.editor.doc.plain_text().contains("City\tDays"));
    }

    #[test]
    fn attachments_browser_indexes_and_excludes_locked_and_deleted() {
        let mut app = test_app(true);
        app.create_note(false);
        let n1 = app.selected_note.unwrap();
        let att_pdf = notes_core::AttachmentRef {
            id: 1,
            kind: notes_core::AttachmentKind::Pdf,
            display_name: "spec.pdf".into(),
            file_name: "abc.pdf".into(),
            sha256: "abc".into(),
            size_bytes: 4096,
            mime_type: "application/pdf".into(),
            width: None,
            height: None,
            page_count: Some(2),
            inline_size: notes_core::AttachmentDisplaySize::Large,
        };
        app.editor.insert_attachment(att_pdf.clone());
        app.editor.insert_link_card(notes_core::LinkCardMeta {
            url: "https://example.com".into(),
            title: Some("Example".into()),
            site_name: Some("example.com".into()),
            description: None,
        });
        app.schedule_autosave();
        let _ = app.editor.toggle_attachment_display_size(1);

        // Add a second locked note with a PDF; it must never leak into the browser.
        app.create_note(false);
        let n2 = app.selected_note.unwrap();
        let mut locked_att = att_pdf.clone();
        locked_att.id = 2;
        locked_att.display_name = "secret.pdf".into();
        app.editor.insert_attachment(locked_att);
        app.schedule_autosave();
        if let Some(note) = app.notes.iter_mut().find(|n| n.id == n2) {
            note.locked = true;
        }

        // Add a third deleted note with a PDF; it must not appear either.
        app.create_note(false);
        let n3 = app.selected_note.unwrap();
        let mut deleted_att = att_pdf;
        deleted_att.id = 3;
        deleted_att.display_name = "trashed.pdf".into();
        app.editor.insert_attachment(deleted_att);
        app.schedule_autosave();
        if let Some(note) = app.notes.iter_mut().find(|n| n.id == n3) {
            note.deleted_at = Some(100);
        }

        // Open Attachments Browser via Ctrl+3 equivalent (sidebar switch).
        app.active_sidebar = SidebarSelection::System(SystemView::AttachmentsBrowser);
        app.browser_tab = AttachmentTab::Pdfs;
        app.rebuild_layout();
        assert_eq!(app.browser_entries.len(), 1);
        assert_eq!(app.browser_entries[0].title, "spec.pdf");
        assert_eq!(app.browser_entries[0].note_id, n1);

        app.browser_tab = AttachmentTab::Links;
        app.rebuild_layout();
        assert_eq!(app.browser_entries.len(), 1);
        assert_eq!(app.browser_entries[0].title, "Example");
    }

    #[test]
    fn markup_mode_draw_lasso_erase_and_settle_idle() {
        let mut app = test_app(false);
        app.create_note(false);
        app.toggle_markup_mode();
        assert!(app.markup_active);
        let bi = app.markup_block_idx.unwrap();

        // Draw a calligraphic Reed stroke and confirm cache + thumbnail build.
        if let Some(BlockKind::Drawing(d)) =
            app.editor.doc.blocks.get_mut(bi).map(|b| &mut b.kind)
        {
            d.add_stroke(
                DrawingTool::Reed,
                0xD4_9B00,
                5.5,
                1.0,
                vec![
                    StrokePoint::new(40.0, 40.0, 0.7, 0),
                    StrokePoint::new(140.0, 90.0, 0.8, 32),
                ],
            );
        }
        app.bump_drawing_dirty();
        assert!(!app.drawing_bitmaps.is_empty());
        assert!(!app.note_thumbs.is_empty());
        assert_eq!(drawing_canvas::closest_width_idx(5.5), 2);

        // Open tool popover, step spring until settled -> 0% idle.
        app.set_markup_popover_open(true);
        let t0 = Instant::now();
        for i in 1..=120 {
            app.step_motion(t0 + Duration::from_millis(i * 16));
        }
        assert!(!app.markup_popover_spring.is_moving());
        assert!(app.markup_popover_spring.value > 0.99);

        // Close with Escape steps: popover first, then Markup mode.
        app.handle_key(vk::ESCAPE, WinModifiers::default());
        assert!(!app.markup_popover_open);
        app.handle_key(vk::ESCAPE, WinModifiers::default());
        assert!(!app.markup_active);
    }

    #[test]
    fn audio_block_insert_speed_cycle_and_idle_settlement() {
        let mut app = test_app(true);
        app.create_note(false);
        let peaks = audio::compute_peaks(&[0, 12000, -18000, 9000], 24);
        app.editor.insert_audio(notes_core::AudioMeta {
            attachment_id: 7,
            file_name: "demo.wav".into(),
            title: "Standup".into(),
            duration_ms: 42_000,
            peaks,
        });
        app.schedule_autosave();
        app.flush_dirty_note();
        let now = Instant::now();
        for i in 1..=20 {
            app.step_motion(now + Duration::from_millis(i * 16));
        }
        assert!(!app.needs_frame(false));

        // Cycling speed updates index cleanly without starting playback.
        app.audio_speed_idx = (app.audio_speed_idx + 1) % PLAYBACK_SPEEDS.len();
        assert_eq!(PLAYBACK_SPEEDS[app.audio_speed_idx], 1.25);
        assert!(!app.needs_frame(false));

        // Inline audio notice dismisses cleanly with Escape (never MessageBoxW).
        app.audio_status_msg = Some(app.strings().audio_mic_unavailable.to_string());
        app.handle_key(vk::ESCAPE, WinModifiers::default());
        assert!(app.audio_status_msg.is_none());
    }

    #[test]
    fn locked_note_encrypts_at_rest_and_excludes_fts() {
        let mut app = test_app(true);
        app.create_note(false);
        let id = app.selected_note.unwrap();
        app.editor.insert_text("Tax Return\nConfidential SSN 123-45-6789");
        app.schedule_autosave();
        app.flush_dirty_note();

        // Create vault and encrypt note using real Windows CNG BCrypt AES-256-GCM.
        app.trigger_lock_toggle();
        assert!(app.lock_modal.as_ref().is_some_and(|m| m.creating));
        if let Some(ref mut lm) = app.lock_modal {
            lm.password = "hunter2".into();
        }
        app.apply_lock_modal();
        assert!(app.notes.iter().find(|n| n.id == id).unwrap().locked);
        assert!(app.db.search_fts("Confidential").is_empty());
        let raw = app.db.load_raw_doc_json(id).unwrap();
        assert!(raw.starts_with(crypto::ENVELOPE_PREFIX));
        assert!(!raw.contains("Confidential"));

        // Wrong password keeps note locked.
        app.vault_key = None;
        app.trigger_lock_toggle();
        if let Some(ref mut lm) = app.lock_modal {
            lm.password = "wrong".into();
        }
        app.apply_lock_modal();
        assert!(app.lock_modal.as_ref().is_some_and(|m| m.error.is_some()));
        assert!(app.notes.iter().find(|n| n.id == id).unwrap().locked);

        // Right password decrypts and restores content.
        if let Some(ref mut lm) = app.lock_modal {
            lm.password = "hunter2".into();
        }
        app.apply_lock_modal();
        assert!(!app.notes.iter().find(|n| n.id == id).unwrap().locked);
        assert!(app.editor.doc.plain_text().contains("Confidential"));
    }

    #[derive(Default)]
    struct FakeWindowHost {
        paints: usize,
        animating: bool,
        autosave_timer_armed: bool,
        autosave_delay_ms: Option<u32>,
        topmost: Option<bool>,
    }

    impl FakeWindowHost {
        fn take_paints(&mut self) -> usize {
            std::mem::take(&mut self.paints)
        }
    }

    impl NotesWindowHost for FakeWindowHost {
        fn capture_pointer(&self) {}
        fn release_pointer(&self) {}
        fn request_close(&self) {}
        fn minimize(&self) {}
        fn toggle_maximize(&self) {}
        fn window_rect(&self) -> ScreenRect {
            ScreenRect::new(0, 0, 1180, 760)
        }
        fn wake_handle(&self) -> crate::app_window::AppWakeHandle {
            crate::app_window::AppWakeHandle::noop_for_test()
        }
        fn set_dark_mode(&mut self, _dark: bool) {}
        fn set_glass(&mut self, _glass: shell_core::GlassProfile, _dark: bool) {}
        fn focus_and_restore(&self) {}
        fn set_topmost(&mut self, topmost: bool) {
            self.topmost = Some(topmost);
        }
        fn arm_autosave_timer(&mut self, delay_ms: u32) {
            self.autosave_timer_armed = true;
            self.autosave_delay_ms = Some(delay_ms);
        }
        fn cancel_autosave_timer(&mut self) {
            self.autosave_timer_armed = false;
            self.autosave_delay_ms = None;
        }
        fn set_animating(&mut self, active: bool) {
            self.animating = active;
        }
        fn paint_notes(&mut self, app: &mut NotesApp) {
            self.paints += 1;
            app.damage = Damage::CLEAN;
        }
    }

    #[test]
    fn format_popover_pointer_flow_paints_hover_press_and_style_change_immediately() {
        let mut app = test_app(true);
        let mut host = FakeWindowHost::default();
        app.create_note(false);
        app.editor.insert_text("Meeting Notes");
        app.schedule_autosave();
        app.flush_dirty_note();
        app.step_motion(Instant::now());
        assert!(!app.needs_frame(false), "app starts settled at 0% GPU");
        app.damage = Damage::CLEAN;
        host.autosave_timer_armed = false;

        let title_font_px = app.doc_layout.lines[0].font_px;
        assert_eq!(app.editor.active_block_kind(), ParagraphKind::Title);

        // Open `Aa` popover via real pointer events through handle_event.
        let aa = app.layout.format_aa_btn.expect("format Aa button rect");
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseDown {
                x: aa.center_x(),
                y: aa.center_y(),
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert_eq!(host.take_paints(), 1);
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseUp {
                x: aa.center_x(),
                y: aa.center_y(),
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert!(app.format_popover_open);
        assert_eq!(host.take_paints(), 1);
        assert!(!host.animating, "reduced motion popover settles at 0% GPU");

        let heading_rect = app
            .format_popover_layout
            .items
            .iter()
            .find(|it| it.action == FormatAction::Paragraph(ParagraphKind::Heading))
            .expect("Heading button in Aa popover")
            .rect;
        let body_rect = app
            .format_popover_layout
            .items
            .iter()
            .find(|it| it.action == FormatAction::Paragraph(ParagraphKind::Body))
            .expect("Body button in Aa popover")
            .rect;

        // Hover over Heading -> 1 immediate paint; moving within same button -> 0 extra paints.
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseMove {
                x: heading_rect.center_x(),
                y: heading_rect.center_y(),
                mods: WinModifiers::default(),
            },
        );
        assert_eq!(
            app.format_popover_hover,
            Some(FormatAction::Paragraph(ParagraphKind::Heading))
        );
        assert_eq!(host.take_paints(), 1);
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseMove {
                x: heading_rect.center_x() + 1.0,
                y: heading_rect.center_y(),
                mods: WinModifiers::default(),
            },
        );
        assert_eq!(host.take_paints(), 0);

        // MouseDown on Heading -> immediate pressed feedback paint.
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseDown {
                x: heading_rect.center_x(),
                y: heading_rect.center_y(),
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert_eq!(
            app.format_popover_press,
            Some(FormatAction::Paragraph(ParagraphKind::Heading))
        );
        assert_eq!(host.take_paints(), 1);

        // MouseUp on Heading -> applies style, re-lays out doc, repaints immediately, arms autosave.
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseUp {
                x: heading_rect.center_x(),
                y: heading_rect.center_y(),
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert_eq!(host.take_paints(), 1);
        assert_eq!(app.editor.active_block_kind(), ParagraphKind::Heading);
        assert!(app.doc_layout.lines[0].font_px < title_font_px);
        assert!(
            app.format_popover_layout
                .items
                .iter()
                .find(|it| it.action == FormatAction::Paragraph(ParagraphKind::Heading))
                .is_some_and(|it| it.selected)
        );
        assert!(host.autosave_timer_armed);
        assert!(!host.animating);

        // Press on Body, drag out and release outside -> cancels without applying Body.
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseDown {
                x: body_rect.center_x(),
                y: body_rect.center_y(),
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert_eq!(host.take_paints(), 1);
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseUp {
                x: 4.0,
                y: 4.0,
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert_eq!(app.editor.active_block_kind(), ParagraphKind::Heading);
        assert!(app.format_popover_press.is_none());
        assert_eq!(host.take_paints(), 1);

        // MouseLeave clears popover hover; CaptureLost clears popover press.
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseMove {
                x: body_rect.center_x(),
                y: body_rect.center_y(),
                mods: WinModifiers::default(),
            },
        );
        assert!(app.format_popover_hover.is_some());
        let _ = host.take_paints();
        app.handle_event(&mut host, AppWindowEvent::MouseLeave);
        assert!(app.format_popover_hover.is_none());
        assert_eq!(host.take_paints(), 1);

        app.handle_event(
            &mut host,
            AppWindowEvent::MouseDown {
                x: body_rect.center_x(),
                y: body_rect.center_y(),
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert!(app.format_popover_press.is_some());
        app.handle_event(&mut host, AppWindowEvent::CaptureLost);
        assert!(app.format_popover_press.is_none());
    }

    #[test]
    fn modal_and_settings_clicks_paint_immediately_via_handle_event() {
        let mut app = test_app(true);
        let mut host = FakeWindowHost::default();
        app.create_note(false);
        app.damage = Damage::CLEAN;

        // Settings sheet click toggles preference and paints immediately.
        app.settings_open = true;
        let initial_accent = app.prefs.accent_mode;
        let pw = 420.0_f32;
        let ph = 256.0_f32;
        let px = ((app.width as f32 - pw) * 0.5).round();
        let py = ((app.height as f32 - ph) * 0.5).round();
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseDown {
                x: px + 40.0,
                y: py + 64.0,
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert_ne!(app.prefs.accent_mode, initial_accent);
        assert_eq!(host.take_paints(), 1);

        // Clicking outside settings closes the sheet and paints immediately.
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseDown {
                x: 8.0,
                y: 8.0,
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert!(!app.settings_open);
        assert_eq!(host.take_paints(), 1);

        // Lock modal typing and cancel button both repaint immediately.
        app.trigger_lock_toggle();
        app.damage = Damage::CLEAN;
        app.handle_event(&mut host, AppWindowEvent::Char('s'));
        assert_eq!(
            app.lock_modal.as_ref().map(|m| m.password.as_str()),
            Some("s")
        );
        assert_eq!(host.take_paints(), 1);

        let lpw = 360.0_f32;
        let lph = 214.0_f32;
        let lx = ((app.width as f32 - lpw) * 0.5).round();
        let ly = ((app.height as f32 - lph) * 0.5).round();
        let ok_x = lx + lpw - 20.0 - 104.0;
        let cancel_x = ok_x - 8.0 - 78.0;
        let cancel_y = ly + lph - 44.0;
        app.handle_event(
            &mut host,
            AppWindowEvent::MouseDown {
                x: cancel_x + 20.0,
                y: cancel_y + 12.0,
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        assert!(app.lock_modal.is_none());
        assert_eq!(host.take_paints(), 1);
    }

    #[test]
    fn autosave_timer_arms_without_waking_gpu_and_flushes_cleanly() {
        let mut app = test_app(true);
        let mut host = FakeWindowHost::default();
        app.create_note(false);
        app.editor_focused = true;
        app.flush_dirty_note();
        app.sync_autosave_timer(&mut host);
        app.step_motion(Instant::now());
        assert!(!app.needs_frame(false), "app starts settled at 0% GPU");
        app.damage = Damage::CLEAN;

        app.handle_event(&mut host, AppWindowEvent::Char('A'));
        assert_eq!(host.take_paints(), 1);
        assert!(app.editor.dirty);
        assert!(host.autosave_timer_armed);
        assert_eq!(
            host.autosave_delay_ms,
            Some(AUTOSAVE_DELAY.as_millis() as u32)
        );
        assert!(
            !host.animating,
            "autosave debounce must keep 0% GPU at idle"
        );
        assert!(!app.needs_frame(false));

        // Simulate one-shot WM_TIMER firing.
        app.flush_dirty_note();
        app.sync_autosave_timer(&mut host);
        assert!(!app.editor.dirty);
        assert!(!host.autosave_timer_armed);
        let persisted = app.db.load_all().expect("load persisted notes");
        let saved = persisted
            .notes
            .iter()
            .find(|n| Some(n.id) == app.selected_note)
            .expect("saved note in SQLite");
        assert!(saved.doc.plain_text().contains('A'));
    }

    #[test]
    fn minimizing_releases_cpu_framebuffer_without_painting() {
        let mut app = test_app(true);
        let mut host = FakeWindowHost::default();
        app.frame_buf = vec![0xFF_112233; 256 * 256];
        app.damage = Damage::FULL;

        app.handle_event(&mut host, AppWindowEvent::Minimized);
        assert_eq!(app.frame_buf.capacity(), 0);
        assert_eq!(host.take_paints(), 0);
    }
    #[test]
    fn the_menu_bar_says_what_can_be_done_and_does_it() {
        use crate::app_menus::testing::{assert_sound, can, command, is_on};

        let mut app = test_app(true);
        let s = app.strings();
        app.selected_note = None;
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(!can(&menus, s.format_heading) && !can(&menus, s.action_delete));

        app.create_note(false);
        app.editor.insert_text("One line");
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(can(&menus, s.action_pin) && can(&menus, shell_core::ui_strings(app.lang()).undo));
        // Bold is for text that is selected.
        assert!(!can(&menus, s.format_bold));
        app.editor.select_all();
        assert!(can(&app.app_menus(), s.format_bold));

        let heading = command(&menus, s.format_heading);
        app.run_bar_action(app.menu_actions.get(heading).unwrap());
        assert!(is_on(&app.app_menus(), s.format_heading));
        let pin = command(&menus, s.action_pin);
        app.run_bar_action(app.menu_actions.get(pin).unwrap());
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(can(&menus, s.action_unpin));

        app.link_modal_open = true;
        assert!(!can(&app.app_menus(), s.new_note));
    }

    #[test]
    fn emojis_type_render_in_color_persist_and_settle_to_idle() {
        let has_chromatic_in_editor = |app: &mut NotesApp| -> bool {
            let (w, h) = (app.width as usize, app.height as usize);
            let mut pixels = vec![0xFF_000000u32; w * h];
            app.render_into(&mut pixels, ScreenRect::new(0, 0, w as i32, h as i32));
            let vp = app.layout.editor_viewport;
            let x0 = (vp.x.max(0.0) as usize).min(w);
            let y0 = (vp.y.max(0.0) as usize).min(h);
            let x1 = (vp.right().ceil().max(0.0) as usize).min(w);
            let y1 = (vp.bottom().ceil().max(0.0) as usize).min(h);
            let mut colored = 0usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    let px = pixels[y * w + x];
                    let r = ((px >> 16) & 0xFF) as i32;
                    let g = ((px >> 8) & 0xFF) as i32;
                    let b = (px & 0xFF) as i32;
                    // Distinct chromatic pixel (ignores neutral monochrome text/backgrounds).
                    if (r - g).abs().max((g - b).abs()).max((r - b).abs()) > 28 {
                        colored += 1;
                    }
                }
            }
            colored > 24
        };

        for (dark, width, height, scale) in [
            (false, 640u32, 360u32, 1.0f32),
            (true, 640u32, 360u32, 1.0f32),
            (false, 960u32, 540u32, 2.0f32),
        ] {
            let fonts = Win32FontSource.load_ui_fonts();
            let db = NotesDb::open_in_memory().expect("in-memory sqlite");
            let appearance = Appearance {
                interface: if dark {
                    shell_core::InterfaceTheme::Dark
                } else {
                    shell_core::InterfaceTheme::Light
                },
                ..Appearance::default()
            };
            let mut app = NotesApp::new_for_test(
                &fonts,
                appearance,
                dark,
                Language::PtBr,
                db,
                width,
                height,
                scale,
            );
            let mut host = FakeWindowHost::default();
            app.create_note(false);
            app.editor_focused = true;
            app.show_caret = false; // Exclude amber caret from chromatic pixel check.

            // Simulate Win32 WM_CHAR UTF-16 delivery (including surrogate pairs) via whole_character.
            let sample = "Notas 😀👍🏿❤️🧑‍💻🇧🇷";
            let mut half = 0u16;
            for unit in sample.encode_utf16() {
                if let Some(ch) = crate::app_kit::input::whole_character(&mut half, u32::from(unit))
                {
                    app.handle_event(&mut host, AppWindowEvent::Char(ch));
                }
            }
            assert_eq!(app.editor.doc.blocks[0].plain_text(), sample);
            assert!(
                has_chromatic_in_editor(&mut app),
                "expected color emoji pixels in editor (dark={dark}, scale={scale})"
            );

            // Persist and verify UTF-8 emoji round-trip in SQLite.
            app.flush_dirty_note();
            let persisted = app.db.load_all().expect("load persisted notes");
            let saved = persisted
                .notes
                .iter()
                .find(|n| Some(n.id) == app.selected_note)
                .expect("saved emoji note");
            assert_eq!(saved.doc.blocks[0].plain_text(), sample);

            // Backspace deletes the whole country flag and then the whole ZWJ emoji atomically.
            app.handle_key(vk::BACKSPACE, WinModifiers::default());
            assert_eq!(app.editor.doc.blocks[0].plain_text(), "Notas 😀👍🏿❤️🧑‍💻");
            app.handle_key(vk::BACKSPACE, WinModifiers::default());
            assert_eq!(app.editor.doc.blocks[0].plain_text(), "Notas 😀👍🏿❤️");

            // Settles cleanly to 0% GPU at idle.
            app.step_motion(Instant::now());
            assert!(!app.needs_frame(false), "notes must stay idle at 0% GPU after emoji edits");
        }
    }
}
