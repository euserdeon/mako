//! *Get Info*: a window with what is known of a file, a folder, a disk or several of them, and
//! what can be changed right there: its tags, whether it is locked or hidden, what opens it.
//!
//! It runs in a process of its own, as Quick Look does, so it stays when the Finder is closed and a
//! file that cannot be read takes nothing else with it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use finder_core::{
    FileEntry, FileKind, FinderTheme, TagColor, TagStore, format_macos_date,
    unix_secs_to_local_datetime,
};
use finder_render::MacIconAtlas;
use mako_chrome::{
    ChromeAction, ChromeAnimation, ChromeClipRect, ChromeHitTarget, ChromeLayout, ChromeStyle,
    ChromeThemeMode, TrafficLightMetrics, TrafficLightPalette, TrafficLightRasterCache,
    TrafficLightSide, WindowCapabilities, WindowChromeState, render_traffic_lights_animated,
};
use mako_ui::color::with_alpha;
use mako_ui::motion::SmoothScroller;
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use mako_ui::widgets::card::draw_divider;
use mako_ui::widgets::scrollbar::overlay_scrollbar_thumb;
use mako_ui::{Canvas, ClipRect, FontFace, RectF, TextEngine, ThemeTokens};
use shell_core::i18n::format::format_bytes_compact;
use shell_core::i18n::{Language, active_language, desktop_strings, fill, finder_strings};
use shell_core::{
    Appearance, DockConfig, DockTheme, IconBitmap, ScreenRect, set_active_language,
};
use shell_ports::{DriveVolume, FileIconPort, FilesystemPort, FontSourcePort, FsEntryRaw};
use shell_ui::{GlassMenuEntry, GlassMenuIcon};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
    FILE_FLAGS_AND_ATTRIBUTES, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::PCWSTR;

use crate::app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, ModalTask,
    WinCursor, windows_apps_use_dark_theme,
};
use crate::desktop::shell_open;
use crate::dpi::{monitor_metrics_near, system_ui_language};
use crate::finder_fonts::Win32FontSource;
use crate::finder_fs::{Win32FileIconProvider, Win32Filesystem, local_utc_offset_secs};
use crate::finder_window::{MenuCapture, start_menu_capture, wait_for_menu_capture};
use crate::glass_menu::{AnchorPlacement, GlassBackdropContext, show_glass_menu};
use crate::tracker::ComStaGuard;

const ARG: &str = "--get-info";
/// Before the place of the window it is asked for in.
const NEAR: &str = "--near=";
/// The most windows one press opens; more items than that are told of together.
const MOST_WINDOWS: usize = 8;

const WIDTH: f32 = 324.0;
const BAR: f32 = 40.0;
const PAD: f32 = 16.0;
const LINE: f32 = 18.0;
const TITLE_H: f32 = 28.0;
const LABEL_W: f32 = 104.0;
const PICTURE_H: f32 = 170.0;

const CAPABILITIES: WindowCapabilities = WindowCapabilities {
    closable: true,
    minimizable: true,
    maximizable: false,
    resizable: true,
};

/// Opens a window for each of `paths`, or one for all where they are many or `together`.
pub fn show(paths: &[PathBuf], together: bool, asked_in: Option<ScreenRect>) {
    let here = std::env::current_exe().ok();
    let finder = crate::default_apps::sibling_mako_exe("mako-finder.exe").or(here);
    let Some(finder) = finder.filter(|_| !paths.is_empty()) else {
        return;
    };
    // SAFETY: Hands on the right to come to the front, which the key pressed gave.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let each = if together || paths.len() > MOST_WINDOWS { paths.len() } else { 1 };
    let near = asked_in.map(|rect| format!("{NEAR}{},{},{},{}", rect.x, rect.y, rect.width, rect.height));
    for some in paths.chunks(each) {
        let _ = std::process::Command::new(&finder).arg(ARG).args(&near).args(some).spawn();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Tags,
    General,
    More,
    OpenWith,
    Preview,
}

/// What a press or a key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deed {
    Fold(Section),
    Tag(TagColor),
    Lock,
    Hide,
    Programs,
    ChangeAll,
    Windows,
}

