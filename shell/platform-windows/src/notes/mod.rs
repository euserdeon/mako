//! Mako Notes (`mako-notes.exe`): native macOS-Tahoe-inspired notes app hosted on `MakoAppWindow`.
//!
//! - `db.rs`: SQLite + FTS5 persistence (`%APPDATA%\MakoShell\notes.db`, WAL mode).
//! - `glyphs.rs`: Cupertino + custom SDF toolbar/sidebar icons.
//! - `layout.rs`: pixel-snapped 3-pane / compact 2-pane DIP geometry, hit list, and Tab order.
//! - `rich_view.rs`: multi-line word-wrapped rich block layout, hit-testing, and rendering.
//! - `scene.rs`: Golden Gate Light/Dark/2× Liquid Glass CPU `Canvas` renderer.
//! - `snapshots.rs`: offscreen PNG snapshot generator (`notes_snapshot -- --ignored`).

mod db;
mod format_popover;
mod glyphs;
mod layout;
mod overlays;
mod rich_view;
mod scene;
#[cfg(test)]
mod snapshots;

use std::cell::Cell;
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
    DateBucket, DocPos, DocSelection, EditorState, Folder, FolderId, LinkTarget, Note, NoteId,
    NotesPreferences, PageHistory, ParagraphKind, SearchQuery, SidebarSelection, SortBy,
    SortDirection, SystemView, doc_to_markdown, find_in_doc, find_note_link_trigger, group_notes,
    search_notes,
};
use shell_core::i18n::{Language, NotesStrings, fill, notes_strings_in, ui_strings};
use shell_core::{
    Appearance, DockConfig, DockTheme, MonitorMetrics, ScreenRect, set_active_language,
};
use shell_ipc::NotesMessage;
use shell_ports::{FontSourcePort, PortError, SystemFonts};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, RectF};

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
use crate::finder_window::{MenuCapture, start_menu_capture, wait_for_menu_capture};
use crate::glass_menu::{GlassBackdropContext, show_glass_menu};
use crate::settings::{default_dock_config_path, dock_config_path};
use crate::system_ui_language;

use self::db::{DB_FILE, NotesDb};
use self::format_popover::{FormatAction, FormatPopoverLayout};
use self::layout::{
    Hit, LIST_MAX_DIP, LIST_MIN_DIP, Layout, LayoutInput, SIDEBAR_MAX_DIP, SIDEBAR_MIN_DIP,
};
use self::overlays::LinkSuggestState;
use self::rich_view::{DocLayout, caret_rect, hit_test_pos, layout_doc, link_at};
use self::scene::{NotesView, Scene};

const DEFAULT_SIZE: (f32, f32) = (1180.0, 760.0);
const PRESENT_ATTEMPTS: u8 = 3;
const WHEEL_STEP: f32 = 64.0;
const AUTOSAVE_DELAY: Duration = Duration::from_millis(350);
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
            SidebarSelection::SmartFolder(_) | SidebarSelection::Tags(_) => None,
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

    let font_source = Win32FontSource;
    let mut fonts: SystemFonts = font_source.load_ui_fonts();
    fonts.bold = font_source.load_bold_font();
    fonts.italic = font_source.load_italic_font();
    fonts.bold_italic = font_source.load_bold_italic_font();
    fonts.mono = font_source.load_mono_font();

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
        app.menu_capture = window.ensure_dcomp_ctx().map(|ctx| start_menu_capture(&ctx));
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

