//! Copies and moves files as the Finder does on a Mac: a small window says what goes where, how much
//! is done and how long is left, and stops it. What takes less than a moment shows none.
//!
//! It runs in a process of its own, so it goes on when the Finder is closed, and tells who asked
//! what came of it: what each file is called where it is now, which is what undoing needs.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use finder_core::FinderTheme;
use finder_core::format::short_name;
use finder_render::MacIconAtlas;
use mako_chrome::{
    ChromeAction, ChromeAnimation, ChromeClipRect, ChromeHitTarget, ChromeLayout, ChromeThemeMode,
    TrafficLightPalette, TrafficLightRasterCache, WindowCapabilities, WindowChromeState,
    render_traffic_lights_animated,
};
use mako_ui::color::with_alpha;
use mako_ui::{Canvas, FontFace, RectF, TextEngine, ThemeTokens};
use serde_json::{Value, json};
use shell_core::i18n::format::format_bytes_compact;
use shell_core::i18n::{active_language, fill, finder_strings, sonari_strings_in};
use shell_core::{Appearance, ScreenRect};
use shell_ports::FontSourcePort;
use windows::Win32::Foundation::{E_NOTIMPL, HWND};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IBindCtx};
use windows::Win32::UI::Shell::PropertiesSystem::{PDOPS_CANCELLED, PDOPS_RUNNING, PDOPSTATUS};
use windows::Win32::UI::Shell::{
    FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_RENAMEONCOLLISION,
    FOFX_PRESERVEFILEEXTENSIONS, FOFX_SHOWELEVATIONPROMPT, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IOperationsProgressDialog,
    IOperationsProgressDialog_Impl, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH, SPACTION,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result as WinResult, implement};

use crate::app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, WinCursor,
    windows_apps_use_dark_theme,
};
use crate::dpi::monitor_metrics_near;
use crate::file_info::chrome_layout;
use crate::finder_fonts::Win32FontSource;
use crate::tracker::ComStaGuard;

const ARG: &str = "--transfer";
/// What is done sooner shows no window.
const A_MOMENT: Duration = Duration::from_millis(700);
/// How often the window says how far it is.
const TOLD_EVERY: Duration = Duration::from_millis(100);

const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 106.0;
const BAR: f32 = 38.0;
const PAD: f32 = 18.0;

const CAPABILITIES: WindowCapabilities = WindowCapabilities {
    closable: false,
    minimizable: true,
    maximizable: false,
    resizable: false,
};

/// Files to copy or move into a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub from: Vec<PathBuf>,
    pub into: PathBuf,
    pub moves: bool,
    /// Whether a name that is taken there gets another. If not, what had it is replaced.
    pub keep_both: bool,
    /// The window it was asked for in, on whose screen the one of the copy opens.
    pub asked_in: Option<ScreenRect>,
}

/// What came of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Each item that got there, by where it was and where it is.
    pub pairs: Vec<(PathBuf, PathBuf)>,
    pub failed: Option<String>,
}

/// Which of `from` have a name that is taken in `into`. An item is not in its own way: copied where
/// it is, it always gets another name.
pub fn taken(from: &[PathBuf], into: &Path) -> Vec<PathBuf> {
    let is_taken = |path: &&PathBuf| {
        path.parent() != Some(into)
            && path.file_name().is_some_and(|name| into.join(name).symlink_metadata().is_ok())
    };
    from.iter().filter(is_taken).cloned().collect()
}