#[derive(Debug, Clone, PartialEq)]
enum What {
    Head,
    Title(Section, &'static str),
    Tags,
    Fact(&'static str, Vec<String>),
    Check(Deed, &'static str, bool),
    Button(Deed, String),
    Note(Vec<String>),
    Picture,
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    what: What,
    rect: RectF,
}

/// What is read on the side, as it comes.
enum Found {
    Icon(IconBitmap),
    Programs(Vec<String>),
    Picture(IconBitmap, Option<(u32, u32)>),
    Pages(u32),
    /// The bytes and the files so far, and whether that is all.
    Size(u64, u64, bool),
}

/// All that the window knows.
struct Info {
    entries: Vec<FileEntry>,
    disk: Option<DriveVolume>,
    locked: bool,
    hidden: bool,
    tags: Vec<TagColor>,
    icon: Option<IconBitmap>,
    picture: Option<IconBitmap>,
    natural: Option<(u32, u32)>,
    pages: Option<u32>,
    programs: Vec<String>,
    size: Option<(u64, u64, bool)>,
    folded: Vec<Section>,
    /// What could not be changed, and why.
    trouble: Option<String>,
}

impl Info {
    fn new(entries: Vec<FileEntry>, disk: Option<DriveVolume>) -> Self {
        let files_only = entries.iter().all(|entry| !entry.is_dir);
        let bytes = entries.iter().map(|entry| entry.size_bytes).sum();
        Self {
            size: (files_only && disk.is_none()).then_some((bytes, entries.len() as u64, true)),
            entries,
            disk,
            locked: false,
            hidden: false,
            tags: Vec::new(),
            icon: None,
            picture: None,
            natural: None,
            pages: None,
            programs: Vec::new(),
            folded: Vec::new(),
            trouble: None,
        }
    }

    /// The one thing the window is about, when it is about one.
    fn only(&self) -> Option<&FileEntry> {
        if let [entry] = self.entries.as_slice() { Some(entry) } else { None }
    }

    fn name(&self) -> String {
        match (&self.disk, self.only()) {
            (Some(disk), _) => disk.display_name.clone(),
            (None, Some(entry)) => entry.name.clone(),
            (None, None) => items(self.entries.len() as u64),
        }
    }

    fn title(&self) -> String {
        fill(finder_strings().info_of, &[&self.name()])
    }

    /// Size as it is read: in short, and to the byte.
    fn size_text(&self) -> String {
        let t = finder_strings();
        let Some((bytes, files, done)) = self.size else {
            return t.info_measuring.to_string();
        };
        let mut text = fill(t.info_bytes, &[&format_bytes_compact(bytes), &grouped(bytes)]);
        if self.entries.iter().any(|entry| entry.is_dir) {
            text = format!("{text}, {}", items(files));
        }
        if done { text } else { format!("{text}\u{2026}") }
    }

    fn facts(&self) -> Vec<(&'static str, String)> {
        let t = finder_strings();
        if let Some(disk) = &self.disk {
            let used = disk.total_bytes.saturating_sub(disk.free_bytes);
            return vec![
                (t.kind, self.only().map(|entry| entry.kind_label.clone()).unwrap_or_default()),
                (t.disk_format, disk.format.clone()),
                (t.capacity, format_bytes_compact(disk.total_bytes)),
                (t.disk_available, format_bytes_compact(disk.free_bytes)),
                (t.disk_used, fill(t.info_bytes, &[&format_bytes_compact(used), &grouped(used)])),
            ];
        }
        let Some(entry) = self.only() else {
            let mut kinds: Vec<&str> =
                self.entries.iter().map(|entry| entry.kind_label.as_str()).collect();
            kinds.sort_unstable();
            kinds.dedup();
            return vec![(t.kind, kinds.join(", ")), (t.size, self.size_text())];
        };
        let home = entry.path.parent().map(|folder| folder.to_string_lossy().into_owned());
        vec![
            (t.kind, entry.kind_label.clone()),
            (t.size, self.size_text()),
            (t.preview_where, home.unwrap_or_default()),
            (t.created, date(entry.created_unix_secs)),
            (t.modified, date(entry.modified_unix_secs)),
        ]
    }

    fn more(&self) -> Vec<(&'static str, String)> {
        let t = finder_strings();
        let size = self.natural.map(|(w, h)| fill(desktop_strings().picture_size, &[&w, &h]));
        let opened = self.only().map(|entry| date(entry.accessed_unix_secs));
        vec![
            (t.preview_dimensions, size.unwrap_or_default()),
            (t.info_pages, self.pages.map(|pages| pages.to_string()).unwrap_or_default()),
            (t.info_opened, opened.unwrap_or_default()),
        ]
    }

    /// The rows from the top, `width` pixels wide, and how tall they are in all.
    fn rows(&self, text: &mut TextEngine, width: f32, s: f32) -> (Vec<Row>, f32) {
        let t = finder_strings();
        let (mut rows, mut y) = (Vec::new(), 0.0f32);
        let mut add = |what: What, height: f32| {
            let height = (height * s).round();
            rows.push(Row { what, rect: RectF::new(0.0, y, width, height) });
            y += height;
        };
        let room = width - (PAD * 2.0 + LABEL_W + 8.0) * s;
        let px = (12.0 * s).round();
        let mut tall = |label, value: &str| {
            let lines = wrap(text, value, room, px);
            let height = LINE * lines.len().max(1) as f32 + 3.0;
            (What::Fact(label, lines), height)
        };
        let known = |facts: Vec<(&'static str, String)>| facts.into_iter().filter(|(_, value)| !value.is_empty());
        let open = |section| !self.folded.contains(&section);

        add(What::Head, 74.0);
        if self.disk.is_none() && self.only().is_some() {
            add(What::Title(Section::Tags, t.preview_tags_label), TITLE_H);
            if open(Section::Tags) {
                add(What::Tags, 34.0);
            }
        }
        add(What::Title(Section::General, t.info_general), TITLE_H);
        if open(Section::General) {
            for (label, value) in known(self.facts()) {
                let (what, height) = tall(label, &value);
                add(what, height);
            }
            if self.disk.is_none() && self.only().is_some() {
                if self.only().is_some_and(|entry| !entry.is_dir) {
                    add(What::Check(Deed::Lock, t.info_locked, self.locked), 24.0);
                }
                add(What::Check(Deed::Hide, t.info_hidden, self.hidden), 28.0);
            }
            if let Some(trouble) = &self.trouble {
                let lines = wrap(text, trouble, width - PAD * 2.0 * s, px);
                let height = LINE * lines.len() as f32 + 6.0;
                add(What::Note(lines), height);
            }
        }
        let more: Vec<_> = known(self.more()).collect();
        if !more.is_empty() && self.disk.is_none() {
            add(What::Title(Section::More, t.info_more), TITLE_H);
            if open(Section::More) {
                for (label, value) in more {
                    add(What::Fact(label, vec![value]), LINE + 3.0);
                }
            }
        }
        if let (Some(usual), None) = (self.programs.first(), &self.disk) {
            add(What::Title(Section::OpenWith, desktop_strings().open_with), TITLE_H);
            if open(Section::OpenWith) {
                add(What::Button(Deed::Programs, usual.clone()), 34.0);
                add(What::Button(Deed::ChangeAll, t.info_change_all.to_string()), 34.0);
            }
        }
        if self.picture.is_some() {
            add(What::Title(Section::Preview, t.info_preview), TITLE_H);
            if open(Section::Preview) {
                add(What::Picture, PICTURE_H);
            }
        }
        if self.only().is_some() {
            add(What::Button(Deed::Windows, t.info_windows.to_string()), 42.0);
        }
        (rows, y + (8.0 * s).round())
    }
}

/// Where `deed` is in its row, for the pointer and to draw it.
fn button_rect(row: &Row, label_w: f32, s: f32) -> RectF {
    let height = (24.0 * s).round();
    let wide = (label_w + 28.0 * s).round().min(row.rect.width - PAD * 2.0 * s);
    let y = (row.rect.y + (row.rect.height - height) * 0.5).round();
    RectF::new((PAD * s).round(), y, wide, height)
}

fn tag_rect(row: RectF, n: usize, s: f32) -> RectF {
    let side = (26.0 * s).round();
    RectF::new((PAD - 5.0) * s + n as f32 * side, row.center_y() - side * 0.5, side, side)
}

fn items(count: u64) -> String {
    let t = finder_strings();
    if count == 1 { t.one_item.to_string() } else { fill(t.items, &[&count]) }
}

/// `number` with its thousands apart, as the active language writes it.
fn grouped(number: u64) -> String {
    let mark = match active_language() {
        Language::EnUs => ',',
        Language::FrFr => '\u{A0}',
        _ => '.',
    };
    let digits = number.to_string();
    let mut text = String::new();
    for (n, digit) in digits.chars().enumerate() {
        if n > 0 && (digits.len() - n).is_multiple_of(3) {
            text.push(mark);
        }
        text.push(digit);
    }
    text
}

fn unix_secs(at: Option<SystemTime>) -> i64 {
    at.and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |since| since.as_secs() as i64)
}

/// Empty when it is not known.
fn date(at: i64) -> String {
    if at <= 0 {
        return String::new();
    }
    let offset = local_utc_offset_secs();
    let now = unix_secs_to_local_datetime(unix_secs(Some(SystemTime::now())), offset);
    format_macos_date(at, offset, now)
}

/// `value` in lines no wider than `room`, broken at spaces and after a `\`, or in a word too long.
fn wrap(text: &mut TextEngine, value: &str, room: f32, px: f32) -> Vec<String> {
    let mut lines = vec![String::new()];
    for piece in value.split_inclusive([' ', '\\', '/']) {
        let line = lines.last_mut().expect("there is always a line");
        if text.measure_width(&format!("{line}{}", piece.trim_end()), FontFace::Regular, px) <= room {
            line.push_str(piece);
            continue;
        }
        if !line.is_empty() {
            lines.push(String::new());
        }
        for letter in piece.chars() {
            let line = lines.last_mut().expect("there is always a line");
            line.push(letter);
            if letter != ' ' && text.measure_width(line, FontFace::Regular, px) > room {
                line.pop();
                lines.push(letter.to_string());
            }
        }
    }
    lines.iter_mut().for_each(|line| line.truncate(line.trim_end().len()));
    lines
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Whether `path` is locked and whether it is hidden.
fn flags(path: &Path) -> (bool, bool) {
    let path = wide(path);
    // SAFETY: `path` ends in a zero and outlives the call.
    let bits = unsafe { GetFileAttributesW(PCWSTR(path.as_ptr())) };
    let has = |flag: FILE_FLAGS_AND_ATTRIBUTES| bits != INVALID_FILE_ATTRIBUTES && bits & flag.0 != 0;
    (has(FILE_ATTRIBUTE_READONLY), has(FILE_ATTRIBUTE_HIDDEN))
}

/// Turns `flag` of `path` on or off, and leaves the others as they are.
fn set_flag(path: &Path, flag: FILE_FLAGS_AND_ATTRIBUTES, on: bool) -> bool {
    let path = wide(path);
    // SAFETY: `path` ends in a zero and outlives both calls.
    unsafe {
        let bits = GetFileAttributesW(PCWSTR(path.as_ptr()));
        if bits == INVALID_FILE_ATTRIBUTES {
            return false;
        }
        let bits = if on { bits | flag.0 } else { bits & !flag.0 };
        let bits = if bits == 0 { FILE_ATTRIBUTE_NORMAL.0 } else { bits };
        SetFileAttributesW(PCWSTR(path.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(bits)).is_ok()
    }
}

fn entry_of(path: &Path) -> FileEntry {
    let meta = std::fs::metadata(path).ok();
    let is_dir = meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
    let at = |time: fn(&std::fs::Metadata) -> std::io::Result<SystemTime>| {
        unix_secs(meta.as_ref().and_then(|meta| time(meta).ok()))
    };
    let extension = path.extension().filter(|_| !is_dir);
    let raw = FsEntryRaw {
        name: path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
        path: path.to_path_buf(),
        is_dir,
        is_hidden: false,
        is_system: false,
        is_symlink: false,
        size_bytes: meta.as_ref().filter(|_| !is_dir).map_or(0, std::fs::Metadata::len),
        modified_unix_secs: at(std::fs::Metadata::modified),
        created_unix_secs: at(std::fs::Metadata::created),
        accessed_unix_secs: at(std::fs::Metadata::accessed),
        extension: extension.map(|ext| ext.to_string_lossy().to_ascii_lowercase()).unwrap_or_default(),
    };
    FileEntry::from_raw(raw, Vec::new())
}

/// Adds up all that is in `roots`, however deep, and tells of it a few times a second. Links are
/// not followed.
fn measure(roots: &[PathBuf], mut tell: impl FnMut(u64, u64, bool) -> bool) {
    let (mut bytes, mut files, mut told) = (0u64, 0u64, Instant::now());
    let mut folders = Vec::new();
    for root in roots {
        match std::fs::symlink_metadata(root) {
            Ok(meta) if meta.is_dir() => folders.push(root.clone()),
            Ok(meta) => (bytes, files) = (bytes + meta.len(), files + 1),
            Err(_) => {}
        }
    }
    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(meta) = item.metadata() else { continue };
            files += 1;
            if meta.is_dir() {
                folders.push(item.path());
            } else {
                bytes += meta.len();
            }
        }
        if told.elapsed() >= Duration::from_millis(200) {
            told = Instant::now();
            if !tell(bytes, files, false) {
                return;
            }
        }
    }
    tell(bytes, files, true);
}

/// Reads on the side what takes time, and wakes the window with each part.
fn look(entries: &[FileEntry], is_disk: bool, most: u32, tell: &Sender<Found>, wake: AppWakeHandle) {
    let say = {
        let tell = tell.clone();
        move |found| {
            let heard = tell.send(found).is_ok();
            wake.wake();
            heard
        }
    };
    if entries.iter().any(|entry| entry.is_dir) && !is_disk {
        let (say, roots) = (say.clone(), entries.iter().map(|entry| entry.path.clone()).collect::<Vec<_>>());
        let _ = std::thread::Builder::new().name("mako-info-size".into()).spawn(move || {
            measure(&roots, |bytes, files, done| say(Found::Size(bytes, files, done)));
        });
    }
    let [entry] = entries else { return };
    let entry = entry.clone();
    let _ = std::thread::Builder::new().name("mako-info".into()).spawn(move || {
        let _com = ComStaGuard::init();
        // Programs have an icon of their own.
        if matches!(entry.extension.as_str(), "exe" | "lnk" | "ico" | "url")
            && let Some(icon) = Win32FileIconProvider::new().get_path_icon(&entry.path, 128)
        {
            say(Found::Icon(icon));
        }
        if !entry.is_dir {
            say(Found::Programs(shell_open::programs(&entry.path)));
        }
        let files = Win32Filesystem;
        if FileKind::is_previewable_image(&entry.extension)
            && let Ok((picture, w, h)) = files.load_image_preview_with_size(&entry.path, most, most)
        {
            say(Found::Picture(picture, Some((w, h))));
        } else if FileKind::is_previewable_film(&entry.extension)
            && let Ok((picture, w, h)) = files.load_film_still(&entry.path, most, most)
        {
            say(Found::Picture(picture, Some((w, h))));
        } else if FileKind::is_previewable_pdf(&entry.extension)
            && let Ok((picture, pages)) = files.load_pdf_page_preview(&entry.path, 0, most, most)
        {
            say(Found::Picture(picture, None));
            say(Found::Pages(pages));
        }
    });
}

/// Draws the window. All sizes are in pixels.
struct Painter {
    text: TextEngine,
    atlas: MacIconAtlas,
    lights: TrafficLightRasterCache,
    tokens: ThemeTokens,
    appearance: Appearance,
    scale: f32,
}

/// What the pointer and the keyboard are on.
#[derive(Debug, Clone, Copy, Default)]
struct Marks {
    hovered: Option<Deed>,
    pressed: Option<Deed>,
    focused: Option<Deed>,
}

impl Painter {
    /// Each thing that can be pressed, and where, in the window.
    fn deeds(&mut self, rows: &[Row], offset: f32) -> Vec<(Deed, RectF)> {
        let s = self.scale;
        let mut deeds = Vec::new();
        for row in rows {
            match &row.what {
                What::Title(section, _) => deeds.push((Deed::Fold(*section), row.rect)),
                What::Tags => deeds.extend(
                    TagColor::ALL.iter().enumerate().map(|(n, &tag)| (Deed::Tag(tag), tag_rect(row.rect, n, s))),
                ),
                What::Check(deed, ..) => deeds.push((*deed, row.rect)),
                What::Button(deed, label) => {
                    let wide = self.text.measure_width(label, FontFace::Semibold, (12.0 * s).round());
                    deeds.push((*deed, button_rect(row, wide, s)));
                }
                _ => {}
            }
        }
        let down = (BAR * s).round() - offset;
        deeds.iter_mut().for_each(|(_, rect)| rect.y += down);
        deeds
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        pixels: &mut [u32],
        size: (usize, usize),
        info: &Info,
        rows: &[Row],
        (offset, height, bar_alpha): (f32, f32, f32),
        marks: Marks,
        chrome: (&ChromeLayout, &WindowChromeState, &ChromeAnimation),
    ) {
        let (s, t) = (self.scale, self.tokens);
        let (w, h) = (size.0 as f32, size.1 as f32);
        let top = (BAR * s).round();
        let deeds = self.deeds(rows, offset);
        let mut whole = Canvas::new(pixels, size.0, size.1);
        whole.fill_rect(RectF::new(0.0, 0.0, w, h), t.background | 0xFF00_0000);
        {
            let mut canvas = whole.with_clip(ClipRect::from_rect_f(RectF::new(0.0, top, w, h - top)));
            for row in rows {
                let rect = RectF { y: row.rect.y + top - offset, ..row.rect };
                if canvas.is_visible(rect) {
                    self.paint_row(&mut canvas, info, &row.what, rect, &deeds, marks);
                }
            }
            let view = RectF::new(0.0, top, w, h - top);
            if let Some(thumb) = overlay_scrollbar_thumb(view, offset, height - view.height, false, s) {
                canvas.fill_rounded_rect(thumb, thumb.width * 0.5, with_alpha(t.secondary, bar_alpha));
            }
        }
        let title = RectF::new(70.0 * s, 0.0, (w - 140.0 * s).max(1.0), top);
        let px = (13.0 * s).round();
        self.text.draw_text_centered(&mut whole, &info.title(), title, FontFace::Semibold, px, t.primary);
        let (layout, state, motion) = chrome;
        let mode = if t.dark { ChromeThemeMode::Dark } else { ChromeThemeMode::Light };
        render_traffic_lights_animated(
            whole.pixels,
            size.0,
            size.1,
            ChromeClipRect { x0: 0, y0: 0, x1: size.0 as i32, y1: top as i32 },
            &layout.traffic_lights,
            state,
            &motion.snapshot(),
            &TrafficLightPalette::for_mode(mode),
            &mut self.lights,
        );
    }

    fn paint_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        info: &Info,
        what: &What,
        rect: RectF,
        deeds: &[(Deed, RectF)],
        marks: Marks,
    ) {
        let (s, t) = (self.scale, self.tokens);
        let (pad, px) = ((PAD * s).round(), (12.0 * s).round());
        let place = |deed: Deed| deeds.iter().find(|(one, _)| *one == deed).map(|&(_, rect)| rect);
        let look = |deed: Deed| ButtonLook {
            hovered: marks.hovered == Some(deed),
            pressed: marks.pressed == Some(deed) && marks.hovered == Some(deed),
            focused: marks.focused == Some(deed),
            disabled: false,
        };
        match what {
            What::Head => {
                let side = (44.0 * s).round();
                let icon = RectF::new(pad, (rect.y + 12.0 * s).round(), side, side);
                self.paint_icon(canvas, info, icon);
                let x = icon.right() + 12.0 * s;
                let line = |n: f32| RectF::new(x, rect.y + (13.0 + 21.0 * n) * s, rect.right() - x - pad, 20.0 * s);
                let name = (14.0 * s).round();
                self.text.draw_text_in_rect(canvas, &info.name(), line(0.0), FontFace::Semibold, name, t.primary);
                let under = info.only().filter(|_| info.disk.is_none()).map(|entry| date(entry.modified_unix_secs));
                let under = under.filter(|date| !date.is_empty());
                let under = under.map_or_else(
                    || {
                        let whole = info.disk.as_ref().map(|disk| disk.total_bytes);
                        let bytes = whole.or(info.size.map(|(bytes, ..)| bytes));
                        bytes.map(format_bytes_compact).unwrap_or_default()
                    },
                    |date| fill(finder_strings().modified_on, &[&date]),
                );
                self.text.draw_text_in_rect(canvas, &under, line(1.0), FontFace::Regular, px, t.secondary);
            }
            What::Title(section, title) => {
                draw_divider(canvas, pad, rect.y, rect.width - pad * 2.0, &t, s);
                let deed = Deed::Fold(*section);
                let ink = if marks.hovered == Some(deed) { t.primary } else { t.secondary };
                let (cx, cy, r) = (pad + 4.0 * s, rect.center_y().round(), 3.2 * s);
                let folded = info.folded.contains(section);
                let around = RectF::new(cx - r * 2.0, cy - r * 2.0, r * 4.0, r * 4.0);
                // A chevron: down when what it has shows, to the side when it does not.
                canvas.fill_sdf(around, ink, |x, y| {
                    let (x, y) = if folded { (y - cy, x - cx) } else { (x - cx, y - cy) };
                    (x.abs() + y - r * 0.5).abs() * std::f32::consts::FRAC_1_SQRT_2 - 0.75 * s
                        + (x.abs() - r).max(0.0)
                });
                let words = RectF::new(pad + 14.0 * s, rect.y, rect.width - pad * 2.0 - 14.0 * s, rect.height);
                self.text.draw_text_in_rect(canvas, title, words, FontFace::Semibold, px, t.primary);
                self.ring(canvas, marks, deed, rect);
            }
            What::Tags => {
                for tag in TagColor::ALL {
                    let Some(at) = place(Deed::Tag(tag)) else { continue };
                    let grown = if marks.hovered == Some(Deed::Tag(tag)) { 7.5 } else { 6.5 };
                    canvas.fill_circle(at.center_x(), at.center_y(), grown * s, tag.argb());
                    if info.tags.contains(&tag) {
                        canvas.fill_circle(at.center_x(), at.center_y(), 2.6 * s, 0xFFFF_FFFF);
                    }
                    self.ring(canvas, marks, Deed::Tag(tag), at);
                }
            }
            What::Fact(label, lines) => {
                let line = |n: usize| rect.y + LINE * s * n as f32;
                let name = RectF::new(pad, line(0), LABEL_W * s, LINE * s);
                self.text.draw_text_right(canvas, label, name, FontFace::Regular, px, t.secondary);
                let x = pad + (LABEL_W + 8.0) * s;
                for (n, value) in lines.iter().enumerate() {
                    let room = RectF::new(x, line(n), rect.right() - x - pad + 2.0 * s, LINE * s);
                    self.text.draw_text_in_rect(canvas, value, room, FontFace::Regular, px, t.primary);
                }
            }
            What::Check(deed, label, on) => {
                let side = (14.0 * s).round();
                let x = pad + (LABEL_W + 8.0) * s;
                let tick = RectF::new(x.round(), (rect.center_y() - side * 0.5).round(), side, side);
                let (radius, look) = (4.0 * s, look(*deed));
                let fill = if *on { t.blue } else { t.card };
                canvas.fill_rounded_rect(tick, radius, if look.pressed { with_alpha(fill, 0.7) } else { fill });
                if *on {
                    let (cx, cy) = (tick.center_x(), tick.center_y());
                    canvas.fill_sdf(tick, 0xFFFF_FFFF, |x, y| {
                        let (x, y) = ((x - cx) / s, (y - cy) / s);
                        let to = |a: (f32, f32), b: (f32, f32)| {
                            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                            let at = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                            (x - a.0 - at * dx).hypot(y - a.1 - at * dy)
                        };
                        (to((-3.2, 0.2), (-1.0, 2.6)).min(to((-1.0, 2.6), (3.2, -2.8))) - 0.85) * s
                    });
                } else {
                    canvas.stroke_rounded_rect_specular(tick, radius, t.separator, t.separator);
                }
                let words = RectF::new(tick.right() + 7.0 * s, rect.y, rect.right() - tick.right() - 7.0 * s, rect.height);
                self.text.draw_text_in_rect(canvas, label, words, FontFace::Regular, px, t.primary);
                self.ring(canvas, marks, *deed, tick);
            }
            What::Button(deed, label) => {
                if let Some(at) = place(*deed) {
                    let (secondary, glass) = (ButtonVariant::Secondary, self.appearance.glass);
                    draw_button(canvas, &mut self.text, at, label, secondary, look(*deed), glass, &t, s);
                }
            }
            What::Note(lines) => {
                for (n, line) in lines.iter().enumerate() {
                    let room = RectF::new(pad, rect.y + LINE * s * n as f32, rect.width - pad, LINE * s);
                    self.text.draw_text_in_rect(canvas, line, room, FontFace::Regular, px, TagColor::Red.argb());
                }
            }
            What::Picture => {
                if let Some(picture) = &info.picture {
                    let room = RectF::new(pad, rect.y + 4.0 * s, rect.width - pad * 2.0, rect.height - 12.0 * s);
                    let at = finder_render::quick_look::fit_bitmap_in_rect(picture, room);
                    canvas.blit_bitmap_rounded(picture, at, 6.0 * s, 1.0);
                }
            }
        }
    }

    fn ring(&self, canvas: &mut Canvas<'_>, marks: Marks, deed: Deed, rect: RectF) {
        if marks.focused == Some(deed) {
            canvas.focus_ring(rect, 5.0 * self.scale, self.tokens.blue, self.scale);
        }
    }

    /// The icon of what the window is about, or those of the first few, one over the other.
    fn paint_icon(&mut self, canvas: &mut Canvas<'_>, info: &Info, rect: RectF) {
        if let Some(icon) = &info.icon {
            return canvas.blit_bitmap(icon, rect, 1.0);
        }
        let few = &info.entries[..info.entries.len().min(3)];
        let step = if few.len() > 1 { (5.0 * self.scale).round() } else { 0.0 };
        let side = rect.width - step * (few.len() as f32 - 1.0);
        for (n, entry) in few.iter().enumerate().rev() {
            let at = RectF::new(rect.x + step * n as f32, rect.y + step * n as f32, side, side);
            let bitmap = if entry.is_dir && info.disk.is_none() {
                let theme = FinderTheme::from_tokens(&self.tokens);
                self.atlas.folder_icon(entry.folder_glyph, side as u32, &theme)
            } else {
                self.atlas.file_icon(entry.kind, &entry.extension, side as u32)
            };
            canvas.blit_bitmap(bitmap, at, 1.0);
        }
    }
}

struct InfoWindow {
    info: Info,
    rows: Vec<Row>,
    height: f32,
    painter: Painter,
    scroller: SmoothScroller,
    marks: Marks,
    chrome_layout: ChromeLayout,
    chrome_state: WindowChromeState,
    chrome_anim: ChromeAnimation,
    frame: Vec<u32>,
    size: (usize, usize),
    system_reduce_motion: bool,
    os_dark: bool,
    last_tick: Instant,
    found: Receiver<Found>,
    tags_path: PathBuf,
    /// Where the menu of the programs hangs from, once it was asked for.
    menu_at: Option<RectF>,
    menu_capture: Option<MenuCapture>,
    chosen: Rc<std::cell::Cell<Option<u32>>>,
}

/// The Marbles of a small window whose bar is `bar` tall.
pub(crate) fn chrome_layout(
    size: (usize, usize),
    scale: f32,
    bar: f32,
    capabilities: WindowCapabilities,
) -> ChromeLayout {
    let style = ChromeStyle::UnifiedTitlebar {
        height_dip: bar,
        side: TrafficLightSide::Left,
        margin_x_dip: 14.0,
    };
    let metrics = TrafficLightMetrics::MACOS_STANDARD;
    ChromeLayout::compute(size.0 as f32, size.1 as f32, scale, style, capabilities, false, metrics)
}

impl InfoWindow {
    /// Lays the rows out again, after anything they say has changed.
    fn lay_out(&mut self) {
        let (width, scale) = (self.size.0 as f32, self.painter.scale);
        (self.rows, self.height) = self.info.rows(&mut self.painter.text, width, scale);
        self.scroller.set_bounds(self.height, self.view_height());
        let deeds = self.painter.deeds(&self.rows, 0.0);
        self.marks.focused = self.marks.focused.filter(|deed| deeds.iter().any(|(one, _)| one == deed));
    }

    fn view_height(&self) -> f32 {
        (self.size.1 as f32 - (BAR * self.painter.scale).round()).max(1.0)
    }

    fn deed_at(&mut self, x: f32, y: f32) -> Option<Deed> {
        if y < BAR * self.painter.scale {
            return None;
        }
        let deeds = self.painter.deeds(&self.rows, self.scroller.offset());
        deeds.into_iter().find(|(_, rect)| rect.contains(x, y)).map(|(deed, _)| deed)
    }

    fn draw(&mut self, window: &mut MakoAppWindow) {
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        self.frame.resize(w * h, 0);
        let scroll = (self.scroller.offset(), self.height, self.scroller.scrollbar_alpha * 0.6);
        let chrome = (&self.chrome_layout, &self.chrome_state, &self.chrome_anim);
        self.painter.paint(&mut self.frame, self.size, &self.info, &self.rows, scroll, self.marks, chrome);
        let whole = [ScreenRect::new(0, 0, w as i32, h as i32)];
        let _ = window.present_rects(w as u32, h as u32, &self.frame, &whole);
        let moves = self.scroller.is_animating() || self.chrome_anim.is_animating();
        if moves {
            self.last_tick = Instant::now();
        }
        window.set_animating(moves);
    }

    fn act(&mut self, deed: Deed) {
        let Some(path) = self.info.only().map(|entry| entry.path.clone()) else {
            if let Deed::Fold(section) = deed {
                self.fold(section);
            }
            return;
        };
        match deed {
            Deed::Fold(section) => self.fold(section),
            Deed::Tag(tag) => {
                let mut store = TagStore::load_or_default(&self.tags_path);
                store.toggle_tag(&path, tag);
                if store.save(&self.tags_path).is_ok() {
                    self.info.tags = store.tags_for(&path);
                    crate::desktop::files::tell_finder();
                }
            }
            Deed::Lock => self.set(&path, FILE_ATTRIBUTE_READONLY, !self.info.locked),
            Deed::Hide => self.set(&path, FILE_ATTRIBUTE_HIDDEN, !self.info.hidden),
            Deed::Programs => {
                let deeds = self.painter.deeds(&self.rows, self.scroller.offset());
                self.menu_at = deeds.into_iter().find(|(one, _)| *one == deed).map(|(_, rect)| rect);
            }
            Deed::ChangeAll => shell_open::open_with_other(&path),
            Deed::Windows => shell_open::show_properties(&path),
        }
        self.lay_out();
    }

    fn fold(&mut self, section: Section) {
        let folded = &mut self.info.folded;
        match folded.iter().position(|one| *one == section) {
            Some(at) => drop(folded.remove(at)),
            None => folded.push(section),
        }
        self.lay_out();
    }

    /// Then shows what is so by now, which is what Windows let be changed.
    fn set(&mut self, path: &Path, flag: FILE_FLAGS_AND_ATTRIBUTES, on: bool) {
        let done = set_flag(path, flag, on);
        (self.info.locked, self.info.hidden) = flags(path);
        let denied = || fill(finder_strings().access_denied, &[&self.info.name()]);
        self.info.trouble = (!done).then(denied);
        if done {
            crate::desktop::files::tell_finder();
        }
    }

    /// Whether the key meant something here, and `None` when it closes the window.
    fn key(&mut self, vk: u16, ctrl: bool, shift: bool) -> Option<bool> {
        let (page, line) = (self.view_height() * 0.9, 40.0 * self.painter.scale);
        match vk {
            // Escape, Ctrl+W and Ctrl+I, which opened it.
            0x1B => return None,
            0x57 | 0x49 if ctrl => return None,
            0x09 => {
                let deeds = self.painter.deeds(&self.rows, 0.0);
                let count = deeds.len();
                let now = deeds.iter().position(|(deed, _)| Some(*deed) == self.marks.focused);
                let next = match (now, shift) {
                    (None, false) => 0,
                    (None, true) => count.saturating_sub(1),
                    (Some(at), false) => (at + 1) % count,
                    (Some(at), true) => (at + count - 1) % count,
                };
                if let Some(&(deed, rect)) = deeds.get(next) {
                    self.marks.focused = Some(deed);
                    // Into sight.
                    let (y, seen) = (rect.y - BAR * self.painter.scale, self.scroller.offset());
                    if y < seen {
                        self.scroller.scroll_by(y - seen - line * 0.3);
                    } else if y + rect.height > seen + self.view_height() {
                        self.scroller.scroll_by(y + rect.height - seen - self.view_height() + line * 0.3);
                    }
                }
            }
            0x20 | 0x0D => match self.marks.focused {
                Some(deed) => self.act(deed),
                None => return Some(false),
            },
            0x26 => self.scroller.scroll_by(-line),
            0x28 => self.scroller.scroll_by(line),
            0x21 => self.scroller.scroll_by(-page),
            0x22 => self.scroller.scroll_by(page),
            0x24 => self.scroller.scroll_by(-self.height),
            0x23 => self.scroller.scroll_by(self.height),
            _ => return Some(false),
        }
        Some(true)
    }

    fn hear(&mut self) {
        while let Ok(found) = self.found.try_recv() {
            match found {
                Found::Icon(icon) => self.info.icon = Some(icon),
                Found::Programs(programs) => self.info.programs = programs,
                Found::Picture(picture, natural) => {
                    self.info.picture = Some(picture);
                    self.info.natural = natural;
                }
                Found::Pages(pages) => self.info.pages = Some(pages),
                Found::Size(bytes, files, done) => self.info.size = Some((bytes, files, done)),
            }
        }
        self.lay_out();
    }
}

impl AppWindowHandler for InfoWindow {
    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        self.chrome_layout.hit_test(x, y, &[], &[])
    }

    fn cursor_shape(&self) -> WinCursor {
        WinCursor::Arrow
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        match event {
            AppWindowEvent::KeyDown { vk, mods } => match self.key(vk, mods.ctrl, mods.shift) {
                None => return window.request_close(),
                Some(true) => {}
                Some(false) => return,
            },
            AppWindowEvent::Wheel { delta_y, .. } => {
                self.scroller.scroll_by(-delta_y * 54.0 * self.painter.scale);
            }
            AppWindowEvent::MouseMove { x, y, .. } => {
                let lights = self.chrome_state.on_pointer_move(&self.chrome_layout.traffic_lights, x, y);
                if lights {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                let over = self.deed_at(x, y);
                if !lights && over == self.marks.hovered {
                    return;
                }
                self.marks.hovered = over;
            }
            AppWindowEvent::MouseLeave => {
                if self.chrome_state.on_pointer_leave() {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                self.marks.hovered = None;
            }
            AppWindowEvent::MouseDown { x, y, button: 0, .. } => {
                if self.chrome_state.on_pointer_down(&self.chrome_layout.traffic_lights, x, y) {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                } else {
                    self.marks.pressed = self.deed_at(x, y);
                    self.marks.focused = None;
                }
            }
            AppWindowEvent::MouseUp { x, y, button: 0, .. } => {
                let update = self.chrome_state.on_pointer_up(&self.chrome_layout.traffic_lights, x, y);
                self.chrome_anim.sync_targets(&self.chrome_state);
                match update.action {
                    Some(ChromeAction::Close) => return window.request_close(),
                    Some(ChromeAction::Minimize) => window.minimize(),
                    _ => {}
                }
                let pressed = self.marks.pressed.take();
                if let Some(deed) = pressed.filter(|_| pressed == self.deed_at(x, y)) {
                    self.act(deed);
                }
            }
            AppWindowEvent::FocusChanged(focused) => {
                if !self.chrome_state.on_focus_changed(focused) {
                    return;
                }
                self.chrome_anim.sync_targets(&self.chrome_state);
            }
            AppWindowEvent::AnimationTick => {
                let now = Instant::now();
                let dt = now.duration_since(self.last_tick).as_secs_f32().clamp(0.001, 0.05);
                self.last_tick = now;
                if !(self.scroller.step(dt) | self.chrome_anim.step(dt)) {
                    return window.set_animating(false);
                }
            }
            AppWindowEvent::WorkerWake => self.hear(),
            AppWindowEvent::Resized { width, height, dpi_scale, .. } => {
                self.size = (width as usize, height as usize);
                self.painter.scale = dpi_scale;
                self.chrome_layout = chrome_layout(self.size, dpi_scale, BAR, CAPABILITIES);
                self.lay_out();
            }
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.os_dark = dark;
                self.painter.tokens = ThemeTokens::from_appearance(&self.painter.appearance, dark);
                window.set_dark_mode(self.painter.appearance.interface.dark(dark));
            }
            AppWindowEvent::SystemMotionChanged(reduced) => {
                self.system_reduce_motion = reduced;
                let reduced = self.painter.appearance.reduce_motion || reduced;
                self.scroller.set_reduced_motion(reduced);
                self.chrome_anim.set_reduced_motion(reduced);
            }
            AppWindowEvent::CaptureLost => self.marks.pressed = None,
            AppWindowEvent::CloseRequested => return window.request_close(),
            AppWindowEvent::PaintRequested => {}
            _ => return,
        }
        self.draw(window);
    }

    /// The menu of the programs that open the file, the usual one first.
    fn take_deferred_modal(&mut self, window: &mut MakoAppWindow) -> Option<ModalTask> {
        if let Some(chosen) = self.chosen.take()
            && let Some(path) = self.info.only().map(|entry| entry.path.clone())
        {
            match self.info.programs.get(chosen as usize - 1) {
                Some(program) => shell_open::open_with(&[path], program),
                None => shell_open::open_with_other(&path),
            }
        }
        let at = self.menu_at.take()?;
        window.release_pointer();
        let t = desktop_strings();
        let row = |(n, label): (usize, String)| GlassMenuEntry::Item {
            id: n as u32 + 1,
            label,
            icon: GlassMenuIcon::None,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled: true,
        };
        let programs = &self.info.programs;
        let label = |(n, name): (usize, &String)| (n, if n == 0 { fill(t.usual_program, &[name]) } else { name.clone() });
        let mut entries: Vec<GlassMenuEntry> = programs.iter().enumerate().map(label).map(row).collect();
        entries.push(GlassMenuEntry::Separator);
        entries.push(row((programs.len(), t.other_program.to_string())));
        let anchor = window.client_to_screen(at.x, at.bottom());
        let (monitor, scale) = (window.monitor_rect(), self.painter.scale);
        let appearance = self.painter.appearance;
        let theme = DockTheme::from_mode(appearance.glass_mode(self.os_dark)).with_appearance(appearance, self.os_dark);
        let dcomp = window.ensure_dcomp_ctx();
        if self.menu_capture.is_none() {
            self.menu_capture = dcomp.as_deref().map(start_menu_capture);
        }
        let (capture, chosen) = (self.menu_capture.clone(), Rc::clone(&self.chosen));
        Some(Box::new(move || {
            let capture = capture.as_ref().and_then(wait_for_menu_capture);
            let backdrop = GlassBackdropContext {
                dcomp_ctx: dcomp.as_deref(),
                capture_source: capture.as_ref(),
                dock_material: true,
                ..Default::default()
            };
            chosen.set(show_glass_menu(anchor, monitor, AnchorPlacement::Below, &theme, scale, &entries, backdrop));
            Some(Box::new(|window, handler| {
                let _ = handler.take_deferred_modal(window);
            }))
        }))
    }
}

/// What [`show`] says of a place.
fn rect_of(told: &str) -> Option<ScreenRect> {
    let numbers: Vec<i32> = told.split(',').map(|number| number.parse().ok()).collect::<Option<_>>()?;
    let [x, y, width, height] = numbers[..] else { return None };
    Some(ScreenRect::new(x, y, width, height))
}

/// How Mako looks, and its language, which is this process's from then on.
pub(crate) fn take_appearance() -> Appearance {
    let config = std::fs::read_to_string(crate::settings::dock_config_path()).ok();
    let config = config.and_then(|text| DockConfig::from_json_str(&text).ok());
    let appearance = config.map_or_else(Appearance::default, |config| config.appearance());
    set_active_language(appearance.menu_bar.language.resolve(system_ui_language()));
    appearance
}

/// The whole life of the window's process, or of a box of Windows' it opens. Returns whether `args`
/// were for either.
pub fn run(args: &[OsString]) -> bool {
    if args.first().and_then(|arg| arg.to_str()) != Some(ARG) {
        return shell_open::run_helper(args);
    }
    crate::dpi::enable_per_monitor_v2();
    let near = args.get(1).and_then(|arg| rect_of(arg.to_str()?.strip_prefix(NEAR)?));
    let paths = &args[1 + usize::from(near.is_some())..];
    let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).filter(|path| path.exists()).collect();
    if paths.is_empty() {
        return true;
    }
    let appearance = take_appearance();
    let os_dark = windows_apps_use_dark_theme();
    let system_reduce_motion = crate::app_kit::input::system_prefers_reduced_motion();
    let reduced = appearance.reduce_motion || system_reduce_motion;

    let drives = Win32Filesystem.list_drives().unwrap_or_default();
    let disk = paths.first().filter(|path| paths.len() == 1 && path.parent().is_none());
    let disk = disk.and_then(|path| drives.into_iter().find(|drive| drive.root_path == **path));
    let entries = match &disk {
        Some(disk) => vec![FileEntry::from_drive(disk)],
        None => paths.iter().map(|path| entry_of(path)).collect(),
    };
    let tags_path = crate::settings::dock_config_path().with_file_name("finder_tags.json");
    let mut info = Info::new(entries, disk);
    (info.locked, info.hidden) = flags(&paths[0]);
    info.tags = TagStore::load_or_default(&tags_path).tags_for(&paths[0]);

    // As tall as what it has to say, where there is room for it; each a little below the last.
    let monitor = monitor_metrics_near(near);
    let (work, scale) = (monitor.work_area, monitor.dpi_scale);
    let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
    let width = (WIDTH * scale).round();
    let file = info.only().is_some_and(|entry| !entry.is_dir);
    // A folder's size may take a second line once it is known.
    let folder = info.only().is_some_and(|entry| entry.is_dir && info.disk.is_none());
    let later = if file { TITLE_H + 68.0 } else if folder { 20.0 } else { 0.0 };
    let height = info.rows(&mut text, width, scale).1 + (BAR + later) * scale;
    let height = (height as i32).min(work.height * 85 / 100);
    let step = (std::process::id() % 8) as i32 * (22.0 * scale) as i32;
    let window = MakoAppWindow::create(&AppWindowConfig {
        class_name: "MakoFileInfo".into(),
        title: info.title(),
        initial_rect: ScreenRect::new(
            work.x + (work.width - width as i32) / 2 + step,
            (work.y + work.height / 8 + step).min(work.y + work.height - height),
            width as i32,
            height,
        ),
        min_size: (WIDTH as i32, 240),
        dark_mode: appearance.interface.dark(os_dark),
        enable_glass_backdrop: false,
        golden_gate_frame: true,
        accept_drops: false,
        auto_capture_on_lbutton: true,
        capabilities: CAPABILITIES,
    });
    let Ok(mut window) = window else {
        return true;
    };
    let (w, h, scale) = window.client_size_and_dpi();
    let size = (w as usize, h as usize);
    let (tell, found) = channel();
    look(&info.entries, info.disk.is_some(), (WIDTH * 2.0 * scale) as u32, &tell, window.wake_handle());
    let chrome_state = WindowChromeState::new(CAPABILITIES);
    let mut chrome_anim = ChromeAnimation::from_state(&chrome_state);
    chrome_anim.set_reduced_motion(reduced);
    let mut scroller = SmoothScroller::new();
    scroller.set_reduced_motion(reduced);
    let mut app = InfoWindow {
        info,
        rows: Vec::new(),
        height: 0.0,
        painter: Painter {
            text,
            atlas: MacIconAtlas::new(),
            lights: TrafficLightRasterCache::new(),
            tokens: ThemeTokens::from_appearance(&appearance, os_dark),
            appearance,
            scale,
        },
        scroller,
        marks: Marks::default(),
        chrome_layout: chrome_layout(size, scale, BAR, CAPABILITIES),
        chrome_state,
        chrome_anim,
        frame: Vec::new(),
        size,
        system_reduce_motion,
        os_dark,
        last_tick: Instant::now(),
        found,
        tags_path,
        menu_at: None,
        menu_capture: None,
        chosen: Rc::default(),
    };
    app.lay_out();
    app.draw(&mut window);
    window.focus_and_restore();
    window.run_event_loop(&mut app);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::i18n::with_language;
    use shell_ports::DiskKind;

    fn entry(name: &str, bytes: u64) -> FileEntry {
        let raw = FsEntryRaw {
            name: name.into(),
            path: PathBuf::from(r"C:\Users\Someone\Pictures\A holiday with a rather long name\Day 1").join(name),
            is_dir: !name.contains('.'),
            is_hidden: false,
            is_system: false,
            is_symlink: false,
            size_bytes: bytes,
            modified_unix_secs: 1_798_100_000,
            created_unix_secs: 1_797_000_000,
            accessed_unix_secs: 1_798_110_000,
            extension: name.rsplit_once('.').map(|(_, ext)| ext.into()).unwrap_or_default(),
        };
        FileEntry::from_raw(raw, Vec::new())
    }

    fn picture() -> Info {
        let mut info = Info::new(vec![entry("photo.png", 1_234_567)], None);
        let (width, height) = (300u32, 200u32);
        let shade = |n: u32| 0xFF20_4060 + (n % width / 3) * 0x01_0000 + (n / width / 2) * 0x0100;
        info.picture = Some(IconBitmap { width, height, bgra_premul: (0..width * height).map(shade).collect() });
        info.natural = Some((4032, 3024));
        info.programs = vec!["Fotos".into(), "Paint".into()];
        info.tags = vec![TagColor::Green];
        info.locked = true;
        info
    }

    fn painter(dark: bool, scale: f32) -> Painter {
        let appearance = Appearance::default();
        Painter {
            text: TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts()),
            atlas: MacIconAtlas::new(),
            lights: TrafficLightRasterCache::new(),
            tokens: ThemeTokens::from_appearance(&appearance, dark),
            appearance,
            scale,
        }
    }

