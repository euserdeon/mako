//! Quick Look for what is on the desktop: one window over everything with a picture, the pages
//! of a PDF, a text, or else what is known of the file. Space or Escape closes it, and the
//! arrows go through the items it was opened with, or through the pages.
//!
//! It runs in a process of its own, so a file that cannot be read takes nothing else with it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{SystemTime, UNIX_EPOCH};

use desktop_ui::scene::count_of_items;
use finder_core::{
    FileEntry, FileKind, FinderTheme, format_file_size, format_macos_date,
    unix_secs_to_local_datetime,
};
use finder_render::MacIconAtlas;
use finder_render::quick_look::{
    MAX_PREVIEW_TEXT_BYTES, PREVIEW_MAX_LINES, PREVIEW_READ_LIMIT, fit_bitmap_in_rect,
};
use mako_chrome::{ChromeHitTarget, WindowCapabilities};
use mako_ui::geom::inset_rect;
use mako_ui::sdf::segment;
use mako_ui::{Canvas, ClipRect, FontFace, RectF, TextEngine, ThemeTokens};
use shell_core::i18n::{desktop_strings, fill, finder_strings};
use shell_core::{Appearance, DockConfig, IconBitmap, ScreenRect, set_active_language};
use shell_ports::{FileIconPort, FilesystemPort, FontSourcePort, FsEntryRaw};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

use super::shell_open;
use crate::app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, WinCursor,
    windows_apps_use_dark_theme,
};
use crate::dpi::{pointer_monitor_metrics, system_ui_language};
use crate::finder_fonts::Win32FontSource;
use crate::finder_fs::{Win32FileIconProvider, Win32Filesystem, local_utc_offset_secs};
use crate::tracker::ComStaGuard;

const ARG: &str = "--quick-look";
/// The bar with the close button, the name and what opens the file.
const BAR: f32 = 44.0;
const PAD: f32 = 12.0;
const LINE: f32 = 17.0;

/// Opens the window for `paths`.
pub(super) fn show(paths: &[PathBuf]) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // SAFETY: Hands on the right to come to the front, which the key pressed gave.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let _ = std::process::Command::new(exe).arg(ARG).args(paths).spawn();
}

/// What there is to see of a file.
pub(super) enum Seen {
    Nothing,
    Picture(IconBitmap),
    Page {
        picture: IconBitmap,
        page: u32,
        pages: u32,
    },
    Text(Vec<String>),
    /// Its icon, and what is known of it.
    About {
        icon: Option<IconBitmap>,
        lines: Vec<String>,
    },
}

/// What the window shows now.
pub(super) struct View {
    pub(super) entry: FileEntry,
    pub(super) program: Option<String>,
    pub(super) seen: Seen,
    pub(super) scroll: f32,
    pub(super) hovered: Option<Button>,
}

impl View {
    pub(super) fn new(entry: FileEntry) -> Self {
        Self {
            entry,
            program: None,
            seen: Seen::Nothing,
            scroll: 0.0,
            hovered: None,
        }
    }