impl Transfer {
    fn to_json(&self) -> Value {
        let from: Vec<_> = self.from.iter().map(|path| path.to_string_lossy()).collect();
        json!({
            "from": from,
            "into": self.into.to_string_lossy(),
            "moves": self.moves,
            "keep_both": self.keep_both,
            "asked_in": self.asked_in,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let path = |value: &Value| value.as_str().map(PathBuf::from);
        Some(Self {
            from: value["from"].as_array()?.iter().filter_map(path).collect(),
            into: path(&value["into"])?,
            moves: value["moves"].as_bool()?,
            keep_both: value["keep_both"].as_bool()?,
            asked_in: serde_json::from_value(value["asked_in"].clone()).ok()?,
        })
    }

    /// Does it, in a process of its own, and waits for its end.
    pub fn carry(&self) -> Outcome {
        if cfg!(test) {
            return perform(self, &Arc::default());
        }
        let failed = |why: String| Outcome { failed: Some(why), ..Outcome::default() };
        let run = || -> std::io::Result<Vec<u8>> {
            let mut child = Command::new(std::env::current_exe()?)
                .arg(ARG)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            if let Some(mut order) = child.stdin.take() {
                order.write_all(self.to_json().to_string().as_bytes())?;
            }
            Ok(child.wait_with_output()?.stdout)
        };
        match run() {
            Ok(told) => Outcome::from_json(&told).unwrap_or_else(|| failed(String::new())),
            Err(why) => failed(why.to_string()),
        }
    }
}

impl Outcome {
    fn to_json(&self) -> Value {
        let pair = |(from, to): &(PathBuf, PathBuf)| json!([from.to_string_lossy(), to.to_string_lossy()]);
        json!({ "pairs": self.pairs.iter().map(pair).collect::<Vec<_>>(), "failed": self.failed })
    }

    fn from_json(told: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(told).ok()?;
        let pair = |pair: &Value| Some((pair[0].as_str()?.into(), pair[1].as_str()?.into()));
        Some(Self {
            pairs: value["pairs"].as_array()?.iter().filter_map(pair).collect(),
            failed: value["failed"].as_str().map(str::to_string),
        })
    }
}

/// How far it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Progress {
    bytes: u64,
    all_bytes: u64,
    items: u64,
    all_items: u64,
}

impl Progress {
    /// From 0 to 1. By the items where they weigh nothing.
    fn share(&self) -> f32 {
        let of = |done: u64, all: u64| (all > 0).then(|| (done as f64 / all as f64).min(1.0) as f32);
        of(self.bytes, self.all_bytes).or(of(self.items, self.all_items)).unwrap_or(0.0)
    }

    /// The seconds that are left, from how long it took so far.
    fn left(&self, took: Duration) -> Option<u64> {
        let share = f64::from(self.share());
        let told = took >= Duration::from_secs(2) && share >= 0.01;
        told.then(|| (took.as_secs_f64() * (1.0 - share) / share).ceil() as u64)
    }

    /// The line under the bar.
    fn told(&self, took: Duration) -> String {
        if self.all_bytes == 0 {
            return finder_strings().transfer_preparing.to_string();
        }
        let t = sonari_strings_in(active_language());
        let (done, all) = (format_bytes_compact(self.bytes), format_bytes_compact(self.all_bytes));
        match self.left(took) {
            None => fill(t.download_progress_open, &[&done, &all]),
            Some(left) => {
                // By the five seconds, so the number does not jump about.
                let left = match left {
                    0..60 => fill(t.download_seconds, &[&(left.div_ceil(5) * 5)]),
                    60..3600 => fill(t.download_minutes, &[&left.div_ceil(60)]),
                    _ => fill(t.download_hours, &[&(left / 3600), &(left % 3600 / 60)]),
                };
                fill(t.download_progress, &[&done, &all, &left])
            }
        }
    }
}

/// What the one who copies and the window tell each other.
#[derive(Default)]
struct Watch {
    now: Mutex<(Progress, Option<Instant>, Option<AppWakeHandle>)>,
    stop: AtomicBool,
    done: Mutex<Outcome>,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watch {
    fn tell(&self, progress: Progress) {
        let mut now = held(&self.now);
        now.0 = progress;
        if now.1.is_none_or(|told| told.elapsed() >= TOLD_EVERY) {
            now.1 = Some(Instant::now());
            if let Some(wake) = &now.2 {
                wake.wake();
            }
        }
    }
}

/// What Windows tells as it copies, and asks whether to go on.
#[implement(IOperationsProgressDialog)]
struct Teller {
    watch: Arc<Watch>,
}

impl IOperationsProgressDialog_Impl for Teller_Impl {
    fn StartProgressDialog(&self, _owner: HWND, _flags: u32) -> WinResult<()> {
        Ok(())
    }

    fn StopProgressDialog(&self) -> WinResult<()> {
        Ok(())
    }

    fn SetOperation(&self, _action: SPACTION) -> WinResult<()> {
        Ok(())
    }

    fn SetMode(&self, _mode: u32) -> WinResult<()> {
        Ok(())
    }

    fn UpdateProgress(
        &self,
        _points: u64,
        _all_points: u64,
        bytes: u64,
        all_bytes: u64,
        items: u64,
        all_items: u64,
    ) -> WinResult<()> {
        self.watch.tell(Progress { bytes, all_bytes, items, all_items });
        Ok(())
    }

    fn UpdateLocations(
        &self,
        _from: Ref<IShellItem>,
        _to: Ref<IShellItem>,
        _item: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }

    fn ResetTimer(&self) -> WinResult<()> {
        Ok(())
    }

    fn PauseTimer(&self) -> WinResult<()> {
        Ok(())
    }

    fn ResumeTimer(&self) -> WinResult<()> {
        Ok(())
    }