    #[test]
    fn numbers_are_read_by_the_thousand() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_234_567), "1,234,567");
        with_language(Language::PtBr, || assert_eq!(grouped(1_234_567), "1.234.567"));
    }

    #[test]
    fn a_long_place_is_told_whole_in_more_lines() {
        let mut text = painter(true, 1.0).text;
        let place = r"C:\Users\Someone\Pictures\A holiday with a rather long name\Day 1";
        let lines = wrap(&mut text, place, 180.0, 12.0);
        assert!(lines.len() > 1);
        let letters = |text: &str| text.chars().filter(|letter| *letter != ' ').collect::<String>();
        assert_eq!(letters(&lines.concat()), letters(place));
        for line in &lines {
            assert!(text.measure_width(line, FontFace::Regular, 12.0) <= 180.0, "{line}");
        }
    }

    #[test]
    fn everything_fits_and_nothing_lies_on_another_in_every_language() {
        for lang in Language::ALL {
            with_language(lang, || {
                for scale in [1.0f32, 1.25, 2.0] {
                    let (info, mut painter) = (picture(), painter(true, scale));
                    let width = (WIDTH * scale).round();
                    let px = (12.0 * scale).round();
                    let (rows, height) = info.rows(&mut painter.text, width, scale);
                    assert!(rows.windows(2).all(|two| two[0].rect.bottom() <= two[1].rect.y + 0.01));
                    assert!(height >= rows.last().unwrap().rect.bottom());
                    for row in &rows {
                        let (words, face, room) = match &row.what {
                            What::Fact(label, _) => (label.to_string(), FontFace::Regular, LABEL_W),
                            What::Check(_, label, _) => {
                                (label.to_string(), FontFace::Regular, WIDTH - PAD * 2.0 - LABEL_W - 30.0)
                            }
                            What::Button(_, label) => (label.clone(), FontFace::Semibold, WIDTH - PAD * 2.0 - 28.0),
                            _ => continue,
                        };
                        let wide = painter.text.measure_width(&words, face, px);
                        assert!(wide <= room * scale, "{lang:?} at {scale}: {words} is {wide}");
                    }
                }
            });
        }
    }

    #[test]
    fn a_place_is_read_as_it_was_told() {
        assert_eq!(rect_of("-1300,50,1100,640"), Some(ScreenRect::new(-1300, 50, 1100, 640)));
        assert_eq!((rect_of("1,2,3"), rect_of("1,2,3,x")), (None, None));
    }

    #[test]
    fn a_folded_part_shows_only_its_title() {
        let mut painter = painter(false, 1.0);
        let mut info = picture();
        let open = info.rows(&mut painter.text, WIDTH, 1.0);
        info.folded = vec![Section::General, Section::Preview];
        let folded = info.rows(&mut painter.text, WIDTH, 1.0);
        assert!(folded.1 < open.1 - PICTURE_H);
        assert!(folded.0.iter().any(|row| matches!(row.what, What::Title(Section::General, _))));
        assert!(!folded.0.iter().any(|row| matches!(row.what, What::Check(..) | What::Picture)));
    }

    #[test]
    fn a_file_is_locked_and_hidden_and_let_go_again() {
        let path = std::env::temp_dir().join(format!("mako-info-{}.txt", std::process::id()));
        std::fs::write(&path, "x").unwrap();
        assert_eq!(flags(&path), (false, false));
        assert!(set_flag(&path, FILE_ATTRIBUTE_READONLY, true) && set_flag(&path, FILE_ATTRIBUTE_HIDDEN, true));
        assert_eq!(flags(&path), (true, true));
        assert!(set_flag(&path, FILE_ATTRIBUTE_READONLY, false) && set_flag(&path, FILE_ATTRIBUTE_HIDDEN, false));
        assert_eq!(flags(&path), (false, false));
        std::fs::remove_file(&path).unwrap();
        assert!(!set_flag(&path, FILE_ATTRIBUTE_READONLY, true), "there is no such file");
    }

    #[test]
    fn a_folder_is_measured_however_deep() {
        let root = std::env::temp_dir().join(format!("mako-info-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("one.txt"), [0u8; 10]).unwrap();
        std::fs::write(root.join("a/b/two.txt"), [0u8; 5]).unwrap();
        let mut last = None;
        measure(std::slice::from_ref(&root), |bytes, files, done| {
            last = Some((bytes, files, done));
            true
        });
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(last, Some((15, 4, true)));
    }

    /// Draws the window for a file, a folder, a disk and several items, to look at.
    #[test]
    #[ignore = "writes pictures"]
    fn file_info_snapshot() {
        let dir = PathBuf::from(std::env::var_os("MAKO_FINDER_SNAPSHOT_DIR").expect("where to"));
        let disk = DriveVolume {
            root_path: PathBuf::from(r"D:\"),
            label: "Jogos".into(),
            display_name: "Jogos (D:)".into(),
            total_bytes: 1_000_000_000_000,
            free_bytes: 82_000_000_000,
            kind: DiskKind::Hard,
            format: "NTFS".into(),
            ..DriveVolume::default()
        };
        with_language(Language::PtBr, || {
            let mut folder = Info::new(vec![entry("Projects", 0)], None);
            folder.size = Some((9_876_543_210, 4321, false));
            let many = vec![entry("photo.png", 5_000_000), entry("notes.md", 1200), entry("movie.mp4", 90_000_000)];
            let of_disk = Info::new(vec![FileEntry::from_drive(&disk)], Some(disk));
            for (name, info) in [("file", picture()), ("folder", folder), ("disk", of_disk), ("many", Info::new(many, None))] {
                for (theme, dark) in [("dark", true), ("light", false)] {
                    let (mut painter, scale) = (painter(dark, 2.0), 2.0);
                    let width = (WIDTH * scale) as usize;
                    let (rows, height) = info.rows(&mut painter.text, width as f32, scale);
                    let size = (width, (height + BAR * scale) as usize);
                    let mut pixels = vec![0u32; size.0 * size.1];
                    let state = WindowChromeState::new(CAPABILITIES);
                    let chrome = (&chrome_layout(size, scale, BAR, CAPABILITIES), &state, &ChromeAnimation::from_state(&state));
                    let marks = Marks { focused: Some(Deed::Hide), ..Marks::default() };
                    painter.paint(&mut pixels, size, &info, &rows, (0.0, height, 0.0), marks, chrome);
                    let path = dir.join(format!("info-{name}-{theme}.png"));
                    let rgb: Vec<u8> =
                        pixels.iter().flat_map(|px| [(px >> 16) as u8, (px >> 8) as u8, *px as u8]).collect();
                    let png = crate::test_png::encode_png(size.0 as u32, size.1 as u32, &rgb);
                    std::fs::write(&path, png).unwrap();
                }
            }
        });
    }
}