    fn open_label(&self) -> Option<String> {
        if self.entry.is_dir {
            return Some(finder_strings().open.to_string());
        }
        let program = self.program.as_ref()?;
        Some(fill(desktop_strings().open_with_program, &[program]))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Button {
    Close,
    Open,
}

/// Draws the window. All sizes are in pixels.
pub(super) struct Painter {
    text: TextEngine,
    atlas: MacIconAtlas,
    tokens: ThemeTokens,
    scale: f32,
}

impl Painter {
    pub(super) fn new(text: TextEngine, tokens: ThemeTokens, scale: f32) -> Self {
        Self {
            text,
            atlas: MacIconAtlas::new(),
            tokens,
            scale,
        }
    }

    fn close_rect(&self) -> RectF {
        let s = self.scale;
        RectF::new(PAD * s, (BAR * 0.5 - 13.0) * s, 26.0 * s, 26.0 * s)
    }

    /// The button that opens the file, as wide as what it says.
    fn open_rect(&mut self, view: &View, width: f32) -> Option<RectF> {
        let label = view.open_label()?;
        let s = self.scale;
        let wide = self.text.measure_width(&label, FontFace::Semibold, 12.5 * s) + 26.0 * s;
        let x = width - PAD * s - wide;
        Some(RectF::new(x, (BAR * 0.5 - 13.0) * s, wide, 26.0 * s))
    }

    pub(super) fn paint(&mut self, pixels: &mut [u32], size: (usize, usize), view: &View) {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mut canvas = Canvas::new(pixels, size.0, size.1);
        let paper = self.tokens.background | 0xFF00_0000;
        canvas.fill_rect(RectF::new(0.0, 0.0, w, h), paper);
        self.paint_bar(&mut canvas, view);
        let top = BAR * self.scale;
        self.paint_seen(&mut canvas, view, RectF::new(0.0, top, w, (h - top).max(1.0)));
        let line = RectF::new(0.0, top - 1.0, w, 1.0);
        canvas.fill_rect(line, self.tokens.separator);
    }

    fn paint_bar(&mut self, canvas: &mut Canvas<'_>, view: &View) {
        let (s, t, w) = (self.scale, self.tokens, canvas.width as f32);
        let button = |canvas: &mut Canvas<'_>, rect: RectF, which: Button| {
            let over = view.hovered == Some(which);
            // The plain `control` is white, as the window is in the light theme.
            let fill = if over { t.control_pressed } else { t.control_hover };
            canvas.fill_rounded_rect(rect, rect.height * 0.5, fill);
        };
        let close = self.close_rect();
        button(canvas, close, Button::Close);
        let (cx, cy, arm) = (close.center_x(), close.center_y(), 4.0 * s);
        canvas.fill_sdf(close, t.primary, |x, y| {
            let down = segment(x, y, cx - arm, cy - arm, cx + arm, cy + arm);
            let up = segment(x, y, cx - arm, cy + arm, cx + arm, cy - arm);
            down.min(up) - 0.85 * s
        });
        let open = self.open_rect(view, w);
        if let (Some(open), Some(label)) = (open, view.open_label()) {
            button(canvas, open, Button::Open);
            self.text
                .draw_text_centered(canvas, &label, open, FontFace::Semibold, 12.5 * s, t.primary);
        }
        let x = close.right() + 12.0 * s;
        let end = open.map_or(w, |open| open.x) - 12.0 * s;
        let room = RectF::new(x, 0.0, (end - x).max(1.0), BAR * s);
        let name = &view.entry.name;
        self.text
            .draw_text_in_rect(canvas, name, room, FontFace::Semibold, 13.5 * s, t.primary);
    }

    fn paint_seen(&mut self, canvas: &mut Canvas<'_>, view: &View, space: RectF) {
        let (s, t) = (self.scale, self.tokens);
        match &view.seen {
            Seen::Nothing => {}
            Seen::Picture(picture) => {
                canvas.blit_bitmap(picture, fit_bitmap_in_rect(picture, inset_rect(space, PAD * s)), 1.0);
            }
            Seen::Page {
                picture,
                page,
                pages,
            } => {
                let foot = 26.0 * s;
                let paper = RectF::new(space.x, space.y, space.width, space.height - foot);
                let sheet = fit_bitmap_in_rect(picture, inset_rect(paper, PAD * s));
                canvas.draw_rounded_shadow(sheet, 2.0 * s, 10.0 * s, 2.0 * s, 0x40_000000);
                canvas.fill_rect(sheet, 0xFF_FFFFFF);
                canvas.blit_bitmap(picture, sheet, 1.0);
                let says = fill(finder_strings().quicklook_page_of, &[&(page + 1), pages]);
                let under = RectF::new(space.x, space.bottom() - foot, space.width, foot);
                self.text.draw_text_centered(
                    canvas,
                    &says,
                    under,
                    FontFace::Regular,
                    12.0 * s,
                    t.secondary,
                );
            }
            Seen::Text(lines) => {
                canvas.fill_rect(space, t.card | 0xFF00_0000);
                let mut page = canvas.with_clip(ClipRect::from_rect_f(space));
                let line_h = (LINE * s).round();
                let wide = space.width - PAD * 3.0 * s;
                for (n, line) in lines.iter().enumerate() {
                    let y = space.y + PAD * s + n as f32 * line_h - view.scroll;
                    if y < space.bottom() && y + line_h > space.y {
                        let rect = RectF::new(PAD * 1.5 * s, y, wide, line_h);
                        self.text.draw_text_in_rect(
                            &mut page,
                            line,
                            rect,
                            FontFace::Mono,
                            12.5 * s,
                            t.primary,
                        );
                    }
                }
            }
            Seen::About { icon, lines } => {
                self.paint_about(canvas, view, icon.as_ref(), lines, space);
            }
        }
    }

    fn paint_about(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: &View,
        icon: Option<&IconBitmap>,
        lines: &[String],
        space: RectF,
    ) {
        let (s, t, entry) = (self.scale, self.tokens, &view.entry);
        let side = (space.height * 0.62).min(200.0 * s).round();
        let rect = RectF::new(
            (space.center_x() - side - 16.0 * s).max(PAD * s).round(),
            (space.center_y() - side * 0.5).round(),
            side,
            side,
        );
        if let Some(icon) = icon {
            canvas.blit_bitmap(icon, rect, 1.0);
        } else if entry.is_dir {
            let theme = FinderTheme::from_tokens(&t);
            let folder = self
                .atlas
                .folder_icon(entry.folder_glyph, side as u32, &theme);
            canvas.blit_bitmap(folder, rect, 1.0);
        } else {
            let file = self
                .atlas
                .file_icon(entry.kind, &entry.extension, side as u32);
            canvas.blit_bitmap(file, rect, 1.0);
        }
        let x = rect.right() + 24.0 * s;
        let line_h = 22.0 * s;
        let top = space.center_y() - (lines.len() + 1) as f32 * line_h * 0.5;
        let wide = (space.right() - x - PAD * s).max(1.0);
        let place = |n: usize| RectF::new(x, top + n as f32 * line_h, wide, line_h);
        let name = (&entry.name, FontFace::Semibold, 17.0 * s, t.primary);
        let rest = lines
            .iter()
            .map(|line| (line, FontFace::Regular, 13.0 * s, t.secondary));
        for (n, (line, face, size, ink)) in std::iter::once(name).chain(rest).enumerate() {
            self.text
                .draw_text_in_rect(canvas, line, place(n), face, size, ink);
        }
    }
}

fn unix_secs(at: Option<SystemTime>) -> i64 {
    at.and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs() as i64)
}