    fn GetMilliseconds(&self, _elapsed: *mut u64, _left: *mut u64) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetOperationStatus(&self) -> WinResult<PDOPSTATUS> {
        Ok(if self.watch.stop.load(Ordering::Relaxed) { PDOPS_CANCELLED } else { PDOPS_RUNNING })
    }
}

/// Hears what came of one of the items asked for.
#[implement(IFileOperationProgressSink)]
struct Hearer {
    from: PathBuf,
    /// `from` as Windows spells it, which is how it tells of it: in full where `from` has a short
    /// name (`RUNNER~1`), and in the letter case it has on the disk.
    known_as: PathBuf,
    watch: Arc<Watch>,
}

impl Hearer_Impl {
    /// What is inside a folder is told of too, and is not written down.
    fn hear(&self, item: Ref<IShellItem>, result: HRESULT, made: Ref<IShellItem>) {
        if item.as_ref().and_then(path_of).as_ref() != Some(&self.known_as) && result.is_ok() {
            return;
        }
        let mut done = held(&self.watch.done);
        if result.is_ok() {
            done.pairs.extend(made.as_ref().and_then(path_of).map(|to| (self.from.clone(), to)));
        } else if !self.watch.stop.load(Ordering::Relaxed) && done.failed.is_none() {
            done.failed = Some(result.message());
        }
    }
}

#[allow(clippy::too_many_arguments)]
impl IFileOperationProgressSink_Impl for Hearer_Impl {
    fn StartOperations(&self) -> WinResult<()> {
        Ok(())
    }

    fn FinishOperations(&self, _result: HRESULT) -> WinResult<()> {
        Ok(())
    }

    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }

    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        result: HRESULT,
        made: Ref<IShellItem>,
    ) -> WinResult<()> {
        self.hear(item, result, made);
        Ok(())
    }

    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn PostCopyItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        result: HRESULT,
        made: Ref<IShellItem>,
    ) -> WinResult<()> {
        self.hear(item, result, made);
        Ok(())
    }

    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> WinResult<()> {
        Ok(())
    }

    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, _: HRESULT, _: Ref<IShellItem>) -> WinResult<()> {
        Ok(())
    }

    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }

    fn UpdateProgress(&self, _all: u32, _done: u32) -> WinResult<()> {
        Ok(())
    }

    fn ResetTimer(&self) -> WinResult<()> {
        Ok(())
    }

    fn PauseTimer(&self) -> WinResult<()> {
        Ok(())
    }

    fn ResumeTimer(&self) -> WinResult<()> {
        Ok(())
    }
}

fn path_of(item: &IShellItem) -> Option<PathBuf> {
    // SAFETY: The name is read before it is given back to the allocator it came from.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.map(PathBuf::from)
    }
}

fn item_of(path: &Path) -> WinResult<IShellItem> {
    // SAFETY: The name outlives the call.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None::<&IBindCtx>) }
}

/// Copies or moves, on this thread, until it is done or told to stop.
fn perform(order: &Transfer, watch: &Arc<Watch>) -> Outcome {
    let _com = ComStaGuard::init();
    let (here, others): (Vec<_>, Vec<_>) =
        order.from.iter().cloned().partition(|path| path.parent() == Some(&order.into));
    // What is moved to where it is stays; what is copied there needs another name.
    let here = if order.moves { Vec::new() } else { here };
    for (paths, keep_both) in [(others, order.keep_both), (here, true)] {
        if paths.is_empty() || watch.stop.load(Ordering::Relaxed) {
            continue;
        }
        let did = operate(&paths, &order.into, order.moves, keep_both, watch);
        if let Err(why) = did
            && !watch.stop.load(Ordering::Relaxed)
        {
            held(&watch.done).failed.get_or_insert(why.message());
        }
    }
    std::mem::take(&mut *held(&watch.done))
}

fn operate(paths: &[PathBuf], into: &Path, moves: bool, keep_both: bool, watch: &Arc<Watch>) -> WinResult<()> {
    let clash = if keep_both {
        FOF_RENAMEONCOLLISION | FOFX_PRESERVEFILEEXTENSIONS
    } else {
        FOF_NOCONFIRMATION
    };
    // SAFETY: All of it is on this thread, whose COM is up, and what is passed outlives the calls.
    unsafe {
        let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        work.SetOperationFlags(clash | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI | FOFX_SHOWELEVATIONPROMPT)?;
        let teller: IOperationsProgressDialog = Teller { watch: Arc::clone(watch) }.into();
        work.SetProgressDialog(&teller)?;
        let into = item_of(into)?;
        for path in paths {
            let item = item_of(path)?;
            let known_as = path_of(&item).unwrap_or_else(|| path.clone());
            let hearer: IFileOperationProgressSink =
                Hearer { from: path.clone(), known_as, watch: Arc::clone(watch) }.into();
            if moves {
                work.MoveItem(&item, &into, PCWSTR::null(), &hearer)?;
            } else {
                work.CopyItem(&item, &into, PCWSTR::null(), &hearer)?;
            }
        }
        work.PerformOperations()
    }
}

