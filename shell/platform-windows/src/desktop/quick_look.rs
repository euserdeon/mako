//! Quick Look for what is on the desktop: one window over everything with a picture, the pages
//! of a PDF, a syntax-highlighted text, or else what is known of the file. Space or Escape closes
//! it, and the arrows go through the items it was opened with, or through the pages.
//!
//! It runs in a process of its own, so a file that cannot be read takes nothing else with it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use desktop_ui::scene::count_of_items;
use finder_core::{
    FileEntry, FileKind, FinderTheme, format_file_size, format_macos_date,
    unix_secs_to_local_datetime,
};
use finder_render::MacIconAtlas;
use finder_render::quick_look::{
    MAX_PREVIEW_TEXT_BYTES, PREVIEW_LINE_HEIGHT_DIP, PREVIEW_MAX_LINES, PREVIEW_READ_LIMIT,
    draw_film_frame, draw_media_preview, draw_text_preview, text_preview_content_height,
};
use mako_chrome::{
    ChromeAction, ChromeAnimation, ChromeClipRect, ChromeHitTarget, ChromeLayout, ChromeRect,
    ChromeStyle, ChromeThemeMode, TrafficLightMetrics, TrafficLightPalette,
    TrafficLightRasterCache, TrafficLightSide, WindowCapabilities, WindowChromeState,
    render_traffic_lights_animated,
};
use mako_ui::icons::{ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use mako_ui::motion::SmoothScroller;
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use mako_ui::{Canvas, FontFace, RectF, TextEngine, ThemeTokens};
use shell_core::i18n::{desktop_strings, fill, finder_strings};
use shell_core::{
    Appearance, DockConfig, GlassProfile, IconBitmap, ScreenRect, set_active_language,
};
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
use crate::video_pictures::{Film, FilmPlayer, Shown};

const ARG: &str = "--quick-look";
/// The titlebar with standard traffic lights, the file name, and what opens the file.
const BAR: f32 = 44.0;
const PAD: f32 = 12.0;
const FOOT: f32 = 30.0;

const QUICK_LOOK_CAPABILITIES: WindowCapabilities = WindowCapabilities {
    closable: true,
    minimizable: false,
    maximizable: false,
    resizable: true,
};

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
    Picture {
        bitmap: IconBitmap,
        natural_width: u32,
        natural_height: u32,
    },
    Page {
        picture: IconBitmap,
        page: u32,
        pages: u32,
    },
    Text {
        lines: Vec<String>,
        truncated: bool,
    },
    /// Its icon, and what is known of it.
    About {
        icon: Option<IconBitmap>,
        lines: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Button {
    Open,
    PrevPage,
    NextPage,
}

/// What the window shows now.
pub(super) struct View {
    pub(super) entry: FileEntry,
    pub(super) program: Option<String>,
    pub(super) seen: Seen,
    /// The frame a film is at, shown in place of its still picture.
    frame: Option<IconBitmap>,
    pub(super) scroller: SmoothScroller,
    pub(super) hovered: Option<Button>,
    pub(super) pressed: Option<Button>,
}

impl View {
    pub(super) fn new(entry: FileEntry, reduced_motion: bool) -> Self {
        let mut scroller = SmoothScroller::new();
        scroller.set_reduced_motion(reduced_motion);
        Self {
            entry,
            program: None,
            seen: Seen::Nothing,
            frame: None,
            scroller,
            hovered: None,
            pressed: None,
        }
    }

    fn open_label(&self) -> Option<String> {
        if self.entry.is_dir {
            return Some(finder_strings().open.to_string());
        }
        let program = self.program.as_ref()?;
        Some(fill(desktop_strings().open_with_program, &[program]))
    }

    fn text_viewport(size: (usize, usize), scale: f32) -> RectF {
        let top = (BAR * scale).round();
        RectF::new(
            0.0,
            top,
            size.0 as f32,
            (size.1 as f32 - top).max(1.0),
        )
    }

    fn sync_scroll_bounds(&mut self, size: (usize, usize), scale: f32) {
        if let Seen::Text { lines, truncated } = &self.seen {
            let vp = Self::text_viewport(size, scale);
            let content_h = text_preview_content_height(lines.len(), *truncated, scale);
            self.scroller.set_bounds(content_h, vp.height);
        } else {
            self.scroller.set_bounds(0.0, 0.0);
        }
    }
}

pub(super) fn compute_chrome_layout(width: f32, height: f32, scale: f32) -> ChromeLayout {
    ChromeLayout::compute(
        width,
        height,
        scale,
        ChromeStyle::UnifiedTitlebar {
            height_dip: BAR,
            side: TrafficLightSide::Left,
            margin_x_dip: 14.0,
        },
        QUICK_LOOK_CAPABILITIES,
        false,
        TrafficLightMetrics::MACOS_STANDARD,
    )
}

/// Draws the window. All sizes are in pixels.
pub(super) struct Painter {
    text: TextEngine,
    atlas: MacIconAtlas,
    toolbar_icons: ToolbarIconAtlas,
    tl_cache: TrafficLightRasterCache,
    tokens: ThemeTokens,
    glass: GlassProfile,
    scale: f32,
}

impl Painter {
    pub(super) fn new(
        text: TextEngine,
        tokens: ThemeTokens,
        glass: GlassProfile,
        scale: f32,
    ) -> Self {
        Self {
            text,
            atlas: MacIconAtlas::new(),
            toolbar_icons: ToolbarIconAtlas::new(),
            tl_cache: TrafficLightRasterCache::new(),
            tokens,
            glass,
            scale,
        }
    }

    /// The button that opens the file, as wide as what it says.
    fn open_rect(&mut self, view: &View, width: f32) -> Option<RectF> {
        let label = view.open_label()?;
        let s = self.scale;
        let wide = self.text.measure_width(&label, FontFace::Semibold, (12.5 * s).round())
            + (26.0 * s).round();
        let h = (26.0 * s).round();
        let x = (width - PAD * s - wide).round();
        Some(RectF::new(x, ((BAR * s - h) * 0.5).round(), wide, h))
    }

    /// PDF pagination buttons `(prev, next)` centered around the page indicator in the footer.
    fn page_buttons(&self, view: &View, size: (usize, usize)) -> Option<(RectF, RectF)> {
        let Seen::Page { pages, .. } = view.seen else {
            return None;
        };
        if pages <= 1 {
            return None;
        }
        let s = self.scale;
        let (w, h) = (size.0 as f32, size.1 as f32);
        let foot = (FOOT * s).round();
        let btn_sz = (22.0 * s).round();
        let y = (h - foot + (foot - btn_sz) * 0.5).round();
        let half_gap = (62.0 * s).round();
        let cx = w * 0.5;
        let prev = RectF::new((cx - half_gap - btn_sz).round(), y, btn_sz, btn_sz);
        let next = RectF::new((cx + half_gap).round(), y, btn_sz, btn_sz);
        Some((prev, next))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(
        &mut self,
        pixels: &mut [u32],
        size: (usize, usize),
        view: &View,
        chrome_layout: &ChromeLayout,
        chrome_state: &WindowChromeState,
        chrome_anim: &ChromeAnimation,
    ) {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mut canvas = Canvas::new(pixels, size.0, size.1);
        let paper = self.tokens.background | 0xFF00_0000;
        canvas.fill_rect(RectF::new(0.0, 0.0, w, h), paper);
        self.paint_bar(&mut canvas, view, chrome_layout, chrome_state, chrome_anim);
        let top = (BAR * self.scale).round();
        self.paint_seen(
            &mut canvas,
            view,
            RectF::new(0.0, top, w, (h - top).max(1.0)),
            size,
        );
        let line = RectF::new(0.0, top - 1.0, w, 1.0);
        canvas.fill_rect(line, self.tokens.separator);
    }

    /// Where a picture fits, in a window of `size`.
    fn picture_room(&self, size: (usize, usize)) -> RectF {
        let (top, foot) = ((BAR * self.scale).round(), (FOOT * self.scale).round());
        RectF::new(0.0, top, size.0 as f32, (size.1 as f32 - top - foot).max(1.0))
    }

    /// Draws the picture alone, over the one before: the frame its film is at, or the still one.
    /// Returns where it is.
    fn paint_frame(&self, pixels: &mut [u32], size: (usize, usize), view: &View) -> Option<ScreenRect> {
        let Seen::Picture { bitmap: still, .. } = &view.seen else {
            return None;
        };
        let mut canvas = Canvas::new(pixels, size.0, size.1);
        let frame = view.frame.as_ref().unwrap_or(still);
        let at = draw_film_frame(&mut canvas, still, frame, self.picture_room(size), PAD * self.scale);
        Some(ScreenRect::new(at.x as i32, at.y as i32, at.width as i32, at.height as i32))
    }

    fn paint_bar(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: &View,
        chrome_layout: &ChromeLayout,
        chrome_state: &WindowChromeState,
        chrome_anim: &ChromeAnimation,
    ) {
        let (s, t, w) = (self.scale, self.tokens, canvas.width as f32);
        let anim_snap = chrome_anim.snapshot();
        let palette = TrafficLightPalette::for_mode(if t.dark {
            ChromeThemeMode::Dark
        } else {
            ChromeThemeMode::Light
        });
        render_traffic_lights_animated(
            canvas.pixels,
            canvas.width,
            canvas.height,
            ChromeClipRect {
                x0: 0,
                y0: 0,
                x1: canvas.width as i32,
                y1: (BAR * s).ceil() as i32,
            },
            &chrome_layout.traffic_lights,
            chrome_state,
            &anim_snap,
            &palette,
            &mut self.tl_cache,
        );

        let open = self.open_rect(view, w);
        if let (Some(open), Some(label)) = (open, view.open_label()) {
            let look = ButtonLook {
                hovered: view.hovered == Some(Button::Open),
                pressed: view.pressed == Some(Button::Open) && view.hovered == Some(Button::Open),
                focused: false,
                disabled: false,
            };
            draw_button(
                canvas,
                &mut self.text,
                open,
                &label,
                ButtonVariant::Secondary,
                look,
                self.glass,
                &t,
                s,
            );
        }

        let x = chrome_layout.traffic_lights.group_rect.right() + 14.0 * s;
        let end = open.map_or(w, |open| open.x) - 12.0 * s;
        let room = RectF::new(x, 0.0, (end - x).max(1.0), BAR * s);
        let name = &view.entry.name;
        self.text.draw_text_in_rect(
            canvas,
            name,
            room,
            FontFace::Semibold,
            (13.5 * s).round(),
            t.primary,
        );
    }

    fn paint_seen(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: &View,
        space: RectF,
        size: (usize, usize),
    ) {
        let (s, t) = (self.scale, self.tokens);
        match &view.seen {
            Seen::Nothing => {}
            Seen::Picture {
                bitmap: picture,
                natural_width,
                natural_height,
            } => {
                let foot = (FOOT * s).round();
                let frame = view.frame.as_ref().unwrap_or(picture);
                draw_film_frame(canvas, picture, frame, self.picture_room(size), PAD * s);
                let dims = format!("{natural_width} \u{d7} {natural_height}");
                let under = RectF::new(space.x, space.bottom() - foot, space.width, foot);
                self.text.draw_text_centered(
                    canvas,
                    &dims,
                    under,
                    FontFace::Regular,
                    (11.5 * s).round(),
                    t.secondary,
                );
            }
            Seen::Page {
                picture,
                page,
                pages,
            } => {
                let foot = (FOOT * s).round();
                let paper =
                    RectF::new(space.x, space.y, space.width, (space.height - foot).max(1.0));
                draw_media_preview(canvas, picture, paper, true, PAD * s, s);
                let says = fill(finder_strings().quicklook_page_of, &[&(page + 1), pages]);
                let under = RectF::new(space.x, space.bottom() - foot, space.width, foot);
                self.text.draw_text_centered(
                    canvas,
                    &says,
                    under,
                    FontFace::Regular,
                    (12.0 * s).round(),
                    t.secondary,
                );
                if let Some((prev_r, next_r)) = self.page_buttons(view, size) {
                    let glyph_px = (10.0 * s).round().max(8.0) as u32;
                    for (rect, btn, icon, disabled) in [
                        (prev_r, Button::PrevPage, ToolbarIconKind::Back, *page == 0),
                        (
                            next_r,
                            Button::NextPage,
                            ToolbarIconKind::Forward,
                            *page + 1 >= *pages,
                        ),
                    ] {
                        let look = ButtonLook {
                            hovered: view.hovered == Some(btn) && !disabled,
                            pressed: view.pressed == Some(btn)
                                && view.hovered == Some(btn)
                                && !disabled,
                            focused: false,
                            disabled,
                        };
                        draw_button(
                            canvas,
                            &mut self.text,
                            rect,
                            "",
                            ButtonVariant::Secondary,
                            look,
                            self.glass,
                            &t,
                            s,
                        );
                        let tint = if disabled {
                            mako_ui::color::with_alpha(t.secondary, 0.45)
                        } else {
                            t.primary
                        };
                        blit_toolbar_icon(
                            canvas,
                            &mut self.toolbar_icons,
                            icon,
                            glyph_px,
                            rect.center_x(),
                            rect.center_y(),
                            tint,
                        );
                    }
                }
            }
            Seen::Text { lines, truncated } => {
                canvas.fill_rect(space, t.card | 0xFF00_0000);
                draw_text_preview(
                    canvas,
                    &mut self.text,
                    space,
                    lines,
                    &view.entry.extension,
                    *truncated,
                    view.scroller.offset(),
                    view.scroller.scrollbar_alpha.max(0.45),
                    &t,
                    s,
                );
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
        let name = (&entry.name, FontFace::Semibold, (17.0 * s).round(), t.primary);
        let rest = lines
            .iter()
            .map(|line| (line, FontFace::Regular, (13.0 * s).round(), t.secondary));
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
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let extension = if is_dir {
        String::new()
    } else {
        path.extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let raw = FsEntryRaw {
        name,
        path: path.to_path_buf(),
        is_dir,
        is_hidden: false,
        is_system: false,
        is_symlink: false,
        size_bytes: if is_dir {
            0
        } else {
            meta.as_ref().map_or(0, std::fs::Metadata::len)
        },
        modified_unix_secs: unix_secs(meta.as_ref().and_then(|m| m.modified().ok())),
        created_unix_secs: unix_secs(meta.as_ref().and_then(|m| m.created().ok())),
        accessed_unix_secs: 0,
        extension,
    };
    FileEntry::from_raw(raw, Vec::new())
}

/// Reads what there is to see, no larger than `most` pixels.
fn look(entry: &FileEntry, page: u32, most: (u32, u32)) -> Seen {
    let files = Win32Filesystem;
    if FileKind::is_previewable_image(&entry.extension)
        && let Ok((bitmap, natural_width, natural_height)) =
            files.load_image_preview_with_size(&entry.path, most.0, most.1)
    {
        return Seen::Picture {
            bitmap,
            natural_width,
            natural_height,
        };
    }
    if FileKind::is_previewable_film(&entry.extension)
        && let Ok((bitmap, natural_width, natural_height)) = files.load_film_still(&entry.path, most.0, most.1)
    {
        return Seen::Picture {
            bitmap,
            natural_width,
            natural_height,
        };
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
        && let Ok((lines, truncated)) =
            files.load_text_preview(&entry.path, PREVIEW_READ_LIMIT, PREVIEW_MAX_LINES)
    {
        return Seen::Text { lines, truncated };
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
    chrome_layout: ChromeLayout,
    chrome_state: WindowChromeState,
    chrome_anim: ChromeAnimation,
    frame: Vec<u32>,
    size: (usize, usize),
    /// Cached Open button bounds so `chrome_hit_test` only excludes the button, not half the bar.
    open_rect: Option<RectF>,
    appearance: Appearance,
    system_reduce_motion: bool,
    last_tick: Instant,
    /// Counts the looks, so that a late answer is not shown.
    turn: u64,
    found: Receiver<Found>,
    tell: Sender<Found>,
    wake: AppWakeHandle,
    player: FilmPlayer,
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
            self.view = View::new(
                entry_of(&self.paths[self.at]),
                self.appearance.reduce_motion || self.system_reduce_motion,
            );
            self.look_at(0);
        }
    }

    fn button_at(&mut self, x: f32, y: f32) -> Option<Button> {
        if let Some(open) = self.painter.open_rect(&self.view, self.size.0 as f32)
            && open.contains(x, y)
        {
            return Some(Button::Open);
        }
        if let Some((prev, next)) = self.painter.page_buttons(&self.view, self.size)
            && let Seen::Page { page, pages, .. } = self.view.seen
        {
            if page > 0 && prev.contains(x, y) {
                return Some(Button::PrevPage);
            }
            if page + 1 < pages && next.contains(x, y) {
                return Some(Button::NextPage);
            }
        }
        None
    }

    fn open(&self) {
        let path = &self.view.entry.path;
        if self.view.entry.is_dir {
            shell_open::open_folder(path, self.use_finder);
        } else {
            shell_open::open(path);
        }
    }

    fn is_animating(&self) -> bool {
        self.view.scroller.is_animating() || self.chrome_anim.is_animating()
    }

    fn sync_animation(&mut self, window: &mut MakoAppWindow) {
        let active = self.is_animating();
        if active {
            self.last_tick = Instant::now();
        }
        window.set_animating(active);
    }

    /// A film plays for as long as its window is the one in front.
    fn follow_film(&mut self) {
        let plays = self.chrome_state.focused
            && !self.appearance.reduce_motion
            && !self.system_reduce_motion
            && matches!(self.view.seen, Seen::Picture { .. })
            && FileKind::is_previewable_film(&self.view.entry.extension);
        if !plays {
            self.view.frame = None;
        }
        self.player.show(plays.then(|| Film { path: self.view.entry.path.clone(), most: self.most }));
    }

    fn draw(&mut self, window: &mut MakoAppWindow) {
        self.follow_film();
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        self.view.sync_scroll_bounds(self.size, self.painter.scale);
        self.frame.resize(w * h, 0);
        self.open_rect = self.painter.open_rect(&self.view, w as f32);
        self.painter.paint(
            &mut self.frame,
            self.size,
            &self.view,
            &self.chrome_layout,
            &self.chrome_state,
            &self.chrome_anim,
        );
        let whole = [ScreenRect::new(0, 0, w as i32, h as i32)];
        let _ = window.present_rects(w as u32, h as u32, &self.frame, &whole);
        self.sync_animation(window);
    }

    /// Draws the picture alone: all else is as it was drawn last.
    fn draw_frame(&mut self, window: &mut MakoAppWindow) {
        let (w, h) = self.size;
        if self.frame.len() != w * h {
            return self.draw(window);
        }
        if let Some(part) = self.painter.paint_frame(&mut self.frame, self.size, &self.view) {
            let _ = window.present_rects(w as u32, h as u32, &self.frame, &[part]);
        }
    }

    fn scroll(&mut self, by: f32) {
        if matches!(self.view.seen, Seen::Text { .. }) {
            self.view.sync_scroll_bounds(self.size, self.painter.scale);
            self.view.scroller.scroll_by(by);
        }
    }

    fn turn_page(&mut self, forward: bool) {
        if let Seen::Page { page, pages, .. } = self.view.seen {
            let next = if forward {
                page + 1
            } else {
                page.saturating_sub(1)
            };
            if next != page && next < pages {
                self.look_at(next);
            }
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
            // Up, down, PageUp, PageDown.
            0x26 | 0x28 | 0x21 | 0x22 => {
                let on = matches!(vk, 0x28 | 0x22);
                if matches!(self.view.seen, Seen::Page { .. }) {
                    self.turn_page(on);
                    return None;
                }
                let lines = if matches!(vk, 0x21 | 0x22) { 20.0 } else { 3.0 };
                let by = lines * PREVIEW_LINE_HEIGHT_DIP * self.painter.scale;
                self.scroll(if on { by } else { -by });
            }
            _ => return None,
        }
        Some(false)
    }
}

impl AppWindowHandler for QuickLook {
    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        let mut exclusions = Vec::with_capacity(1);
        if let Some(open) = self.open_rect {
            exclusions.push(ChromeRect::new(open.x, open.y, open.width, open.height));
        }
        self.chrome_layout.hit_test(x, y, &exclusions, &[])
    }

    fn cursor_shape(&self) -> WinCursor {
        WinCursor::Arrow
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        match event {
            AppWindowEvent::KeyDown { vk, mods } => match self.key(vk, mods.ctrl) {
                Some(true) => return window.request_close(),
                Some(false) => {
                    window.set_title(&self.view.entry.name);
                }
                None => return,
            },
            AppWindowEvent::Wheel { delta_y, .. } => {
                let by = -delta_y * 3.0 * PREVIEW_LINE_HEIGHT_DIP * self.painter.scale;
                self.scroll(by);
            }
            AppWindowEvent::MouseMove { x, y, .. } => {
                let tl_changed = self
                    .chrome_state
                    .on_pointer_move(&self.chrome_layout.traffic_lights, x, y);
                if tl_changed {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                let over = self.button_at(x, y);
                if !tl_changed && over == self.view.hovered {
                    return;
                }
                self.view.hovered = over;
            }
            AppWindowEvent::MouseLeave => {
                if self.chrome_state.on_pointer_leave() {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                self.view.hovered = None;
            }
            AppWindowEvent::MouseDown {
                x, y, button: 0, ..
            } => {
                if self
                    .chrome_state
                    .on_pointer_down(&self.chrome_layout.traffic_lights, x, y)
                {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                    self.draw(window);
                    return;
                }
                self.view.pressed = self.button_at(x, y);
                if self.view.pressed.is_some() {
                    self.draw(window);
                }
                return;
            }
            AppWindowEvent::MouseUp {
                x, y, button: 0, ..
            } => {
                let chrome_upd = self
                    .chrome_state
                    .on_pointer_up(&self.chrome_layout.traffic_lights, x, y);
                if chrome_upd.dirty {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                if chrome_upd.action == Some(ChromeAction::Close) {
                    return window.request_close();
                }
                let pressed = self.view.pressed.take();
                if pressed.is_some() && pressed == self.button_at(x, y) {
                    match pressed {
                        Some(Button::Open) => {
                            self.open();
                            return window.request_close();
                        }
                        Some(Button::PrevPage) => self.turn_page(false),
                        Some(Button::NextPage) => self.turn_page(true),
                        None => {}
                    }
                }
            }
            AppWindowEvent::FocusChanged(focused) => {
                if self.chrome_state.on_focus_changed(focused) {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                } else {
                    return;
                }
            }
            AppWindowEvent::AnimationTick => {
                let now = Instant::now();
                let dt = now.duration_since(self.last_tick).as_secs_f32().clamp(0.001, 0.05);
                self.last_tick = now;
                let moved = self.view.scroller.step(dt) | self.chrome_anim.step(dt);
                if !moved {
                    window.set_animating(false);
                    return;
                }
            }
            AppWindowEvent::WorkerWake => {
                if let Some(shown) = self.player.take() {
                    self.view.frame = match shown {
                        Shown::Picture(frame) => Some(frame),
                        Shown::Over => None,
                    };
                    self.draw_frame(window);
                }
                let mut found_something = false;
                while let Ok(Found(turn, seen, program)) = self.found.try_recv() {
                    found_something = true;
                    if turn == self.turn {
                        if !matches!(seen, Seen::Nothing) {
                            self.view.seen = seen;
                            self.view.scroller.jump_to(0.0);
                            self.view.sync_scroll_bounds(self.size, self.painter.scale);
                        }
                        self.view.program = program;
                    }
                }
                if !found_something {
                    return;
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
                self.chrome_layout = compute_chrome_layout(width as f32, height as f32, dpi_scale);
                self.view.sync_scroll_bounds(self.size, dpi_scale);
            }
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.painter.tokens = ThemeTokens::from_appearance(&self.appearance, dark);
                window.set_dark_mode(self.appearance.interface.dark(dark));
            }
            AppWindowEvent::SystemMotionChanged(reduced) => {
                self.system_reduce_motion = reduced;
                let effective = self.appearance.reduce_motion || reduced;
                self.view.scroller.set_reduced_motion(effective);
                self.chrome_anim.set_reduced_motion(effective);
            }
            AppWindowEvent::CaptureLost => {
                let had_press = self.view.pressed.take().is_some();
                let had_chrome = self.chrome_state.on_pointer_leave();
                if had_chrome {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                if !had_press && !had_chrome {
                    return;
                }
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
    let system_reduce_motion = crate::app_kit::input::system_prefers_reduced_motion();
    let effective_reduced = appearance.reduce_motion || system_reduce_motion;
    let mut view = View::new(entry_of(first), effective_reduced);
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
        golden_gate_frame: true,
        accept_drops: false,
        auto_capture_on_lbutton: true,
        capabilities: QUICK_LOOK_CAPABILITIES,
    });
    let Ok(mut window) = window else {
        return true;
    };
    let (width, height, scale) = window.client_size_and_dpi();
    let fonts = Win32FontSource.load_ui_fonts();
    let tokens = ThemeTokens::from_appearance(&appearance, os_dark);
    let (tell, found) = channel();
    let chrome_layout = compute_chrome_layout(width as f32, height as f32, scale);
    let chrome_state = WindowChromeState::new(QUICK_LOOK_CAPABILITIES);
    let mut chrome_anim = ChromeAnimation::from_state(&chrome_state);
    chrome_anim.set_reduced_motion(effective_reduced);
    view.sync_scroll_bounds((width as usize, height as usize), scale);
    let mut app = QuickLook {
        at: 0,
        painter: Painter::new(
            TextEngine::from_system_fonts(&fonts),
            tokens,
            appearance.glass,
            scale,
        ),
        chrome_layout,
        chrome_state,
        chrome_anim,
        frame: Vec::new(),
        size: (width as usize, height as usize),
        open_rect: None,
        appearance,
        system_reduce_motion,
        last_tick: Instant::now(),
        turn: 0,
        found,
        tell,
        wake: window.wake_handle(),
        player: FilmPlayer::new({
            let wake = window.wake_handle();
            move || wake.wake()
        }),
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
    let (pad, bar, foot) = (dip(PAD * 2.0), dip(BAR), dip(FOOT));
    let (w, h) = match seen {
        Seen::Picture {
            bitmap: picture, ..
        }
        | Seen::Page { picture, .. } => {
            (picture.width + pad, picture.height + pad + bar + foot)
        }
        Seen::Text { .. } => (dip(760.0), dip(620.0)),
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
    use finder_render::quick_look::fit_bitmap_in_rect;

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
        let huge = Seen::Picture {
            bitmap: IconBitmap::new(1400, 800, vec![0; 1400 * 800]),
            natural_width: 1400,
            natural_height: 800,
        };
        let (w, h) = window_size(&huge, 1.0, most);
        assert!(w <= 1400 && h <= 800);
        let tiny = Seen::Picture {
            bitmap: IconBitmap::new(10, 10, vec![0; 100]),
            natural_width: 10,
            natural_height: 10,
        };
        assert_eq!(window_size(&tiny, 1.0, most), (420, 260));
    }

    #[test]
    fn a_film_shows_the_frame_it_is_at_and_then_its_still_picture_again() {
        let picture = |colour: u32| IconBitmap::new(200, 100, vec![colour; 200 * 100]);
        let mut view = View::new(entry_of(Path::new("demo.mp4")), false);
        view.seen = Seen::Picture { bitmap: picture(0xFF_2040C0), natural_width: 200, natural_height: 100 };
        let mut painter =
            Painter::new(TextEngine::default(), ThemeTokens::new(false), GlassProfile::default(), 1.0);
        let size = (420, 260);
        let layout = compute_chrome_layout(420.0, 260.0, 1.0);
        let state = WindowChromeState::new(QUICK_LOOK_CAPABILITIES);
        let anim = ChromeAnimation::from_state(&state);
        for (frame, shown) in [(None, 0xFF_2040C0), (Some(picture(0xFF_E08020)), 0xFF_E08020), (None, 0xFF_2040C0)] {
            view.frame = frame;
            let mut pixels = vec![0; size.0 * size.1];
            painter.paint(&mut pixels, size, &view, &layout, &state, &anim);
            assert_eq!(pixels[137 * size.0 + 210], shown);

            // Drawn by itself over the last one, it looks the same.
            let mut window = pixels.clone();
            let mut other = View::new(entry_of(Path::new("demo.mp4")), false);
            other.seen = Seen::Picture { bitmap: picture(0xFF_10A050), natural_width: 200, natural_height: 100 };
            painter.paint(&mut window, size, &other, &layout, &state, &anim);
            assert!(window != pixels);
            assert_eq!(painter.paint_frame(&mut window, size, &view), Some(ScreenRect::new(110, 87, 200, 100)));
            assert!(window == pixels);
        }
    }

    #[test]
    fn chrome_hit_test_exposes_resize_borders_traffic_light_and_full_titlebar_drag() {
        let layout = compute_chrome_layout(600.0, 400.0, 1.0);
        let open = ChromeRect::new(510.0, 9.0, 78.0, 26.0);
        // Right edge is resizable.
        assert!(matches!(
            layout.hit_test(598.0, 200.0, &[open], &[]),
            ChromeHitTarget::Resize(_)
        ));
        // Right side of the titlebar outside the Open button still drags the window.
        assert_eq!(
            layout.hit_test(450.0, 20.0, &[open], &[]),
            ChromeHitTarget::DragArea
        );
        // Open button itself stays interactive client area.
        assert_eq!(
            layout.hit_test(540.0, 20.0, &[open], &[]),
            ChromeHitTarget::Client
        );
    }

    #[test]
    fn text_preview_scrolls_smoothly_and_settles_to_zero_idle() {
        let mut view = View::new(entry_of(Path::new("demo.rs")), false);
        view.seen = Seen::Text {
            lines: (0..200).map(|i| format!("let line_{i} = {i};")).collect(),
            truncated: false,
        };
        view.sync_scroll_bounds((600, 400), 1.0);
        assert!(view.scroller.max_offset > 0.0);
        assert!(!view.scroller.is_animating());

        view.scroller.scroll_by(PREVIEW_LINE_HEIGHT_DIP * 6.0);
        assert!(view.scroller.is_animating());
        for _ in 0..360 {
            view.scroller.step(1.0 / 120.0);
        }
        assert!(!view.scroller.is_animating(), "scroller must settle to 0% idle");
        assert!(view.scroller.offset() > 50.0);
    }

    #[test]
    fn other_arguments_open_nothing() {
        assert!(!run(&[]));
        assert!(!run(&["--parent".into()]));
    }
}