/// What a file is, from the disk.
fn entry_of(path: &Path) -> FileEntry {
    let meta = std::fs::metadata(path).ok();
    let is_dir = meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
    let extension = path
        .extension()
        .filter(|_| !is_dir)
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let raw = FsEntryRaw {
        name: path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        path: path.to_path_buf(),
        is_dir,
        is_hidden: false,
        is_system: false,
        is_symlink: false,
        size_bytes: meta.as_ref().map_or(0, std::fs::Metadata::len),
        modified_unix_secs: unix_secs(meta.as_ref().and_then(|meta| meta.modified().ok())),
        created_unix_secs: unix_secs(meta.as_ref().and_then(|meta| meta.created().ok())),
        extension,
    };
    FileEntry::from_raw(raw, Vec::new())
}

/// Reads what there is to see, no larger than `most` pixels.
fn look(entry: &FileEntry, page: u32, most: (u32, u32)) -> Seen {
    let files = Win32Filesystem;
    if FileKind::is_previewable_image(&entry.extension)
        && let Ok(picture) = files.load_image_preview(&entry.path, most.0, most.1)
    {
        return Seen::Picture(picture);
    }
    if FileKind::is_previewable_pdf(&entry.extension)
        && let Ok((picture, pages)) = files.load_pdf_page_preview(&entry.path, page, most.0, most.1)
    {
        return Seen::Page {
            picture,
            page: page.min(pages.saturating_sub(1)),
            pages,
        };
    }
    if !entry.is_dir
        && entry.kind.is_previewable_text(&entry.extension)
        && entry.size_bytes <= MAX_PREVIEW_TEXT_BYTES
        && let Ok((lines, _)) = files.load_text_preview(&entry.path, PREVIEW_READ_LIMIT, PREVIEW_MAX_LINES)
    {
        return Seen::Text(lines);
    }
    let size = if entry.is_dir {
        let list = files.list_dir(&entry.path, false);
        list.map_or_else(|_| String::new(), |list| count_of_items(list.len()))
    } else {
        format_file_size(entry.size_bytes, false)
    };
    let offset = local_utc_offset_secs();
    let now = unix_secs(Some(SystemTime::now()));
    let changed = format_macos_date(
        entry.modified_unix_secs,
        offset,
        unix_secs_to_local_datetime(now, offset),
    );
    // Programs have an icon of their own.
    let own = matches!(entry.extension.as_str(), "exe" | "lnk" | "ico" | "url");
    Seen::About {
        icon: own
            .then(|| Win32FileIconProvider::new().get_path_icon(&entry.path, 256))
            .flatten(),
        lines: [entry.kind_label.clone(), size, changed]
            .into_iter()
            .filter(|line| !line.is_empty())
            .collect(),
    }
}