/// Draws the window. All sizes are in pixels.
struct Painter {
    text: TextEngine,
    atlas: MacIconAtlas,
    lights: TrafficLightRasterCache,
    tokens: ThemeTokens,
    scale: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct StopLook {
    hovered: bool,
    pressed: bool,
    focused: bool,
    /// It was asked for already.
    asked: bool,
}

fn title(order: &Transfer) -> String {
    let t = finder_strings();
    let name = |path: &Path| short_name(&path.file_name().unwrap_or(path.as_os_str()).to_string_lossy());
    let into = name(&order.into);
    match (order.from.as_slice(), order.moves) {
        ([one], false) => fill(t.copying_one, &[&name(one), &into]),
        ([one], true) => fill(t.moving_one, &[&name(one), &into]),
        (many, false) => fill(t.copying_many, &[&many.len(), &into]),
        (many, true) => fill(t.moving_many, &[&many.len(), &into]),
    }
}

fn stop_rect(size: (usize, usize), s: f32) -> RectF {
    let side = (20.0 * s).round();
    let y = ((BAR + 24.0) * s - side * 0.5).round();
    RectF::new(size.0 as f32 - PAD * s - side, y, side, side)
}

impl Painter {
    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        pixels: &mut [u32],
        size: (usize, usize),
        order: &Transfer,
        progress: Progress,
        took: Duration,
        stop: StopLook,
        chrome: (&ChromeLayout, &WindowChromeState, &ChromeAnimation),
    ) {
        let (s, t) = (self.scale, self.tokens);
        let w = size.0 as f32;
        let mut canvas = Canvas::new(pixels, size.0, size.1);
        canvas.fill_rect(RectF::new(0.0, 0.0, w, size.1 as f32), t.background | 0xFF00_0000);
        let words = finder_strings();
        let caption = if order.moves { words.moving_title } else { words.copying_title };
        let head = RectF::new(70.0 * s, 0.0, w - 140.0 * s, BAR * s);
        let px = (13.0 * s).round();
        self.text.draw_text_centered(&mut canvas, caption, head, FontFace::Semibold, px, t.primary);

        let side = (40.0 * s).round();
        let icon = RectF::new((PAD * s).round(), ((BAR + 6.0) * s).round(), side, side);
        let first = order.from.first();
        let folder = order.from.len() > 1 || first.is_some_and(|path| path.is_dir());
        if let Some(path) = first.filter(|_| !folder) {
            let extension = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            let kind = finder_core::FileKind::from_extension(false, &extension);
            canvas.blit_bitmap(self.atlas.file_icon(kind, &extension, side as u32), icon, 1.0);
        } else {
            let (glyph, theme) = (finder_core::SpecialFolderGlyph::Generic, FinderTheme::from_tokens(&t));
            canvas.blit_bitmap(self.atlas.folder_icon(glyph, side as u32, &theme), icon, 1.0);
        }

        let button = stop_rect(size, s);
        let x = icon.right() + 12.0 * s;
        let room = button.x - 12.0 * s - x;
        let line = |y: f32, height: f32| RectF::new(x, (BAR + y) * s, room, height * s);
        let px = (12.0 * s).round();
        self.text.draw_text_in_rect(&mut canvas, &title(order), line(1.0, 18.0), FontFace::Regular, px, t.primary);
        let track = RectF::new(x, ((BAR + 24.0) * s).round() - 3.0 * s, room, (6.0 * s).round());
        canvas.fill_rounded_rect(track, track.height * 0.5, with_alpha(t.secondary, 0.28));
        let full = track.width * progress.share();
        if full > 0.0 {
            let done = RectF { width: full.max(track.height), ..track };
            canvas.fill_rounded_rect(done, track.height * 0.5, t.blue);
        }
        let told = progress.told(took);
        self.text.draw_text_in_rect(&mut canvas, &told, line(32.0, 18.0), FontFace::Regular, (11.0 * s).round(), t.secondary);

        // Stop: a cross on a disc.
        let ink = match stop {
            StopLook { asked: true, .. } => 0.18,
            StopLook { pressed: true, .. } => 0.75,
            StopLook { hovered: true, .. } => 0.62,
            _ => 0.42,
        };
        let (cx, cy) = (button.center_x(), button.center_y());
        canvas.fill_circle(cx, cy, 8.0 * s, with_alpha(t.secondary, ink));
        canvas.fill_sdf(button, t.background | 0xFF00_0000, |px, py| {
            let (dx, dy) = ((px - cx).abs(), (py - cy).abs());
            let along = ((dx + dy) * 0.5).min(3.0 * s);
            (dx - along).hypot(dy - along) - 0.8 * s
        });
        if stop.focused {
            canvas.focus_ring(button, button.width * 0.5, t.blue, s);
        }

        let (layout, state, motion) = chrome;
        let mode = if t.dark { ChromeThemeMode::Dark } else { ChromeThemeMode::Light };
        render_traffic_lights_animated(
            canvas.pixels,
            size.0,
            size.1,
            ChromeClipRect { x0: 0, y0: 0, x1: size.0 as i32, y1: (BAR * s) as i32 },
            &layout.traffic_lights,
            state,
            &motion.snapshot(),
            &TrafficLightPalette::for_mode(mode),
            &mut self.lights,
        );
    }
}