#[derive(Clone, Debug)]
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
    lights: Lights,
    chrome_anim: ChromeAnimation,
    lights_tick: Option<Instant>,
    pub(super) folders: Vec<Folder>,
    pub(super) notes: Vec<Note>,
    next_note_id: NoteId,
    next_folder_id: FolderId,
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
            lights: Lights::default(),
            chrome_anim: ChromeAnimation::default(),
            lights_tick: None,
            folders: loaded.folders,
            notes: loaded.notes,
            next_note_id: loaded.next_note_id.max(1),
            next_folder_id: loaded.next_folder_id.max(1),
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
        let q = self.search.text().trim();
        let search_ids: Option<Vec<NoteId>> = if q.is_empty() {
            None
        } else {
            let matches = search_notes(
                &self.notes,
                &SearchQuery {
                    text: q.to_string(),
                    tags: self.active_tags.clone(),
                    quick_filters: Vec::new(),
                    include_deleted: is_deleted_view,
                },
            );
            Some(matches.into_iter().map(|m| m.note_id).collect())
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
                    SidebarSelection::SmartFolder(_) => {}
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

    fn sidebar_items(&self) -> Vec<(SidebarSelection, String, usize)> {
        let s = self.strings();
        let all_count = self.notes.iter().filter(|n| !n.is_deleted()).count();
        let quick_count = self
            .notes
            .iter()
            .filter(|n| !n.is_deleted() && n.is_quick_note)
            .count();
        let del_count = self.notes.iter().filter(|n| n.is_deleted()).count();

        let mut items = vec![
            (
                SidebarSelection::System(SystemView::AllNotes),
                s.sidebar_all_notes.to_string(),
                all_count,
            ),
            (
                SidebarSelection::System(SystemView::QuickNotes),
                s.sidebar_quick_notes.to_string(),
                quick_count,
            ),
            (
                SidebarSelection::System(SystemView::RecentlyDeleted),
                s.sidebar_recently_deleted.to_string(),
                del_count,
            ),
        ];
        for f in &self.folders {
            let count = self
                .notes
                .iter()
                .filter(|n| !n.is_deleted() && n.folder_id == Some(f.id))
                .count();
            items.push((SidebarSelection::Folder(f.id), f.name.clone(), count));
        }
        items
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
            SidebarSelection::SmartFolder(_) => s.sidebar_smart_folders.to_string(),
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
                Language::PtBr => format!("{:02}/{:02}/{:02}", d.day, d.month, d.year % 100),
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
            Language::PtBr => format!("{} de {month} de {} {:02}:{:02}", d.day, d.year, mins / 60, mins % 60),
            Language::EnUs => format!("{month} {}, {} · {:02}:{:02}", d.day, d.year, mins / 60, mins % 60),
        };
        let template = if self.show_created_timestamp {
            self.strings().created_at
        } else {
            self.strings().edited_at
        };
        fill(template, &[&date_str])
    }

    pub(super) fn rebuild_layout(&mut self) {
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
            sidebar_items: &sidebar_items,
            tags: &tags,
            active_sidebar: &self.active_sidebar,
            active_tags: &self.active_tags,
            list_sections: &sections,
            selected_note: self.selected_note,
            list_scroll: self.list_scroller.offset(),
            sidebar_scroll: self.sidebar_scroller.offset(),
        });

        self.list_scroller
            .set_bounds(self.layout.list_content_h, self.layout.list_viewport.height);
        self.sidebar_scroller
            .set_bounds(self.layout.sidebar_content_h, self.layout.sidebar_viewport.height);

        self.rebuild_doc_layout();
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
        } else {
            self.doc_layout = DocLayout::default();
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
            parent_id: None,
            name,
            sort_order: self.folders.len() as i32,
            created_at: now,
            sort_override: None,
        };
        let _ = self.db.save_folder(&folder);
        self.folders.push(folder);
        self.active_sidebar = SidebarSelection::Folder(id);
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn schedule_autosave(&mut self) {
        self.pending_save_at = Some(Instant::now() + AUTOSAVE_DELAY);
        if let Some(id) = self.selected_note
            && let Some(note) = self.notes.iter_mut().find(|n| n.id == id)
            && !note.locked
        {
            note.doc = self.editor.doc.clone();
            note.modified_at = unix_secs_now();
            note.sync_derived_metadata();
        }
        self.rebuild_layout();
        self.damage = Damage::FULL;
    }

    fn flush_dirty_note(&mut self) {
        self.pending_save_at = None;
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

    fn queue_more_menu(&mut self, anchor: RectF, placement: AnchorPlacement) {
        let s = self.strings();
        let mut entries = vec![
            menu_item(1, s.new_note, false, false),
            menu_item(2, s.sidebar_new_folder, false, false),
        ];
        let mut actions = vec![(1, MenuAction::NewNote), (2, MenuAction::NewFolder)];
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
            }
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
            || self
                .pending_save_at
                .is_some_and(|due| Instant::now() >= due)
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
        if s1 || s2 || s3 || sp || pop {
            self.last_motion_at = Some(now);
            self.rebuild_layout();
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
        if !self.damage.is_dirty() {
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

    fn drain_ipc(&mut self, window: &mut MakoAppWindow) {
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
        if mods.ctrl && key == VK_K && self.selected_note.is_some() {
            self.open_link_modal();
            return;
        }
        if key == vk::ESCAPE {
            if self.link_modal_open {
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
            match key {
                vk::TAB => {
                    let delta = if mods.shift { -1 } else { 1 };
                    if self.editor.indent_blocks(delta) {
                        self.schedule_autosave();
                    }
                }
                vk::ENTER => {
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
                    let pos = self.editor.selection.cursor;
                    let next = if pos.char_offset > 0 {
                        notes_core::DocPos::new(pos.block_idx, pos.char_offset - 1)
                    } else if pos.block_idx > 0 {
                        let prev = pos.block_idx - 1;
                        notes_core::DocPos::new(prev, self.editor.doc.blocks[prev].text_char_len())
                    } else {
                        pos
                    };
                    self.editor.selection = if mods.shift {
                        DocSelection {
                            anchor: self.editor.selection.anchor,
                            cursor: next,
                        }
                    } else {
                        DocSelection::collapsed(next)
                    };
                    self.damage = Damage::FULL;
                }
                vk::RIGHT => {
                    let pos = self.editor.selection.cursor;
                    let len = self.editor.doc.blocks[pos.block_idx].text_char_len();
                    let next = if pos.char_offset < len {
                        notes_core::DocPos::new(pos.block_idx, pos.char_offset + 1)
                    } else if pos.block_idx + 1 < self.editor.doc.blocks.len() {
                        notes_core::DocPos::new(pos.block_idx + 1, 0)
                    } else {
                        pos
                    };
                    self.editor.selection = if mods.shift {
                        DocSelection {
                            anchor: self.editor.selection.anchor,
                            cursor: next,
                        }
                    } else {
                        DocSelection::collapsed(next)
                    };
                    self.damage = Damage::FULL;
                }
                _ => {}
            }
        }
    }
}

impl AppWindowHandler for NotesApp {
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
                    self.paint(window);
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
                    self.paint(window);
                    return;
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
                self.sidebar_phys.set_hovered(None);
                self.damage = Damage::FULL;
            }
            AppWindowEvent::CaptureLost => {
                self.splitter_drag = None;
                self.text_dragging = false;
                self.pressed = None;
            }
            AppWindowEvent::MouseDown { x, y, button: 0, mods } => {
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
                                && let Some(target) =
                                    link_at(&self.doc_layout, x, y + self.editor_scroller.offset())
                            {
                                match target {
                                    LinkTarget::Url(url) => open_external_url(&url),
                                    LinkTarget::Note(nid) => self.select_note(Some(nid)),
                                }
                                return;
                            }
                            self.activate_hit(hit, x, y);
                            self.text_dragging = self.selected_note.is_some();
                            if self.text_dragging {
                                window.capture_pointer();
                            }
                        }
                        other => {
                            self.pressed = Some(other);
                            self.damage = Damage::FULL;
                        }
                    }
                }
            }
            AppWindowEvent::MouseDown { x, y, button: 1, .. } => {
                if let Some(Hit::NoteRow(id)) = self.layout.hit_test(x, y) {
                    self.select_note(Some(id));
                    self.queue_more_menu(RectF::new(x, y, 1.0, 1.0), AnchorPlacement::Cursor);
                }
            }
            AppWindowEvent::MouseDown { button: 3, .. } => self.go_history(false),
            AppWindowEvent::MouseDown { button: 4, .. } => self.go_history(true),
            AppWindowEvent::MouseUp { x, y, button: 0, .. } => {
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
                if self.link_modal_open {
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
                    let mut buf = [0u8; 4];
                    self.editor.insert_text(ch.encode_utf8(&mut buf));
                    self.schedule_autosave();
                    self.update_link_suggest();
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
            AppWindowEvent::PaintRequested => {
                self.damage = Damage::FULL;
            }
            AppWindowEvent::CloseRequested => {
                self.flush_dirty_note();
                self.closing = true;
                window.request_close();
            }
            _ => {}
        }

        let animating = self.needs_frame(false);
        window.set_animating(animating);
        if self.damage.is_dirty() {
            self.paint(window);
        }
    }

    fn take_deferred_modal(&mut self, window: &mut MakoAppWindow) -> Option<ModalTask> {
        if let Some(outcome) = self.completed_menu_action.take() {
            if let Some(action) = outcome {
                self.apply_menu_action(action);
            }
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
}