/// What a worker found, for which turn.
struct Found(u64, Seen, Option<String>);

struct QuickLook {
    paths: Vec<PathBuf>,
    at: usize,
    view: View,
    painter: Painter,
    frame: Vec<u32>,
    size: (usize, usize),
    /// Cached Open button bounds so `chrome_hit_test` only excludes the button, not half the bar.
    open_rect: Option<RectF>,
    appearance: Appearance,
    /// Counts the looks, so that a late answer is not shown.
    turn: u64,
    found: Receiver<Found>,
    tell: Sender<Found>,
    wake: AppWakeHandle,
    pressed: Option<Button>,
    /// The largest picture worth reading.
    most: (u32, u32),
    /// Whether directories open in Mako Finder or Windows File Explorer.
    use_finder: bool,
}

impl QuickLook {
    /// Resolves only the default program on a worker (avoids re-decoding the initial preview).
    fn lookup_program(&mut self) {
        let turn = self.turn;
        let (tell, wake) = (self.tell.clone(), self.wake);
        let path = self.view.entry.path.clone();
        let _ = std::thread::Builder::new()
            .name("mako-quick-look-prog".into())
            .spawn(move || {
                let program = shell_open::programs(&path).into_iter().next();
                if tell.send(Found(turn, Seen::Nothing, program)).is_ok() {
                    wake.wake();
                }
            });
    }

    /// Reads the file on a worker, which wakes the window when it is done.
    fn look_at(&mut self, page: u32) {
        self.turn += 1;
        let (turn, most) = (self.turn, self.most);
        let (tell, wake) = (self.tell.clone(), self.wake);
        let entry = self.view.entry.clone();
        let _ = std::thread::Builder::new()
            .name("mako-quick-look".into())
            .spawn(move || {
                let _com = ComStaGuard::init();
                let seen = look(&entry, page, most);
                let program = shell_open::programs(&entry.path).into_iter().next();
                if tell.send(Found(turn, seen, program)).is_ok() {
                    wake.wake();
                }
            });
    }

    /// To another of the items it was opened with, around the ends.
    fn step(&mut self, by: isize) {
        let count = self.paths.len() as isize;
        if count > 1 {
            self.at = (self.at as isize + by).rem_euclid(count) as usize;
            self.view = View::new(entry_of(&self.paths[self.at]));
            self.look_at(0);
        }
    }

    fn button_at(&mut self, x: f32, y: f32) -> Option<Button> {
        if self.painter.close_rect().contains(x, y) {
            return Some(Button::Close);
        }
        let open = self.painter.open_rect(&self.view, self.size.0 as f32)?;
        open.contains(x, y).then_some(Button::Open)
    }

    fn open(&self) {
        let path = &self.view.entry.path;
        if self.view.entry.is_dir {
            shell_open::open_folder(path, self.use_finder);
        } else {
            shell_open::open(path);
        }
    }

    fn draw(&mut self, window: &mut MakoAppWindow) {
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        self.frame.resize(w * h, 0);
        self.open_rect = self.painter.open_rect(&self.view, w as f32);
        self.painter.paint(&mut self.frame, self.size, &self.view);
        let whole = [ScreenRect::new(0, 0, w as i32, h as i32)];
        let _ = window.present_rects(w as u32, h as u32, &self.frame, &whole);
    }

    fn scroll(&mut self, by: f32) {
        if let Seen::Text(lines) = &self.view.seen {
            let s = self.painter.scale;
            let all = lines.len() as f32 * (LINE * s).round() + PAD * 2.0 * s;
            let room = self.size.1 as f32 - BAR * s;
            self.view.scroll = (self.view.scroll + by).clamp(0.0, (all - room).max(0.0));
        }
    }