struct TransferWindow {
    order: Transfer,
    watch: Arc<Watch>,
    since: Instant,
    over: Arc<AtomicBool>,
    painter: Painter,
    appearance: Appearance,
    stop: StopLook,
    chrome_layout: ChromeLayout,
    chrome_state: WindowChromeState,
    chrome_anim: ChromeAnimation,
    frame: Vec<u32>,
    size: (usize, usize),
    last_tick: Instant,
}

impl TransferWindow {
    fn draw(&mut self, window: &mut MakoAppWindow) {
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        self.frame.resize(w * h, 0);
        let progress = held(&self.watch.now).0;
        let chrome = (&self.chrome_layout, &self.chrome_state, &self.chrome_anim);
        let took = self.since.elapsed();
        self.painter.paint(&mut self.frame, self.size, &self.order, progress, took, self.stop, chrome);
        let _ = window.present_rects(w as u32, h as u32, &self.frame, &[ScreenRect::new(0, 0, w as i32, h as i32)]);
        let moves = self.chrome_anim.is_animating();
        if moves {
            self.last_tick = Instant::now();
        }
        window.set_animating(moves);
    }

    fn ask_to_stop(&mut self) {
        self.stop.asked = true;
        self.watch.stop.store(true, Ordering::Relaxed);
    }
}

impl AppWindowHandler for TransferWindow {
    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        self.chrome_layout.hit_test(x, y, &[], &[])
    }

    fn cursor_shape(&self) -> WinCursor {
        WinCursor::Arrow
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        let over_stop = |x: f32, y: f32| stop_rect(self.size, self.painter.scale).contains(x, y);
        match event {
            AppWindowEvent::KeyDown { vk: 0x09, .. } => self.stop.focused = !self.stop.focused,
            // Escape, or Enter and Space on the button.
            AppWindowEvent::KeyDown { vk: 0x1B, .. } => self.ask_to_stop(),
            AppWindowEvent::KeyDown { vk: 0x0D | 0x20, .. } if self.stop.focused => self.ask_to_stop(),
            AppWindowEvent::MouseMove { x, y, .. } => {
                let lights = self.chrome_state.on_pointer_move(&self.chrome_layout.traffic_lights, x, y);
                if lights {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                let hovered = over_stop(x, y);
                if !lights && hovered == self.stop.hovered {
                    return;
                }
                self.stop.hovered = hovered;
            }
            AppWindowEvent::MouseLeave => {
                self.chrome_state.on_pointer_leave();
                self.chrome_anim.sync_targets(&self.chrome_state);
                self.stop.hovered = false;
            }
            AppWindowEvent::MouseDown { x, y, button: 0, .. } => {
                if self.chrome_state.on_pointer_down(&self.chrome_layout.traffic_lights, x, y) {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                } else {
                    self.stop.pressed = over_stop(x, y);
                }
            }
            AppWindowEvent::MouseUp { x, y, button: 0, .. } => {
                let update = self.chrome_state.on_pointer_up(&self.chrome_layout.traffic_lights, x, y);
                self.chrome_anim.sync_targets(&self.chrome_state);
                if update.action == Some(ChromeAction::Minimize) {
                    window.minimize();
                }
                if std::mem::take(&mut self.stop.pressed) && over_stop(x, y) {
                    self.ask_to_stop();
                }
            }
            AppWindowEvent::FocusChanged(focused) => {
                self.chrome_state.on_focus_changed(focused);
                self.chrome_anim.sync_targets(&self.chrome_state);
            }
            AppWindowEvent::AnimationTick => {
                let now = Instant::now();
                let dt = now.duration_since(self.last_tick).as_secs_f32().clamp(0.001, 0.05);
                self.last_tick = now;
                if !self.chrome_anim.step(dt) {
                    return window.set_animating(false);
                }
            }
            AppWindowEvent::WorkerWake => {
                if self.over.load(Ordering::Acquire) {
                    return window.request_close();
                }
            }
            AppWindowEvent::Resized { width, height, dpi_scale, .. } => {
                self.size = (width as usize, height as usize);
                self.painter.scale = dpi_scale;
                self.chrome_layout = chrome_layout(self.size, dpi_scale, BAR, CAPABILITIES);
            }
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.painter.tokens = ThemeTokens::from_appearance(&self.appearance, dark);
                window.set_dark_mode(self.appearance.interface.dark(dark));
            }
            AppWindowEvent::CaptureLost => self.stop.pressed = false,
            // It goes on out of sight: only its button stops it.
            AppWindowEvent::CloseRequested if !self.over.load(Ordering::Acquire) => window.minimize(),
            AppWindowEvent::CloseRequested => return window.request_close(),
            AppWindowEvent::PaintRequested => {}
            _ => return,
        }
        self.draw(window);
    }
}

/// The whole life of the process. Returns whether `args` were for it.
pub fn run(args: &[OsString]) -> bool {
    if args.first().and_then(|arg| arg.to_str()) != Some(ARG) {
        return false;
    }
    crate::dpi::enable_per_monitor_v2();
    let mut told = String::new();
    let _ = std::io::stdin().read_to_string(&mut told);
    let order = serde_json::from_str(&told).ok().and_then(|value| Transfer::from_json(&value));
    let Some(order) = order else {
        return true;
    };
    let appearance = crate::file_info::take_appearance();
    let (watch, over) = (Arc::new(Watch::default()), Arc::new(AtomicBool::new(false)));
    let (tell, done) = channel();
    let since = Instant::now();
    let worker = {
        let (order, watch, over) = (order.clone(), Arc::clone(&watch), Arc::clone(&over));
        std::thread::Builder::new().name("mako-transfer".into()).spawn(move || {
            let outcome = perform(&order, &watch);
            let _ = tell.send(outcome);
            over.store(true, Ordering::Release);
            if let Some(wake) = &held(&watch.now).2 {
                wake.wake();
            }
        })
    };
    if worker.is_err() {
        return true;
    }
    let outcome = done.recv_timeout(A_MOMENT).ok().or_else(|| {
        show(order, &watch, &over, since, appearance);
        // Without a window it still ends.
        done.recv().ok()
    });
    let outcome = outcome.unwrap_or_default().to_json().to_string();
    let _ = std::io::stdout().write_all(outcome.as_bytes());
    true
}