    /// Returns whether the window goes, and `None` for keys that mean nothing here.
    fn key(&mut self, vk: u16, ctrl: bool) -> Option<bool> {
        match vk {
            // Space, Escape and Ctrl+W.
            0x20 | 0x1B => return Some(true),
            0x57 if ctrl => return Some(true),
            0x0D => {
                self.open();
                return Some(true);
            }
            0x25 => self.step(-1),
            0x27 => self.step(1),
            // Up, down, and the same by pages.
            0x26 | 0x28 | 0x21 | 0x22 => {
                let on = matches!(vk, 0x28 | 0x22);
                if let Seen::Page { page, pages, .. } = &self.view.seen {
                    let next = if on { page + 1 } else { page.saturating_sub(1) };
                    if next != *page && next < *pages {
                        self.look_at(next);
                    }
                    return None;
                }
                let lines = if matches!(vk, 0x21 | 0x22) { 20.0 } else { 3.0 };
                let by = lines * LINE * self.painter.scale;
                self.scroll(if on { by } else { -by });
            }
            _ => return None,
        }
        Some(false)
    }
}

impl AppWindowHandler for QuickLook {
    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        if y < BAR * self.painter.scale
            && !self.painter.close_rect().contains(x, y)
            && !self.open_rect.is_some_and(|r| r.contains(x, y))
        {
            ChromeHitTarget::DragArea
        } else {
            ChromeHitTarget::Client
        }
    }

    fn cursor_shape(&self) -> WinCursor {
        WinCursor::Arrow
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        match event {
            AppWindowEvent::KeyDown { vk, mods } => match self.key(vk, mods.ctrl) {
                Some(true) => return window.request_close(),
                Some(false) => {}
                None => return,
            },
            AppWindowEvent::Wheel { delta_y, .. } => {
                let by = -delta_y * 3.0 * LINE * self.painter.scale;
                self.scroll(by);
            }
            AppWindowEvent::MouseMove { x, y, .. } => {
                let over = self.button_at(x, y);
                if over == self.view.hovered {
                    return;
                }
                self.view.hovered = over;
            }
            AppWindowEvent::MouseLeave => self.view.hovered = None,
            AppWindowEvent::MouseDown {
                x, y, button: 0, ..
            } => {
                self.pressed = self.button_at(x, y);
                return;
            }
            AppWindowEvent::MouseUp {
                x, y, button: 0, ..
            } => {
                let pressed = self.pressed.take();
                if pressed.is_some() && pressed == self.button_at(x, y) {
                    if pressed == Some(Button::Open) {
                        self.open();
                    }
                    window.request_close();
                }
                return;
            }
            AppWindowEvent::WorkerWake => {
                while let Ok(Found(turn, seen, program)) = self.found.try_recv() {
                    if turn == self.turn {
                        if !matches!(seen, Seen::Nothing) {
                            self.view.seen = seen;
                        }
                        self.view.program = program;
                    }
                }
            }
            AppWindowEvent::Resized {
                width,
                height,
                dpi_scale,
                ..
            } => {
                self.size = (width as usize, height as usize);
                self.painter.scale = dpi_scale;
            }
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.painter.tokens = ThemeTokens::from_appearance(&self.appearance, dark);
            }
            AppWindowEvent::CloseRequested => return window.request_close(),
            AppWindowEvent::PaintRequested => {}
            _ => return,
        }
        self.draw(window);
    }
}