/// The window, until it is over. It takes no focus: whoever copies goes on with something else.
fn show(order: Transfer, watch: &Arc<Watch>, over: &Arc<AtomicBool>, since: Instant, appearance: Appearance) {
    let os_dark = windows_apps_use_dark_theme();
    let monitor = monitor_metrics_near(order.asked_in);
    let (work, scale) = (monitor.work_area, monitor.dpi_scale);
    let (width, height) = ((WIDTH * scale) as i32, (HEIGHT * scale) as i32);
    let step = (std::process::id() % 5) as i32 * (24.0 * scale) as i32;
    let (x, y) = (work.x + (work.width - width) / 2 + step, work.y + work.height / 5 + step);
    let window = MakoAppWindow::create(&AppWindowConfig {
        class_name: "MakoTransfer".into(),
        title: title(&order),
        initial_rect: ScreenRect::new(x, y, width, height),
        min_size: (WIDTH as i32, HEIGHT as i32),
        dark_mode: appearance.interface.dark(os_dark),
        enable_glass_backdrop: false,
        golden_gate_frame: true,
        accept_drops: false,
        auto_capture_on_lbutton: true,
        capabilities: CAPABILITIES,
    });
    let Ok(mut window) = window else { return };
    window.open_quietly();
    held(&watch.now).2 = Some(window.wake_handle());
    if over.load(Ordering::Acquire) {
        return;
    }
    let (w, h, scale) = window.client_size_and_dpi();
    let size = (w as usize, h as usize);
    let chrome_state = WindowChromeState::new(CAPABILITIES);
    let mut chrome_anim = ChromeAnimation::from_state(&chrome_state);
    let reduced = appearance.reduce_motion || crate::app_kit::input::system_prefers_reduced_motion();
    chrome_anim.set_reduced_motion(reduced);
    let mut app = TransferWindow {
        order,
        watch: Arc::clone(watch),
        since,
        over: Arc::clone(over),
        painter: Painter {
            text: TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts()),
            atlas: MacIconAtlas::new(),
            lights: TrafficLightRasterCache::new(),
            tokens: ThemeTokens::from_appearance(&appearance, os_dark),
            scale,
        },
        appearance,
        stop: StopLook::default(),
        chrome_layout: chrome_layout(size, scale, BAR, CAPABILITIES),
        chrome_state,
        chrome_anim,
        frame: Vec::new(),
        size,
        last_tick: Instant::now(),
    };
    app.draw(&mut window);
    window.run_event_loop(&mut app);
    held(&watch.now).2 = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::i18n::{Language, with_language};

    /// A folder of its own, with `a` and `b` in it, that goes when it is done with.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("mako-transfer-{name}-{}", std::process::id()));
            std::fs::create_dir_all(root.join("a/deep")).unwrap();
            std::fs::create_dir_all(root.join("b")).unwrap();
            std::fs::write(root.join("a/one.txt"), "new").unwrap();
            std::fs::write(root.join("a/two.txt"), "two").unwrap();
            std::fs::write(root.join("a/deep/three.txt"), "three").unwrap();
            // As Windows gives it back: in full, with no short names.
            let root = item_of(&root).ok().and_then(|item| path_of(&item)).unwrap_or(root);
            Self(root)
        }

        fn at(&self, name: &str) -> PathBuf {
            self.0.join(name.replace('/', "\\"))
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.at(name)).unwrap_or_default()
        }

        fn carry(&self, from: &[&str], into: &str, moves: bool, keep_both: bool) -> Outcome {
            let from = from.iter().map(|name| self.at(name)).collect();
            let order = Transfer { from, into: self.at(into), moves, keep_both, asked_in: None };
            perform(&order, &Arc::default())
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_is_copied_is_told_by_its_new_name() {
        let place = Place::new("copy");
        let done = place.carry(&["a/one.txt", "a/deep"], "b", false, true);
        assert_eq!(done.failed, None);
        assert_eq!(
            done.pairs,
            [(place.at("a/one.txt"), place.at("b/one.txt")), (place.at("a/deep"), place.at("b/deep"))]
        );
        assert_eq!((place.read("b/deep/three.txt"), place.read("a/one.txt")), ("three".into(), "new".into()));
    }

    #[test]
    fn a_name_that_is_taken_is_kept_or_replaced_as_asked() {
        let place = Place::new("clash");
        std::fs::write(place.at("b/one.txt"), "old").unwrap();
        let from = [place.at("a/one.txt"), place.at("a/two.txt")];
        assert_eq!(taken(&from, &place.at("b")), [place.at("a/one.txt")]);
        assert_eq!(taken(&from, &place.at("a")), [] as [PathBuf; 0], "it is not in its own way");

        let done = place.carry(&["a/one.txt"], "b", false, true);
        let to = &done.pairs[0].1;
        assert_ne!(*to, place.at("b/one.txt"));
        assert_eq!(to.extension().unwrap(), "txt");
        assert_eq!((std::fs::read_to_string(to).unwrap(), place.read("b/one.txt")), ("new".into(), "old".into()));

        let done = place.carry(&["a/one.txt"], "b", false, false);
        assert_eq!((done.failed, place.read("b/one.txt")), (None, "new".into()));
    }

    #[test]
    fn what_is_moved_is_there_and_no_longer_here() {
        let place = Place::new("move");
        let done = place.carry(&["a/two.txt"], "b", true, true);
        assert_eq!(done.pairs, [(place.at("a/two.txt"), place.at("b/two.txt"))]);
        assert!(!place.at("a/two.txt").exists());
        // Where it is already it is left alone.
        assert_eq!(place.carry(&["b/two.txt"], "b", true, false), Outcome::default());
        assert_eq!(place.read("b/two.txt"), "two");
    }

    /// Windows tells of an item by the name it has for it, which may be spelled in another way than
    /// the one asked with: a short name (`RUNNER~1`), or other letter case.
    #[test]
    fn what_was_asked_for_in_another_spelling_is_told_too() {
        let place = Place::new("spelling");
        let asked = PathBuf::from(place.at("a/two.txt").to_string_lossy().to_uppercase());
        let order =
            Transfer { from: vec![asked.clone()], into: place.at("b"), moves: true, keep_both: true, asked_in: None };
        let done = perform(&order, &Arc::default());
        assert_eq!((done.failed, place.read("b/two.txt")), (None, "two".into()));
        assert_eq!(done.pairs.len(), 1, "undoing needs to know of it");
        assert_eq!(done.pairs[0].0, asked);
    }

    #[test]
    fn a_copy_where_it_is_gets_another_name_even_when_others_are_replaced() {
        let place = Place::new("here");
        let done = place.carry(&["a/one.txt"], "a", false, false);
        assert_eq!(done.failed, None);
        assert_ne!(done.pairs[0].1, place.at("a/one.txt"));
        assert_eq!(place.read("a/one.txt"), "new");
    }

    #[test]
    fn what_cannot_be_done_says_why_and_what_was_stopped_does_not() {
        let place = Place::new("fail");
        assert!(place.carry(&["a/none.txt"], "b", false, true).failed.is_some_and(|why| !why.is_empty()));
        let watch = Arc::<Watch>::default();
        watch.stop.store(true, Ordering::Relaxed);
        let order =
            Transfer { from: vec![place.at("a/one.txt")], into: place.at("b"), moves: false, keep_both: true, asked_in: None };
        assert_eq!(perform(&order, &watch), Outcome::default());
        assert!(!place.at("b/one.txt").exists());
    }

    #[test]
    fn what_the_processes_tell_each_other_is_read_as_it_was_meant() {
        let order = Transfer {
            from: vec![r"C:\a\ação.txt".into(), r"\\server\x".into()],
            into: r"D:\b".into(),
            moves: true,
            keep_both: false,
            asked_in: Some(ScreenRect::new(-1300, 50, 1100, 640)),
        };
        assert_eq!(Transfer::from_json(&order.to_json()), Some(order));
        let done = Outcome { pairs: vec![("a".into(), "b".into())], failed: Some("no".into()) };
        assert_eq!(Outcome::from_json(done.to_json().to_string().as_bytes()), Some(done));
        assert_eq!(Outcome::from_json(b""), None);
    }

    #[test]
    fn the_time_that_is_left_is_told_once_it_can_be_known() {
        let half = Progress { bytes: 50 << 20, all_bytes: 100 << 20, items: 1, all_items: 2 };
        assert_eq!(half.left(Duration::from_secs(1)), None);
        assert_eq!(half.left(Duration::from_secs(30)), Some(30));
        assert_eq!(half.told(Duration::from_secs(1)), "50.0 MB of 100 MB");
        assert_eq!(half.told(Duration::from_secs(28)), "50.0 MB of 100 MB — 30 s remaining");
        assert_eq!(Progress { all_items: 4, items: 1, ..Progress::default() }.share(), 0.25);
    }

    /// Draws the window, to look at.
    #[test]
    #[ignore = "writes pictures"]
    fn transfer_snapshot() {
        let dir = PathBuf::from(std::env::var_os("MAKO_FINDER_SNAPSHOT_DIR").expect("where to"));
        let one = Transfer {
            from: vec![r"C:\a\Férias na praia.mp4".into()],
            into: r"D:\Documentos".into(),
            moves: false,
            keep_both: true,
            asked_in: None,
        };
        let many = Transfer { from: vec!["a".into(), "b".into(), "c".into()], moves: true, ..one.clone() };
        let half = Progress { bytes: 1_400_000_000, all_bytes: 4_500_000_000, items: 1, all_items: 3 };
        with_language(Language::PtBr, || {
            for (theme, dark) in [("dark", true), ("light", false)] {
                for (name, order, progress) in [("one", &one, half), ("many", &many, Progress::default())] {
                    let scale = 2.0;
                    let size = ((WIDTH * scale) as usize, (HEIGHT * scale) as usize);
                    let mut painter = Painter {
                        text: TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts()),
                        atlas: MacIconAtlas::new(),
                        lights: TrafficLightRasterCache::new(),
                        tokens: ThemeTokens::from_appearance(&Appearance::default(), dark),
                        scale,
                    };
                    let state = WindowChromeState::new(CAPABILITIES);
                    let motion = ChromeAnimation::from_state(&state);
                    let chrome = (&chrome_layout(size, scale, BAR, CAPABILITIES), &state, &motion);
                    let mut pixels = vec![0u32; size.0 * size.1];
                    let stop = StopLook { focused: name == "many", ..StopLook::default() };
                    painter.paint(&mut pixels, size, order, progress, Duration::from_secs(40), stop, chrome);
                    let rgb: Vec<u8> =
                        pixels.iter().flat_map(|px| [(px >> 16) as u8, (px >> 8) as u8, *px as u8]).collect();
                    let png = crate::test_png::encode_png(size.0 as u32, size.1 as u32, &rgb);
                    std::fs::write(dir.join(format!("transfer-{name}-{theme}.png")), png).unwrap();
                }
            }
        });
    }
}