/// The second process's whole life. Returns whether `args` were for it.
pub(super) fn run(args: &[OsString]) -> bool {
    if args.first().and_then(|arg| arg.to_str()) != Some(ARG) {
        return false;
    }
    let paths: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
    let Some(first) = paths.first() else {
        return true;
    };
    let appearance = std::fs::read_to_string(crate::settings::dock_config_path())
        .ok()
        .and_then(|text| DockConfig::from_json_str(&text).ok())
        .map_or_else(Appearance::default, |config| config.appearance());
    set_active_language(appearance.menu_bar.language.resolve(system_ui_language()));
    let os_dark = windows_apps_use_dark_theme();

    let monitor = pointer_monitor_metrics();
    let work = monitor.work_area;
    let most = (
        (work.width as f32 * 0.72) as u32,
        (work.height as f32 * 0.78) as u32,
    );
    let mut view = View::new(entry_of(first));
    {
        // The window is as large as what it shows, so that is read first.
        let _com = ComStaGuard::init();
        view.seen = look(&view.entry, 0, most);
    }
    let (w, h) = window_size(&view.seen, monitor.dpi_scale, most);
    let window = MakoAppWindow::create(&AppWindowConfig {
        class_name: "MakoQuickLook".into(),
        title: view.entry.name.clone(),
        initial_rect: ScreenRect::new(
            work.x + (work.width - w) / 2,
            work.y + (work.height - h) / 2,
            w,
            h,
        ),
        min_size: (320, 200),
        dark_mode: appearance.interface.dark(os_dark),
        enable_glass_backdrop: false,
        golden_gate_frame: false,
        accept_drops: false,
        auto_capture_on_lbutton: true,
        capabilities: WindowCapabilities {
            closable: true,
            minimizable: false,
            maximizable: false,
            resizable: true,
        },
    });
    let Ok(mut window) = window else {
        return true;
    };
    let (width, height, scale) = window.client_size_and_dpi();
    let mut fonts = Win32FontSource.load_ui_fonts();
    fonts.mono = Win32FontSource.load_mono_font();
    let tokens = ThemeTokens::from_appearance(&appearance, os_dark);
    let (tell, found) = channel();
    let mut app = QuickLook {
        at: 0,
        painter: Painter::new(TextEngine::from_system_fonts(&fonts), tokens, scale),
        frame: Vec::new(),
        size: (width as usize, height as usize),
        open_rect: None,
        appearance,
        turn: 0,
        found,
        tell,
        wake: window.wake_handle(),
        pressed: None,
        most,
        use_finder: appearance.defaults.finder_for_mako_folders,
        paths,
        view,
    };
    app.draw(&mut window);
    window.focus_and_restore();
    // Which program opens it is asked for once the window is there (without re-decoding).
    app.lookup_program();
    window.run_event_loop(&mut app);
    true
}

/// As large as what it shows, between two sizes.
fn window_size(seen: &Seen, scale: f32, most: (u32, u32)) -> (i32, i32) {
    let dip = |points: f32| (points * scale) as u32;
    let (pad, bar) = (dip(PAD * 2.0), dip(BAR));
    let (w, h) = match seen {
        Seen::Picture(picture) => (picture.width + pad, picture.height + pad + bar),
        Seen::Page { picture, .. } => (
            picture.width + pad,
            picture.height + pad + bar + dip(26.0),
        ),
        Seen::Text(_) => (dip(760.0), dip(620.0)),
        Seen::About { .. } | Seen::Nothing => (dip(620.0), dip(320.0)),
    };
    (
        w.clamp(dip(420.0), most.0.max(dip(420.0))) as i32,
        h.clamp(dip(260.0), most.1.max(dip(260.0))) as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_shown_whole_and_never_larger_than_it_is() {
        let room = RectF::new(0.0, 0.0, 400.0, 300.0);
        let small = fit_bitmap_in_rect(&IconBitmap::new(40, 20, vec![0; 800]), room);
        assert_eq!((small.width, small.height), (40.0, 20.0));
        let wide = fit_bitmap_in_rect(&IconBitmap::new(800, 100, vec![0; 80_000]), room);
        assert_eq!((wide.width, wide.height), (400.0, 50.0));
        assert_eq!(wide.center_y(), 150.0);
    }

    #[test]
    fn the_window_fits_what_it_shows_on_the_display() {
        let most = (1400, 800);
        let huge = Seen::Picture(IconBitmap::new(1400, 800, vec![0; 1400 * 800]));
        let (w, h) = window_size(&huge, 1.0, most);
        assert!(w <= 1400 && h <= 800);
        let tiny = Seen::Picture(IconBitmap::new(10, 10, vec![0; 100]));
        assert_eq!(window_size(&tiny, 1.0, most), (420, 260));
    }

    #[test]
    fn other_arguments_open_nothing() {
        assert!(!run(&[]));
        assert!(!run(&["--parent".into()]));
    }
}
