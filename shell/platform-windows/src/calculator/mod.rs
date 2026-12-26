//! Mako Calculator (`mako-calculator.exe`) — ultra-light zero-D3D11 Basic + History controller.

pub(crate) mod layered_host;
pub(crate) mod layout;
pub(crate) mod menus;
pub(crate) mod rates;
pub(crate) mod scene;
#[cfg(test)]
mod snapshots;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use calc_core::{
    BinaryOp, CalcMode, CalculatorEngine, CalculatorPreferences, ConstKind, ConvertField, FnLabels,
    FormatOptions, HISTORY_FILE, HistoryStore, PREFS_FILE, PostfixOp, ProgOp, UnaryFn, load_prefs,
    save_prefs,
};
use shell_core::converter::UnitCategory;
use mako_chrome::{ChromeAction, WindowChromeState};
use mako_ui::motion::{DampedSpring, MotionPreference, SpringSpec};
use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::widgets::sidebar::{SidebarPhysics, SidebarRows};
use mako_ui::widgets::text_field::Clipboard;
use mako_ui::{Canvas, TextCacheBudget, TextEngine, ThemeTokens};
use shell_core::app_menus::AppMenu;
use shell_core::i18n::calculator_strings_in;
use shell_core::{Appearance, DockConfig, DockTheme, Language, ScreenRect};
use shell_ipc::{CalculatorMessage, CalculatorMode, NotesMessage};
use shell_ports::SystemFonts;

use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::file_dialog::pick_save_path;
use crate::app_kit::input::system_prefers_reduced_motion;
use crate::app_kit::wallpaper::WallpaperProbe;
use crate::app_menus::Actions;
use crate::app_window::{current_modifiers, vk, windows_apps_use_dark_theme};
use crate::dpi::{all_monitors_metrics, monitor_metrics_at, pointer_monitor_metrics, system_ui_language};
use crate::finder_fonts::Win32FontSource;
use crate::finder_fs::local_utc_offset_secs;
use crate::finder_ipc::CalculatorIpcServer;
use crate::glass_menu::GlassBackdropContext;
use crate::glass_panels::{show_confirm_dialog_styled, show_info_card_dialog};
use crate::settings::{default_dock_config_path, dock_config_path};

use self::layered_host::{
    CalcCursor, CalcHitZone, CalcHostCtx, CalcHostHandler, CalcMouseButton,
    run_layered_calc_window,
};
use self::layout::{
    BASIC_HEIGHT_DIP, BASIC_WIDTH_DIP, BasicKey, CONVERT_EXTRA_H_DIP, CalcHit, CalcLayout,
    PROG_BINARY_EXTRA_H_DIP, PROG_HEIGHT_DIP, PROG_WIDTH_DIP, ProgKey, ProgToggle, RPN_EXTRA_H_DIP,
    RpnPill, SCI_WIDTH_DIP, SIDEBAR_SPAN_DIP, SciKey,
};
use self::menus::{
    CMD_CONV_CAT_BASE, CMD_CONV_REFRESH, CMD_CONV_UNIT_BASE, CMD_HIST_COPY_EXPR,
    CMD_HIST_COPY_RESULT, CMD_HIST_DELETE, CMD_HIST_SEND_NOTES, CMD_MATH_NOTES, CMD_MODE_BASIC,
    CMD_MODE_PROGRAMMER, CMD_MODE_SCIENTIFIC, CMD_OVERFLOW_CLEAR_ALL, CMD_OVERFLOW_HISTORY,
    CMD_TOGGLE_CONVERT, CMD_TOGGLE_RPN, CalcMenuAction, CalcMenuState, build_app_menus,
    convert_category_entries, convert_unit_entries, history_context_entries, mode_menu_entries,
    open_calc_menu, overflow_menu_entries, shortcut_card_lines,
};
use self::rates::{CachedRates, RATES_FILE, load_rates_cache, spawn_refresh_thread};
use self::scene::{CalcPalette, CalcScene, CalcView};

/// Viscous Liquid Glass spring for sidebar expand/collapse (`zeta = 0.86`, zero wobble).
const SIDEBAR_SPRING: SpringSpec = SpringSpec {
    stiffness: 420.0,
    zeta: 0.86,
    pos_eps: 0.002,
    vel_eps: 0.02,
};
const WHEEL_STEP_DIP: f32 = 42.0;
const HISTORY_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
const TOOLTIP_DELAY: Duration = Duration::from_millis(450);

const VK_C: u16 = b'C' as u16;
const VK_H: u16 = b'H' as u16;
const VK_M: u16 = b'M' as u16;
const VK_R: u16 = b'R' as u16;
const VK_T: u16 = b'T' as u16;
const VK_V: u16 = b'V' as u16;
const VK_W: u16 = b'W' as u16;
const VK_Y: u16 = b'Y' as u16;
const VK_Z: u16 = b'Z' as u16;
const VK_1: u16 = b'1' as u16;
const VK_2: u16 = b'2' as u16;
const VK_3: u16 = b'3' as u16;
const VK_B: u16 = b'B' as u16;
const VK_SHIFT: u16 = 0x10;
const VK_NUMPAD0: u16 = 0x60;
const VK_NUMPAD9: u16 = 0x69;
const VK_MULTIPLY: u16 = 0x6A;
const VK_ADD: u16 = 0x6B;
const VK_SUBTRACT: u16 = 0x6D;
const VK_DECIMAL: u16 = 0x6E;
const VK_DIVIDE: u16 = 0x6F;
const VK_OEM_MINUS: u16 = 0xBD;
const VK_APPS: u16 = 0x5D;

/// Default path for persisted Calculator preferences (`%APPDATA%\MakoShell\calculator.json`).
pub fn default_calculator_prefs_path() -> PathBuf {
    default_dock_config_path().with_file_name(PREFS_FILE)
}

fn default_history_path() -> PathBuf {
    default_dock_config_path().with_file_name(HISTORY_FILE)
}

fn default_rates_path() -> PathBuf {
    default_dock_config_path().with_file_name(RATES_FILE)
}

fn unix_now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Validates a remembered window position against currently connected monitors.
fn initial_window_position(
    saved: Option<(i32, i32)>,
    body_w_dip: f32,
    body_h_dip: f32,
) -> ((i32, i32), f32) {
    if let Some((x, y)) = saved {
        let monitors = all_monitors_metrics();
        if let Some(m) = monitors.iter().find(|m| m.metrics.work_area.contains(x, y)) {
            let s = m.metrics.dpi_scale;
            let w = (body_w_dip * s).round() as i32;
            let h = (body_h_dip * s).round() as i32;
            let wa = m.metrics.work_area;
            let cx = x.clamp(wa.x, (wa.right() - w).max(wa.x));
            let cy = y.clamp(wa.y, (wa.bottom() - h).max(wa.y));
            return ((cx, cy), s);
        }
    }
    let m = pointer_monitor_metrics();
    let s = m.dpi_scale;
    let w = (body_w_dip * s).round() as i32;
    let h = (body_h_dip * s).round() as i32;
    let wa = m.work_area;
    let cx = wa.x + (wa.width - w) / 2;
    let cy = wa.y + (wa.height - h) / 2;
    ((cx, cy), s)
}

/// Adapter letting [`SidebarPhysics`] glide cleanly over Calculator History rows.
struct HistoryRowIndex<'a> {
    layout: &'a CalcLayout,
    selected: u64,
}

impl SidebarRows<u64> for HistoryRowIndex<'_> {
    fn current(&self) -> u64 {
        self.selected
    }

    fn row_center(&self, id: u64) -> Option<f32> {
        self.layout.history_row_rect(id).map(|r| r.center_y())
    }
}

/// Compact zero-D3D11 `TextEngine` configuration: no emoji fallback (`dwrite.dll` never loaded).
fn build_compact_text_engine() -> TextEngine {
    let fonts = SystemFonts {
        load_face: Some(Win32FontSource::load_face_bytes),
        fallback: None,
        ..SystemFonts::default()
    };
    TextEngine::from_system_fonts_with_budget(&fonts, TextCacheBudget::COMPACT)
}

struct PendingAction {
    kind: PendingModalKind,
}

enum PendingModalKind {
    ModeMenu,
    OverflowMenu,
    ConvertCategoryMenu,
    ConvertUnitMenu { is_from: bool },
    HistoryMenu { id: u64, anchor: (i32, i32) },
    ConfirmDeleteOne { id: u64 },
    ConfirmClearAll,
    ExportHistory,
    ShowShortcuts,
    ShowAbout,
}

pub(crate) struct CalculatorApp {
    engine: CalculatorEngine,
    prefs: CalculatorPreferences,
    prefs_path: PathBuf,
    history_path: PathBuf,
    history_loaded: bool,
    history_dirty_at: Option<Instant>,
    appearance: Appearance,
    os_dark: bool,
    lang: Language,
    scale: f32,
    window_rect: ScreenRect,
    utc_offset_secs: i32,
    focused: bool,
    modal_open: bool,
    reduced_motion: bool,
    text: TextEngine,
    scene: CalcScene,
    wallpaper: Option<WallpaperProbe>,
    sidebar_spring: DampedSpring,
    mode_spring: DampedSpring,
    shift_held_second: bool,
    tooltip_key: Option<SciKey>,
    tooltip_due_at: Option<Instant>,
    tooltip_shown: bool,
    buttons: ButtonPhysics<BasicKey>,
    sidebar_physics: SidebarPhysics<u64>,
    chrome: WindowChromeState,
    hovered: Option<CalcHit>,
    pressed: Option<CalcHit>,
    kb_focus: Option<CalcHit>,
    selected_history: Option<u64>,
    history_scroll_px: f32,
    display_scroll_px: f32,
    display_drag_start: Option<(f32, f32)>,
    pending_modal: Option<PendingAction>,
    menu_actions: Actions<CalcMenuAction>,
    last_step: Option<Instant>,
    layout: CalcLayout,
    ipc_tx: Sender<CalculatorMessage>,
    ipc_rx: Receiver<CalculatorMessage>,
    ipc_server: Option<CalculatorIpcServer>,
    rates_path: PathBuf,
    rates_tx: Sender<CachedRates>,
    rates_rx: Receiver<CachedRates>,
    rates_loaded: bool,
    rates_inflight: bool,
}

impl CalculatorApp {
    fn new(
        prefs: CalculatorPreferences,
        prefs_path: PathBuf,
        history_path: PathBuf,
        scale: f32,
    ) -> Self {
        let cfg = DockConfig::load_or_create(&dock_config_path()).unwrap_or_default();
        let appearance = cfg.appearance();
        let os_dark = windows_apps_use_dark_theme();
        let lang = appearance.menu_bar.language.resolve(system_ui_language());
        let reduced = system_prefers_reduced_motion() || appearance.reduce_motion;
        let utc_offset = local_utc_offset_secs();

        let mut engine = CalculatorEngine::new();
        let initial_mode = prefs.mode;
        engine.mode = initial_mode;
        engine.angle_unit = prefs.angle_unit;
        engine.programmer.set_base(prefs.prog_base);
        engine.programmer.set_word_size(prefs.prog_word_size);
        engine.programmer.set_signed(prefs.prog_signed);
        engine.programmer.show_binary = prefs.prog_show_binary;
        engine.programmer.char_view = prefs.prog_char_view;
        engine.convert.set_category(UnitCategory::from_index(prefs.convert_category));
        engine.convert.set_from_unit(usize::from(prefs.convert_from));
        engine.convert.set_to_unit(usize::from(prefs.convert_to));
        engine.convert.enabled = prefs.convert_enabled && initial_mode != CalcMode::Programmer;
        engine.seed_rng((unix_now_s() as u64) ^ 0x517C_C1B7_2722_0A95);
        if prefs.rpn_enabled
            && initial_mode != CalcMode::Programmer
            && !engine.convert.enabled
        {
            engine.set_rpn_enabled(true);
        }

        let sidebar_init = if prefs.history_open { 1.0 } else { 0.0 };
        let mut sidebar_spring = DampedSpring::new(sidebar_init, SIDEBAR_SPRING);
        sidebar_spring.snap(sidebar_init);

        let mode_init = if initial_mode == CalcMode::Scientific { 1.0 } else { 0.0 };
        let mut mode_spring = DampedSpring::new(mode_init, SIDEBAR_SPRING);
        mode_spring.snap(mode_init);

        let mut buttons = ButtonPhysics::default();
        buttons.set_reduced_motion(reduced);
        let mut sidebar_physics = SidebarPhysics::default();
        sidebar_physics.set_reduced_motion(reduced);

        let mut chrome = WindowChromeState::new(CalcLayout::capabilities(false));
        chrome.on_focus_changed(true);

        let (ipc_tx, ipc_rx) = mpsc::channel();
        let (rates_tx, rates_rx) = mpsc::channel();
        let rates_path = default_rates_path();
        let extra_overlay = if engine.convert.enabled {
            CONVERT_EXTRA_H_DIP
        } else if engine.rpn_enabled {
            RPN_EXTRA_H_DIP
        } else {
            0.0
        };
        let (init_pane_w, init_body_h) = match initial_mode {
            CalcMode::Programmer => (
                PROG_WIDTH_DIP,
                PROG_HEIGHT_DIP
                    + if engine.programmer.show_binary {
                        PROG_BINARY_EXTRA_H_DIP
                    } else {
                        0.0
                    },
            ),
            CalcMode::Scientific => (SCI_WIDTH_DIP, BASIC_HEIGHT_DIP + extra_overlay),
            CalcMode::Basic => (BASIC_WIDTH_DIP, BASIC_HEIGHT_DIP + extra_overlay),
        };
        let layout = CalcLayout::compute_all(
            scale,
            sidebar_init,
            mode_init,
            initial_mode == CalcMode::Programmer,
            engine.programmer.show_binary,
            engine.convert.enabled,
            engine.rpn_enabled,
            engine.history.entries(),
            unix_now_s(),
            utc_offset,
            0.0,
            lang,
        );

        let mut app = Self {
            engine,
            prefs,
            prefs_path,
            history_path,
            history_loaded: false,
            history_dirty_at: None,
            appearance,
            os_dark,
            lang,
            scale,
            window_rect: ScreenRect::new(
                0,
                0,
                (init_pane_w * scale).round() as i32,
                (init_body_h * scale).round() as i32,
            ),
            utc_offset_secs: utc_offset,
            focused: true,
            modal_open: false,
            reduced_motion: reduced,
            text: build_compact_text_engine(),
            scene: CalcScene::default(),
            wallpaper: None,
            sidebar_spring,
            mode_spring,
            shift_held_second: false,
            tooltip_key: None,
            tooltip_due_at: None,
            tooltip_shown: false,
            buttons,
            sidebar_physics,
            chrome,
            hovered: None,
            pressed: None,
            kb_focus: None,
            selected_history: None,
            history_scroll_px: 0.0,
            display_scroll_px: 0.0,
            display_drag_start: None,
            pending_modal: None,
            menu_actions: Actions::default(),
            last_step: None,
            layout,
            ipc_tx,
            ipc_rx,
            ipc_server: None,
            rates_path,
            rates_tx,
            rates_rx,
            rates_loaded: false,
            rates_inflight: false,
        };
        if app.prefs.history_open {
            app.ensure_history_loaded();
        }
        app.recompute_layout();
        app
    }

    fn tokens(&self) -> ThemeTokens {
        ThemeTokens::from_appearance(&self.appearance, self.os_dark)
    }

    fn dock_theme(&self) -> DockTheme {
        DockTheme::from_appearance(self.appearance, self.os_dark)
    }

    fn ensure_history_loaded(&mut self) {
        if !self.history_loaded {
            self.history_loaded = true;
            let loaded = HistoryStore::load(&self.history_path);
            if self.engine.history.is_empty() {
                self.engine.history = loaded;
            }
            self.selected_history = self.engine.history.entries().first().map(|e| e.id);
        }
    }

    fn ensure_wallpaper_probe(&mut self, wake: layered_host::CalcWakeHandle) {
        if self.wallpaper.is_none() {
            let probe = WallpaperProbe::default();
            let weak_wake = wake;
            probe.load_with_wake(move || weak_wake.wake());
            self.wallpaper = Some(probe);
        }
    }

    fn release_sidebar_resources(&mut self) {
        self.scene.release_glass();
        self.wallpaper = None;
    }

    fn flush_history_if_due(&mut self, force: bool) {
        if let Some(at) = self.history_dirty_at
            && (force || Instant::now().saturating_duration_since(at) >= HISTORY_SAVE_DEBOUNCE)
        {
            self.history_dirty_at = None;
            if self.history_loaded {
                let _ = self.engine.history.save_atomic(&self.history_path);
            }
        }
    }

    fn save_prefs(&self) {
        let mut p = self.prefs.clone();
        p.window_pos = Some((self.window_rect.x, self.window_rect.y));
        let _ = save_prefs(&self.prefs_path, &p);
    }

    fn recompute_layout(&mut self) {
        self.layout = CalcLayout::compute_all(
            self.scale,
            self.sidebar_spring.value.clamp(0.0, 1.0),
            self.mode_spring.value.clamp(0.0, 1.0),
            self.engine.mode == CalcMode::Programmer,
            self.engine.programmer.show_binary,
            self.engine.convert.enabled,
            self.engine.rpn_enabled,
            self.engine.history.entries(),
            unix_now_s(),
            self.utc_offset_secs,
            self.history_scroll_px,
            self.lang,
        );
        self.history_scroll_px = self.history_scroll_px.clamp(0.0, self.layout.history_max_scroll);
    }

    fn ensure_currency_rates(&mut self, force: bool, wake: layered_host::CalcWakeHandle) {
        if !self.engine.convert.enabled || self.engine.convert.category != UnitCategory::Currency {
            return;
        }
        if !self.rates_loaded {
            self.rates_loaded = true;
            if let Some(cached) = load_rates_cache(&self.rates_path) {
                self.engine.convert.set_rates(
                    cached.rates_usd_per_unit,
                    cached.date,
                    cached.updated_unix_s,
                );
            }
        }
        let now = unix_now_s();
        if !self.rates_inflight && (force || self.engine.convert.rates_are_stale(now)) {
            self.rates_inflight = true;
            spawn_refresh_thread(self.rates_path.clone(), self.rates_tx.clone(), wake);
        }
    }

    fn drain_rates(&mut self, ctx: &mut CalcHostCtx<'_>) {
        while let Ok(cached) = self.rates_rx.try_recv() {
            self.rates_inflight = false;
            self.engine.convert.set_rates(
                cached.rates_usd_per_unit,
                cached.date,
                cached.updated_unix_s,
            );
            ctx.request_full_redraw();
        }
    }

    fn open_math_notes(&self, body: String) {
        let title = calculator_strings_in(self.lang).mode_math_notes.to_string();
        crate::tracker::spawn_open_notes(NotesMessage::CreateQuickNote { title, body });
    }

    fn current_expr_for_notes(&self) -> String {
        let labels = FnLabels::for_language(self.lang);
        let expr = self
            .engine
            .last_expr_display
            .clone()
            .unwrap_or_else(|| {
                self.engine
                    .expr
                    .format_plain(self.lang, self.prefs.thousands_separator, &labels)
            });
        if expr.trim().is_empty() {
            String::new()
        } else {
            format!("{expr} =")
        }
    }

    fn toggle_convert(&mut self, ctx: &mut CalcHostCtx<'_>) {
        if self.engine.mode == CalcMode::Programmer {
            self.engine.mode = CalcMode::Basic;
            self.prefs.mode = CalcMode::Basic;
            self.mode_spring.snap(0.0);
        }
        let next = !self.engine.convert.enabled;
        self.engine.convert.enabled = next;
        self.prefs.convert_enabled = next;
        if next {
            if self.engine.rpn_enabled {
                self.engine.set_rpn_enabled(false);
                self.prefs.rpn_enabled = false;
            }
            let cur_val = self.engine.current_value();
            self.engine
                .convert
                .seed_from_tokens(self.engine.expr.tokens(), cur_val);
            self.ensure_currency_rates(false, ctx.wake);
        }
        self.hovered = None;
        self.pressed = None;
        self.display_scroll_px = 0.0;
        self.scene.release_glass();
        self.recompute_layout();
        ctx.request_full_redraw();
        self.save_prefs();
    }

    fn toggle_binary_panel(&mut self, ctx: &mut CalcHostCtx<'_>) {
        if self.engine.mode != CalcMode::Programmer {
            return;
        }
        let next = !self.engine.programmer.show_binary;
        self.engine.programmer.show_binary = next;
        self.prefs.prog_show_binary = next;
        self.scene.release_glass();
        self.recompute_layout();
        ctx.request_full_redraw();
        self.save_prefs();
    }

    fn trigger_prog_key(&mut self, key: ProgKey, ctx: &mut CalcHostCtx<'_>) {
        if !key.is_enabled(self.engine.programmer.base) {
            return;
        }
        let p = &mut self.engine.programmer;
        match key {
            ProgKey::Op(op) => p.input_binary(op),
            ProgKey::Digit(d) => p.input_digit(d),
            ProgKey::Backspace => p.backspace(),
            ProgKey::Clear => {
                if p.clear_button_is_ac() {
                    p.clear_all();
                } else {
                    p.clear_entry();
                }
            }
            ProgKey::LParen => p.input_lparen(),
            ProgKey::RParen => p.input_rparen(),
            ProgKey::ShiftLeft1 => p.op_shift_left_1(),
            ProgKey::ShiftRight1 => p.op_shift_right_1(),
            ProgKey::RotateLeft => p.op_rotate_left(),
            ProgKey::RotateRight => p.op_rotate_right(),
            ProgKey::TwosComp => p.op_twos_complement(),
            ProgKey::OnesComp => p.op_ones_complement(),
            ProgKey::ByteFlip => p.op_byte_flip(),
            ProgKey::WordFlip => p.op_word_flip(),
            ProgKey::AppendFF => p.op_append_ff(),
            ProgKey::Append00 => p.op_append_00(),
            ProgKey::Equals => {
                let _ = p.evaluate();
            }
        }
        self.display_scroll_px = 0.0;
        ctx.request_full_redraw();
    }

    fn clear_tooltip(&mut self) -> bool {
        let was_shown = self.tooltip_shown;
        self.tooltip_key = None;
        self.tooltip_due_at = None;
        self.tooltip_shown = false;
        was_shown
    }

    fn set_mode(&mut self, mode: CalcMode, ctx: &mut CalcHostCtx<'_>) {
        if self.engine.mode == mode {
            return;
        }
        let was_prog = self.engine.mode == CalcMode::Programmer;
        self.engine.mode = mode;
        self.prefs.mode = mode;
        if mode != CalcMode::Scientific {
            self.engine.set_second_layer(false);
            self.shift_held_second = false;
        }
        if mode == CalcMode::Programmer {
            if self.engine.rpn_enabled {
                self.engine.set_rpn_enabled(false);
                self.prefs.rpn_enabled = false;
            }
            if self.engine.convert.enabled {
                self.engine.convert.enabled = false;
                self.prefs.convert_enabled = false;
            }
        }
        self.hovered = None;
        self.pressed = None;
        self.kb_focus = None;
        self.display_scroll_px = 0.0;
        self.clear_tooltip();
        if mode == CalcMode::Programmer {
            self.mode_spring.snap(0.0);
            self.scene.release_glass();
            self.recompute_layout();
            ctx.request_full_redraw();
        } else {
            let target = if mode == CalcMode::Scientific { 1.0 } else { 0.0 };
            self.mode_spring.set_target(target);
            if self.reduced_motion || was_prog {
                self.mode_spring.snap(target);
                self.scene.release_glass();
                self.recompute_layout();
                ctx.request_full_redraw();
            } else {
                self.last_step = Some(Instant::now());
                ctx.request_animation();
            }
        }
        self.save_prefs();
    }

    fn toggle_rpn(&mut self, ctx: &mut CalcHostCtx<'_>) {
        if self.engine.mode == CalcMode::Programmer || self.prefs.convert_enabled {
            return;
        }
        let next = !self.engine.rpn_enabled;
        self.engine.set_rpn_enabled(next);
        self.prefs.rpn_enabled = next;
        self.hovered = None;
        self.pressed = None;
        self.display_scroll_px = 0.0;
        self.clear_tooltip();
        self.scene.release_glass();
        self.recompute_layout();
        ctx.request_full_redraw();
        self.save_prefs();
    }

    fn trigger_sci_key(&mut self, key: SciKey, ctx: &mut CalcHostCtx<'_>) {
        match key {
            SciKey::Basic(bk) => {
                self.trigger_key(bk, ctx);
                return;
            }
            SciKey::LParen => self.engine.input_lparen(),
            SciKey::RParen => self.engine.input_rparen(),
            SciKey::MemClear => self.engine.memory_clear(),
            SciKey::MemAdd => self.engine.memory_add(),
            SciKey::MemSub => self.engine.memory_sub(),
            SciKey::MemRecall => self.engine.memory_recall(),
            SciKey::Second => {
                self.shift_held_second = false;
                self.engine.toggle_second_layer();
            }
            SciKey::Square => self.engine.input_postfix(PostfixOp::Square),
            SciKey::Cube => self.engine.input_postfix(PostfixOp::Cube),
            SciKey::Pow => self.engine.input_binary(BinaryOp::Pow),
            SciKey::ExpOrPowY => {
                if self.engine.second_layer {
                    self.engine.input_binary(BinaryOp::Pow);
                } else {
                    self.engine.input_unary(UnaryFn::Exp);
                }
            }
            SciKey::Pow10OrPow2 => {
                if self.engine.second_layer {
                    self.engine.input_unary(UnaryFn::Pow2);
                } else {
                    self.engine.input_unary(UnaryFn::Pow10);
                }
            }
            SciKey::Reciprocal => self.engine.input_unary(UnaryFn::Reciprocal),
            SciKey::Sqrt => self.engine.input_unary(UnaryFn::Sqrt),
            SciKey::Cbrt => self.engine.input_unary(UnaryFn::Cbrt),
            SciKey::YRoot => self.engine.input_binary(BinaryOp::YRoot),
            SciKey::LnOrLogY => {
                if self.engine.second_layer {
                    self.engine.input_binary(BinaryOp::LogBase);
                } else {
                    self.engine.input_unary(UnaryFn::Ln);
                }
            }
            SciKey::Log10OrLog2 => {
                if self.engine.second_layer {
                    self.engine.input_unary(UnaryFn::Log2);
                } else {
                    self.engine.input_unary(UnaryFn::Log10);
                }
            }
            SciKey::Factorial => self.engine.input_postfix(PostfixOp::Factorial),
            SciKey::Sin => self.engine.input_unary(if self.engine.second_layer {
                UnaryFn::Asin
            } else {
                UnaryFn::Sin
            }),
            SciKey::Cos => self.engine.input_unary(if self.engine.second_layer {
                UnaryFn::Acos
            } else {
                UnaryFn::Cos
            }),
            SciKey::Tan => self.engine.input_unary(if self.engine.second_layer {
                UnaryFn::Atan
            } else {
                UnaryFn::Tan
            }),
            SciKey::ConstE => self.engine.input_constant(ConstKind::E),
            SciKey::Ee => self.engine.input_binary(BinaryOp::Ee),
            SciKey::Rand => {
                let _ = self.engine.input_random();
            }
            SciKey::Sinh => self.engine.input_unary(if self.engine.second_layer {
                UnaryFn::Asinh
            } else {
                UnaryFn::Sinh
            }),
            SciKey::Cosh => self.engine.input_unary(if self.engine.second_layer {
                UnaryFn::Acosh
            } else {
                UnaryFn::Cosh
            }),
            SciKey::Tanh => self.engine.input_unary(if self.engine.second_layer {
                UnaryFn::Atanh
            } else {
                UnaryFn::Tanh
            }),
            SciKey::ConstPi => self.engine.input_constant(ConstKind::Pi),
            SciKey::AngleToggle => {
                self.engine.toggle_angle_unit();
                self.prefs.angle_unit = self.engine.angle_unit;
                self.save_prefs();
            }
        }
        self.display_scroll_px = 0.0;
        self.recompute_layout();
        ctx.request_full_redraw();
    }

    fn set_history_open(&mut self, open: bool, ctx: &mut CalcHostCtx<'_>) {
        if self.prefs.history_open == open {
            return;
        }
        self.prefs.history_open = open;
        self.hovered = None;
        self.pressed = None;
        if open {
            self.ensure_history_loaded();
            self.ensure_wallpaper_probe(ctx.wake);
            self.sidebar_spring.set_target(1.0);
        } else {
            self.sidebar_spring.set_target(0.0);
            self.release_sidebar_resources();
        }
        if self.reduced_motion {
            self.sidebar_spring.snap(if open { 1.0 } else { 0.0 });
            self.recompute_layout();
            ctx.request_full_redraw();
        } else {
            self.last_step = Some(Instant::now());
            ctx.request_animation();
        }
        self.save_prefs();
    }

    fn trigger_key(&mut self, key: BasicKey, ctx: &mut CalcHostCtx<'_>) {
        if self.engine.convert.enabled && self.engine.mode != CalcMode::Programmer {
            let expr = self.engine.convert.active_expr_mut();
            match key {
                BasicKey::Digit(d) => {
                    expr.strip_leading_zero_if_lone();
                    let _ = expr.push(calc_core::Token::Digit(d));
                }
                BasicKey::Decimal => {
                    if !expr.current_number_has_dot() {
                        if !matches!(expr.tokens().last(), Some(calc_core::Token::Digit(_))) {
                            let _ = expr.push(calc_core::Token::Digit(0));
                        }
                        let _ = expr.push(calc_core::Token::Dot);
                    }
                }
                BasicKey::Add => {
                    let _ = expr.push(calc_core::Token::Bin(BinaryOp::Add));
                }
                BasicKey::Subtract => {
                    let _ = expr.push(calc_core::Token::Bin(BinaryOp::Sub));
                }
                BasicKey::Multiply => {
                    let _ = expr.push(calc_core::Token::Bin(BinaryOp::Mul));
                }
                BasicKey::Divide => {
                    let _ = expr.push(calc_core::Token::Bin(BinaryOp::Div));
                }
                BasicKey::Percent => {
                    let _ = expr.push(calc_core::Token::Post(PostfixOp::Percent));
                }
                BasicKey::Negate => {
                    let v = expr.evaluate(self.engine.angle_unit).value;
                    if v.is_finite() {
                        expr.set_from_decimal(v.negate());
                    }
                }
                BasicKey::Backspace => {
                    let _ = expr.pop();
                }
                BasicKey::Clear => expr.clear(),
                BasicKey::Equals => {
                    let v = expr.evaluate(self.engine.angle_unit).value;
                    if v.is_finite() {
                        expr.set_from_decimal(v);
                    }
                }
            }
            self.buttons.kick(key);
            self.display_scroll_px = 0.0;
            ctx.request_animation();
            ctx.request_full_redraw();
            return;
        }
        let labels = FnLabels::for_language(self.lang);
        match key {
            BasicKey::Digit(d) => self.engine.input_digit(d),
            BasicKey::Decimal => self.engine.input_decimal_point(),
            BasicKey::Add => self.engine.input_binary(BinaryOp::Add),
            BasicKey::Subtract => self.engine.input_binary(BinaryOp::Sub),
            BasicKey::Multiply => self.engine.input_binary(BinaryOp::Mul),
            BasicKey::Divide => self.engine.input_binary(BinaryOp::Div),
            BasicKey::Percent => self.engine.input_postfix(PostfixOp::Percent),
            BasicKey::Negate => self.engine.toggle_sign(),
            BasicKey::Backspace => self.engine.backspace(),
            BasicKey::Clear => {
                if self.engine.clear_button_is_ac() {
                    self.engine.clear_all();
                } else {
                    self.engine.clear_entry();
                }
            }
            BasicKey::Equals => {
                self.ensure_history_loaded();
                let _ = self.engine.evaluate(
                    unix_now_s(),
                    self.lang,
                    self.prefs.thousands_separator,
                    &labels,
                );
                self.selected_history = self.engine.history.entries().first().map(|e| e.id);
                self.history_dirty_at = Some(Instant::now());
                self.display_scroll_px = 0.0;
            }
        }
        self.buttons.kick(key);
        self.recompute_layout();
        ctx.request_animation();
        ctx.request_full_redraw();
    }

    fn copy_result(&mut self) {
        if self.engine.mode == CalcMode::Programmer {
            let text = self.engine.programmer.format_in_base(
                self.engine.programmer.base,
                self.lang,
                self.prefs.thousands_separator,
            );
            SystemClipboard.set_text(&text);
            return;
        }
        let labels = FnLabels::for_language(self.lang);
        let text = self.engine.copy_result_text(
            self.lang,
            self.prefs.thousands_separator,
            self.prefs.decimal_places,
            &labels,
        );
        SystemClipboard.set_text(&text);
    }

    fn copy_expression(&mut self) {
        let labels = FnLabels::for_language(self.lang);
        let text = self
            .engine
            .last_expr_display
            .clone()
            .unwrap_or_else(|| self.engine.expr.format_plain(self.lang, self.prefs.thousands_separator, &labels));
        SystemClipboard.set_text(&text);
    }

    fn paste_from_clipboard(&mut self, ctx: &mut CalcHostCtx<'_>) {
        if let Some(raw) = SystemClipboard.text() {
            let ok = if self.engine.mode == CalcMode::Programmer {
                self.engine.programmer.paste_text(&raw)
            } else {
                self.engine.paste_text(&raw, self.lang)
            };
            if ok {
                self.display_scroll_px = 0.0;
                ctx.request_full_redraw();
            }
        }
    }

    fn drain_ipc(&mut self, ctx: &mut CalcHostCtx<'_>) {
        while let Ok(msg) = self.ipc_rx.try_recv() {
            match msg {
                CalculatorMessage::Focus => ctx.focus(),
                CalculatorMessage::OpenExpression { expr } => {
                    if self.engine.paste_text(&expr, self.lang) {
                        self.display_scroll_px = 0.0;
                        ctx.request_full_redraw();
                    }
                    ctx.focus();
                }
                CalculatorMessage::SetMode { mode } => match mode {
                    CalculatorMode::Basic => self.set_mode(CalcMode::Basic, ctx),
                    CalculatorMode::Scientific => self.set_mode(CalcMode::Scientific, ctx),
                    CalculatorMode::Programmer => self.set_mode(CalcMode::Programmer, ctx),
                },
                CalculatorMessage::AppearanceChanged { appearance } => {
                    self.appearance = appearance;
                    self.lang = appearance.menu_bar.language.resolve(system_ui_language());
                    let reduced = system_prefers_reduced_motion() || appearance.reduce_motion;
                    self.reduced_motion = reduced;
                    self.buttons.set_reduced_motion(reduced);
                    self.sidebar_physics.set_reduced_motion(reduced);
                    self.scene.release_glass();
                    self.recompute_layout();
                    ctx.request_full_redraw();
                }
                CalculatorMessage::Close => {
                    self.flush_history_if_due(true);
                    self.save_prefs();
                    ctx.request_quit();
                }
            }
        }
    }

    fn process_pending_modal(&mut self, ctx: &mut CalcHostCtx<'_>) {
        let Some(action) = self.pending_modal.take() else {
            return;
        };
        let mon = monitor_metrics_at(self.window_rect).screen_rect;
        let theme = self.dock_theme();
        let t = calculator_strings_in(self.lang);
        let palette = CalcPalette::for_theme(self.tokens().dark, self.tokens().blue);
        self.modal_open = true;
        ctx.request_full_redraw();

        match action.kind {
            PendingModalKind::ModeMenu => {
                let anchor = (
                    self.window_rect.x + self.layout.mode_btn.x.round() as i32,
                    self.window_rect.y + self.layout.mode_btn.bottom().round() as i32 + 4,
                );
                let entries = mode_menu_entries(
                    self.lang,
                    self.engine.mode,
                    self.prefs.convert_enabled,
                    self.engine.rpn_enabled,
                );
                match open_calc_menu(anchor, mon, &theme, self.scale, &entries) {
                    Some(CMD_MODE_BASIC) => self.set_mode(CalcMode::Basic, ctx),
                    Some(CMD_MODE_SCIENTIFIC) => self.set_mode(CalcMode::Scientific, ctx),
                    Some(CMD_MODE_PROGRAMMER) => self.set_mode(CalcMode::Programmer, ctx),
                    Some(CMD_TOGGLE_CONVERT) => self.toggle_convert(ctx),
                    Some(CMD_MATH_NOTES) => self.open_math_notes(self.current_expr_for_notes()),
                    Some(CMD_TOGGLE_RPN) => self.toggle_rpn(ctx),
                    _ => {}
                }
            }
            PendingModalKind::ConvertCategoryMenu => {
                if let Some(cl) = &self.layout.convert {
                    let anchor = (
                        self.window_rect.x + cl.category_btn.x.round() as i32,
                        self.window_rect.y + cl.category_btn.bottom().round() as i32 + 4,
                    );
                    let entries = convert_category_entries(self.lang, self.engine.convert.category);
                    match open_calc_menu(anchor, mon, &theme, self.scale, &entries) {
                        Some(CMD_CONV_REFRESH) => self.ensure_currency_rates(true, ctx.wake),
                        Some(id) if (CMD_CONV_CAT_BASE..CMD_CONV_CAT_BASE + 15).contains(&id) => {
                            let cat = UnitCategory::from_index((id - CMD_CONV_CAT_BASE) as u8);
                            self.engine.convert.set_category(cat);
                            self.prefs.convert_category = cat.index();
                            self.prefs.convert_from = self.engine.convert.from_unit as u8;
                            self.prefs.convert_to = self.engine.convert.to_unit as u8;
                            self.ensure_currency_rates(false, ctx.wake);
                            self.save_prefs();
                        }
                        _ => {}
                    }
                }
            }
            PendingModalKind::ConvertUnitMenu { is_from } => {
                if let Some(cl) = &self.layout.convert {
                    let btn = if is_from { cl.from_unit_btn } else { cl.to_unit_btn };
                    let active_idx = if is_from {
                        self.engine.convert.from_unit
                    } else {
                        self.engine.convert.to_unit
                    };
                    let anchor = (
                        self.window_rect.x + btn.x.round() as i32,
                        self.window_rect.y + btn.bottom().round() as i32 + 4,
                    );
                    let entries = convert_unit_entries(self.engine.convert.category, active_idx);
                    if let Some(id) = open_calc_menu(anchor, mon, &theme, self.scale, &entries)
                        && id >= CMD_CONV_UNIT_BASE
                    {
                        let idx = (id - CMD_CONV_UNIT_BASE) as usize;
                        if is_from {
                            self.engine.convert.set_from_unit(idx);
                            self.prefs.convert_from = self.engine.convert.from_unit as u8;
                        } else {
                            self.engine.convert.set_to_unit(idx);
                            self.prefs.convert_to = self.engine.convert.to_unit as u8;
                        }
                        self.save_prefs();
                    }
                }
            }
            PendingModalKind::OverflowMenu => {
                let rect = self.layout.overflow_btn.unwrap_or(self.layout.sidebar_btn);
                let anchor = (
                    self.window_rect.x + rect.x.round() as i32,
                    self.window_rect.y + rect.bottom().round() as i32 + 4,
                );
                let entries = overflow_menu_entries(self.lang, !self.engine.history.is_empty());
                match open_calc_menu(anchor, mon, &theme, self.scale, &entries) {
                    Some(CMD_OVERFLOW_HISTORY) => self.set_history_open(!self.prefs.history_open, ctx),
                    Some(CMD_OVERFLOW_CLEAR_ALL) if !self.engine.history.is_empty() => {
                        self.pending_modal = Some(PendingAction {
                            kind: PendingModalKind::ConfirmClearAll,
                        });
                    }
                    _ => {}
                }
            }
            PendingModalKind::HistoryMenu { id, anchor } => {
                let entries = history_context_entries(self.lang);
                match open_calc_menu(anchor, mon, &theme, self.scale, &entries) {
                    Some(CMD_HIST_COPY_EXPR) => {
                        if let Some(entry) = self.engine.history.get(id) {
                            SystemClipboard.set_text(&entry.expr_plain);
                        }
                    }
                    Some(CMD_HIST_COPY_RESULT) => {
                        if let Some(entry) = self.engine.history.get(id)
                            && let Some(full) = entry.full_result(self.lang, self.prefs.thousands_separator)
                        {
                            SystemClipboard.set_text(&full);
                        }
                    }
                    Some(CMD_HIST_SEND_NOTES) => {
                        if let Some(entry) = self.engine.history.get(id) {
                            let body = format!("{} =", entry.expr_plain);
                            self.open_math_notes(body);
                        }
                    }
                    Some(CMD_HIST_DELETE) => {
                        self.pending_modal = Some(PendingAction {
                            kind: PendingModalKind::ConfirmDeleteOne { id },
                        });
                    }
                    _ => {}
                }
            }
            PendingModalKind::ConfirmDeleteOne { id } => {
                let confirmed = show_confirm_dialog_styled(
                    self.window_rect,
                    &theme,
                    self.scale,
                    t.delete_one_title,
                    t.delete_body,
                    t.delete_confirm,
                    t.cancel,
                    palette.alert_accent,
                    GlassBackdropContext::default(),
                );
                if confirmed && self.engine.history.remove(id) {
                    self.selected_history = self.engine.history.entries().first().map(|e| e.id);
                    self.history_dirty_at = Some(Instant::now());
                    self.recompute_layout();
                }
            }
            PendingModalKind::ConfirmClearAll => {
                let confirmed = show_confirm_dialog_styled(
                    self.window_rect,
                    &theme,
                    self.scale,
                    t.delete_all_title,
                    t.delete_body,
                    t.delete_confirm,
                    t.cancel,
                    palette.alert_accent,
                    GlassBackdropContext::default(),
                );
                if confirmed {
                    self.engine.history.clear();
                    self.selected_history = None;
                    self.history_scroll_px = 0.0;
                    self.history_dirty_at = Some(Instant::now());
                    self.recompute_layout();
                }
            }
            PendingModalKind::ExportHistory => {
                if let Some(path) = pick_save_path(
                    &[(t.export_filter_txt, "*.txt")],
                    Some("txt"),
                    Some("calculator-history.txt"),
                ) {
                    let mut out = String::new();
                    for entry in self.engine.history.entries() {
                        if let Some(res) = entry.full_result(self.lang, self.prefs.thousands_separator)
                        {
                            out.push_str(&entry.expr_plain);
                            out.push_str(" = ");
                            out.push_str(&res);
                            out.push('\n');
                        }
                    }
                    let _ = std::fs::write(path, out);
                }
            }
            PendingModalKind::ShowShortcuts => {
                show_info_card_dialog(
                    mon,
                    &theme,
                    self.scale,
                    t.shortcuts_title.to_string(),
                    shortcut_card_lines(self.lang),
                    self.lang,
                    GlassBackdropContext::default(),
                );
            }
            PendingModalKind::ShowAbout => {
                show_info_card_dialog(
                    mon,
                    &theme,
                    self.scale,
                    t.about_calc.to_string(),
                    vec![(t.app_name.to_string(), env!("CARGO_PKG_VERSION").to_string())],
                    self.lang,
                    GlassBackdropContext::default(),
                );
            }
        }

        self.modal_open = false;
        self.hovered = None;
        self.pressed = None;
        ctx.request_full_redraw();
        if self.pending_modal.is_some() {
            ctx.wake.wake();
        }
    }

    fn activate_hit(&mut self, hit: CalcHit, ctx: &mut CalcHostCtx<'_>) {
        match hit {
            CalcHit::Close => {
                self.flush_history_if_due(true);
                self.save_prefs();
                ctx.request_quit();
            }
            CalcHit::Minimize => ctx.minimize(),
            CalcHit::Maximize => {}
            CalcHit::SidebarToggle => self.set_history_open(!self.prefs.history_open, ctx),
            CalcHit::Trash => {
                if !self.engine.history.is_empty() {
                    self.pending_modal = Some(PendingAction {
                        kind: PendingModalKind::ConfirmClearAll,
                    });
                    ctx.wake.wake();
                }
            }
            CalcHit::Overflow => {
                self.pending_modal = Some(PendingAction {
                    kind: PendingModalKind::OverflowMenu,
                });
                ctx.wake.wake();
            }
            CalcHit::ModeButton => {
                self.pending_modal = Some(PendingAction {
                    kind: PendingModalKind::ModeMenu,
                });
                ctx.wake.wake();
            }
            CalcHit::Key(k) => self.trigger_key(k, ctx),
            CalcHit::SciKey(k) => self.trigger_sci_key(k, ctx),
            CalcHit::RpnPill(pill) => {
                match pill {
                    RpnPill::SwapXY => self.engine.rpn_swap_xy(),
                    RpnPill::RollDown => self.engine.rpn_roll_down(),
                    RpnPill::Drop => self.engine.rpn_drop(),
                }
                self.display_scroll_px = 0.0;
                ctx.request_full_redraw();
            }
            CalcHit::HistoryRow(id) => {
                self.selected_history = Some(id);
                if self.engine.restore_history(id) {
                    self.display_scroll_px = 0.0;
                    ctx.request_full_redraw();
                }
            }
            CalcHit::ProgKey(k) => self.trigger_prog_key(k, ctx),
            CalcHit::ProgBase(b) => {
                self.engine.programmer.set_base(b);
                self.prefs.prog_base = b;
                self.display_scroll_px = 0.0;
                self.save_prefs();
                ctx.request_full_redraw();
            }
            CalcHit::ProgToggle(tog) => {
                match tog {
                    ProgToggle::Not => self.engine.programmer.op_not(),
                    ProgToggle::Negate => self.engine.programmer.toggle_sign(),
                    ProgToggle::WordSize => {
                        self.engine.programmer.cycle_word_size();
                        self.prefs.prog_word_size = self.engine.programmer.word_size;
                        self.save_prefs();
                    }
                    ProgToggle::Signed => {
                        let next = !self.engine.programmer.signed;
                        self.engine.programmer.set_signed(next);
                        self.prefs.prog_signed = next;
                        self.save_prefs();
                    }
                    ProgToggle::CharView => {
                        self.engine.programmer.cycle_char_view();
                        self.prefs.prog_char_view = self.engine.programmer.char_view;
                        self.save_prefs();
                    }
                    ProgToggle::BinaryPanel => {
                        self.toggle_binary_panel(ctx);
                        return;
                    }
                }
                self.display_scroll_px = 0.0;
                ctx.request_full_redraw();
            }
            CalcHit::ProgBit(bit) => {
                self.engine.programmer.toggle_bit(bit);
                self.display_scroll_px = 0.0;
                ctx.request_full_redraw();
            }
            CalcHit::ConvertCategory => {
                self.pending_modal = Some(PendingAction {
                    kind: PendingModalKind::ConvertCategoryMenu,
                });
                ctx.wake.wake();
            }
            CalcHit::ConvertFromUnit => {
                self.pending_modal = Some(PendingAction {
                    kind: PendingModalKind::ConvertUnitMenu { is_from: true },
                });
                ctx.wake.wake();
            }
            CalcHit::ConvertToUnit => {
                self.pending_modal = Some(PendingAction {
                    kind: PendingModalKind::ConvertUnitMenu { is_from: false },
                });
                ctx.wake.wake();
            }
            CalcHit::ConvertFromField => {
                self.engine.convert.set_active_field(ConvertField::From, self.engine.angle_unit);
                ctx.request_full_redraw();
            }
            CalcHit::ConvertToField => {
                self.engine.convert.set_active_field(ConvertField::To, self.engine.angle_unit);
                ctx.request_full_redraw();
            }
            CalcHit::ConvertSwap => {
                self.engine.convert.swap_units();
                self.prefs.convert_from = self.engine.convert.from_unit as u8;
                self.prefs.convert_to = self.engine.convert.to_unit as u8;
                self.save_prefs();
                ctx.request_full_redraw();
            }
            CalcHit::Display => {}
        }
    }
}

impl CalcHostHandler for CalculatorApp {
    fn dpi_scale(&self) -> f32 {
        self.scale
    }

    fn body_dip(&self) -> (f32, f32) {
        (self.layout.body_w_dip, self.layout.body_h_dip)
    }

    fn set_dpi_scale(&mut self, scale: f32) {
        if (self.scale - scale).abs() > 1e-3 {
            self.scale = scale;
            self.scene.release_glass();
            self.recompute_layout();
        }
    }

    fn set_window_rect(&mut self, body_screen: ScreenRect) {
        self.window_rect = body_screen;
        self.scene.release_glass();
    }

    fn on_wake(&mut self, ctx: &mut CalcHostCtx<'_>) {
        if self.ipc_server.is_none() {
            self.ipc_server = CalculatorIpcServer::start(self.ipc_tx.clone(), ctx.wake);
        }
        self.drain_ipc(ctx);
        self.drain_rates(ctx);
        self.flush_history_if_due(false);
        self.process_pending_modal(ctx);
        ctx.request_redraw();
    }

    fn on_pointer_move(&mut self, x: f32, y: f32, ctx: &mut CalcHostCtx<'_>) {
        if let Some((start_x, start_scroll)) = self.display_drag_start {
            self.display_scroll_px = (start_scroll + (x - start_x)).max(0.0);
            ctx.request_full_redraw();
            return;
        }
        let prev_hover = self.hovered;
        let hit = self.layout.hit_test(x, y);
        self.hovered = hit;

        self.chrome.capabilities = CalcLayout::capabilities(self.modal_open);
        let chrome_changed = self.chrome.on_pointer_move(&self.layout.traffic_lights, x, y);
        let key_hover = match hit {
            Some(CalcHit::Key(k)) => Some(k),
            _ => None,
        };
        let btn_anim = self.buttons.set_hovered(key_hover);
        let row_hover = match hit {
            Some(CalcHit::HistoryRow(id)) => Some(id),
            _ => None,
        };
        let sb_anim = self.sidebar_physics.set_hovered(row_hover);

        let tip_key = match hit {
            Some(CalcHit::SciKey(sk))
                if sk.tooltip(self.engine.second_layer, self.lang).is_some() =>
            {
                Some(sk)
            }
            _ => None,
        };
        let mut tip_cleared = false;
        if tip_key != self.tooltip_key {
            tip_cleared = self.clear_tooltip();
            if let Some(sk) = tip_key {
                self.tooltip_key = Some(sk);
                self.tooltip_due_at = Some(Instant::now() + TOOLTIP_DELAY);
            }
        }

        if btn_anim || sb_anim {
            self.last_step = Some(Instant::now());
            ctx.request_animation();
        } else if prev_hover != hit || chrome_changed || tip_cleared {
            ctx.request_full_redraw();
        }
    }

    fn on_pointer_down(&mut self, x: f32, y: f32, button: CalcMouseButton, ctx: &mut CalcHostCtx<'_>) {
        if self.modal_open {
            return;
        }
        let _ = self.clear_tooltip();
        let hit = self.layout.hit_test(x, y);
        if button == CalcMouseButton::Right {
            if let Some(CalcHit::HistoryRow(id)) = hit {
                self.selected_history = Some(id);
                let anchor = (
                    self.window_rect.x + x.round() as i32,
                    self.window_rect.y + y.round() as i32,
                );
                self.pending_modal = Some(PendingAction {
                    kind: PendingModalKind::HistoryMenu { id, anchor },
                });
                ctx.wake.wake();
            }
            return;
        }

        if hit == Some(CalcHit::Display) {
            self.display_drag_start = Some((x, self.display_scroll_px));
            ctx.set_capture();
            return;
        }

        self.pressed = hit;
        self.chrome.capabilities = CalcLayout::capabilities(self.modal_open);
        let _ = self.chrome.on_pointer_down(&self.layout.traffic_lights, x, y);
        if let Some(CalcHit::Key(k)) = hit {
            let _ = self.buttons.set_pressed(Some(k));
            self.last_step = Some(Instant::now());
            ctx.request_animation();
        } else if hit.is_some() {
            ctx.request_full_redraw();
        }
        ctx.set_capture();
    }

    fn on_pointer_up(&mut self, x: f32, y: f32, button: CalcMouseButton, ctx: &mut CalcHostCtx<'_>) {
        if button != CalcMouseButton::Left {
            return;
        }
        if self.display_drag_start.take().is_some() {
            ctx.release_capture();
            return;
        }
        let pressed = self.pressed.take();
        let _ = self.buttons.set_pressed(None);
        ctx.release_capture();

        self.chrome.capabilities = CalcLayout::capabilities(self.modal_open);
        let upd = self.chrome.on_pointer_up(&self.layout.traffic_lights, x, y);
        match upd.action {
            Some(ChromeAction::Close) => {
                self.flush_history_if_due(true);
                self.save_prefs();
                ctx.request_quit();
                return;
            }
            Some(ChromeAction::Minimize) => {
                ctx.minimize();
                return;
            }
            _ => {}
        }

        let released = self.layout.hit_test(x, y);
        if let Some(hit) = pressed
            && released == Some(hit)
            && !matches!(hit, CalcHit::Close | CalcHit::Minimize | CalcHit::Maximize)
        {
            self.activate_hit(hit, ctx);
        } else {
            ctx.request_full_redraw();
        }
    }

    fn on_pointer_leave(&mut self, ctx: &mut CalcHostCtx<'_>) {
        self.hovered = None;
        let tip_cleared = self.clear_tooltip();
        let _ = self.buttons.set_hovered(None);
        let _ = self.sidebar_physics.set_hovered(None);
        let _ = self.chrome.on_pointer_leave();
        self.last_step = Some(Instant::now());
        if tip_cleared {
            ctx.request_full_redraw();
        }
        ctx.request_animation();
    }

    fn on_capture_lost(&mut self, ctx: &mut CalcHostCtx<'_>) {
        self.pressed = None;
        self.display_drag_start = None;
        let _ = self.buttons.set_pressed(None);
        ctx.request_full_redraw();
    }

    fn on_wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32, ctx: &mut CalcHostCtx<'_>) {
        let mods = current_modifiers();
        if self.layout.sidebar_list_rect.is_some_and(|r| r.contains(x, y)) {
            let delta = -dy * WHEEL_STEP_DIP * self.scale;
            let next = (self.history_scroll_px + delta).clamp(0.0, self.layout.history_max_scroll);
            if (next - self.history_scroll_px).abs() > 0.25 {
                self.history_scroll_px = next;
                self.recompute_layout();
                ctx.request_full_redraw();
            }
        } else if self.layout.primary_display.contains(x, y) {
            let horiz = if dx.abs() > 0.01 { dx } else if mods.shift { dy } else { 0.0 };
            if horiz.abs() > 0.01 {
                self.display_scroll_px = (self.display_scroll_px + horiz * 28.0 * self.scale).max(0.0);
                ctx.request_full_redraw();
            }
        }
    }

    fn on_key_down(&mut self, vk_code: u16, ctx: &mut CalcHostCtx<'_>) -> bool {
        if self.modal_open {
            return false;
        }
        let mods = current_modifiers();

        // Ctrl shortcuts (preserving system Alt+F4 / Alt+Space).
        if mods.ctrl && !mods.alt {
            match vk_code {
                VK_C if mods.shift => {
                    self.copy_expression();
                    return true;
                }
                VK_C => {
                    self.copy_result();
                    return true;
                }
                VK_V => {
                    self.paste_from_clipboard(ctx);
                    return true;
                }
                VK_Z if mods.shift => {
                    if self.engine.redo() {
                        ctx.request_full_redraw();
                    }
                    return true;
                }
                VK_Z => {
                    if self.engine.undo() {
                        ctx.request_full_redraw();
                    }
                    return true;
                }
                VK_Y => {
                    if self.engine.redo() {
                        ctx.request_full_redraw();
                    }
                    return true;
                }
                VK_H => {
                    self.set_history_open(!self.prefs.history_open, ctx);
                    return true;
                }
                VK_T => {
                    self.prefs.always_on_top = !self.prefs.always_on_top;
                    ctx.set_always_on_top(self.prefs.always_on_top);
                    self.save_prefs();
                    return true;
                }
                VK_M => {
                    ctx.minimize();
                    return true;
                }
                VK_W => {
                    self.flush_history_if_due(true);
                    self.save_prefs();
                    ctx.request_quit();
                    return true;
                }
                VK_1 => {
                    self.set_mode(CalcMode::Basic, ctx);
                    return true;
                }
                VK_2 => {
                    self.set_mode(CalcMode::Scientific, ctx);
                    return true;
                }
                VK_3 => {
                    self.set_mode(CalcMode::Programmer, ctx);
                    return true;
                }
                VK_B => {
                    self.toggle_binary_panel(ctx);
                    return true;
                }
                VK_R => {
                    self.toggle_rpn(ctx);
                    return true;
                }
                _ => {}
            }
        }

        // Ctrl+Alt+C toggles the bidirectional Convert overlay; Ctrl+Alt+M opens Math Notes.
        if mods.ctrl && mods.alt && vk_code == VK_C {
            self.toggle_convert(ctx);
            return true;
        }
        if mods.ctrl && mods.alt && vk_code == VK_M {
            self.open_math_notes(self.current_expr_for_notes());
            return true;
        }
        // Preserve Alt+F4 and Alt+Space system shortcuts.
        if mods.alt && vk_code == vk::ESCAPE {
            self.engine.clear_all();
            self.buttons.kick(BasicKey::Clear);
            ctx.request_animation();
            ctx.request_full_redraw();
            return true;
        }
        if mods.alt && vk_code == VK_V {
            self.engine.input_unary(UnaryFn::Sqrt);
            self.display_scroll_px = 0.0;
            ctx.request_full_redraw();
            return true;
        }
        if mods.alt && vk_code == VK_OEM_MINUS {
            self.trigger_key(BasicKey::Negate, ctx);
            return true;
        }
        if mods.alt {
            return false;
        }

        // Holding Shift in Scientific mode previews the `2nd` layer cleanly.
        if vk_code == VK_SHIFT
            && self.engine.mode == CalcMode::Scientific
            && !self.engine.second_layer
        {
            self.shift_held_second = true;
            self.engine.set_second_layer(true);
            ctx.request_full_redraw();
            return false;
        }

        match vk_code {
            vk::TAB => {
                let order = self.layout.tab_order();
                if !order.is_empty() {
                    let next = match self.kb_focus.and_then(|f| order.iter().position(|&x| x == f)) {
                        Some(idx) if mods.shift => (idx + order.len() - 1) % order.len(),
                        Some(idx) => (idx + 1) % order.len(),
                        None => 0,
                    };
                    self.kb_focus = Some(order[next]);
                    ctx.request_full_redraw();
                }
                true
            }
            vk::ENTER => {
                if let Some(focus) = self.kb_focus
                    && !matches!(focus, CalcHit::Key(_))
                {
                    self.activate_hit(focus, ctx);
                } else if self.engine.mode == CalcMode::Programmer {
                    self.trigger_prog_key(ProgKey::Equals, ctx);
                } else {
                    self.trigger_key(BasicKey::Equals, ctx);
                }
                true
            }
            vk::SPACE if self.kb_focus.is_some() => {
                if let Some(focus) = self.kb_focus {
                    self.activate_hit(focus, ctx);
                }
                true
            }
            vk::ESCAPE => {
                if self.kb_focus.take().is_some() {
                    ctx.request_full_redraw();
                } else if self.engine.mode == CalcMode::Programmer {
                    self.trigger_prog_key(ProgKey::Clear, ctx);
                } else {
                    self.trigger_key(BasicKey::Clear, ctx);
                }
                true
            }
            vk::BACKSPACE => {
                if self.engine.mode == CalcMode::Programmer {
                    self.trigger_prog_key(ProgKey::Backspace, ctx);
                } else {
                    self.trigger_key(BasicKey::Backspace, ctx);
                }
                true
            }
            vk::DELETE => {
                if self.prefs.history_open
                    && let Some(id) = self.selected_history
                {
                    self.pending_modal = Some(PendingAction {
                        kind: PendingModalKind::ConfirmDeleteOne { id },
                    });
                    ctx.wake.wake();
                    return true;
                }
                self.trigger_key(BasicKey::Clear, ctx);
                true
            }
            VK_APPS => {
                if self.prefs.history_open
                    && let Some(id) = self.selected_history
                    && let Some(row) = self.layout.history_row_rect(id)
                {
                    let anchor = (
                        self.window_rect.x + row.center_x().round() as i32,
                        self.window_rect.y + row.center_y().round() as i32,
                    );
                    self.pending_modal = Some(PendingAction {
                        kind: PendingModalKind::HistoryMenu { id, anchor },
                    });
                    ctx.wake.wake();
                    return true;
                }
                false
            }
            vk::UP | vk::DOWN if self.prefs.history_open && !self.engine.history.is_empty() => {
                let ids: Vec<u64> = self.engine.history.entries().iter().map(|e| e.id).collect();
                let cur = self
                    .selected_history
                    .and_then(|s| ids.iter().position(|&id| id == s))
                    .unwrap_or(0);
                let next = if vk_code == vk::UP {
                    cur.saturating_sub(1)
                } else {
                    (cur + 1).min(ids.len() - 1)
                };
                self.selected_history = Some(ids[next]);
                self.kb_focus = Some(CalcHit::HistoryRow(ids[next]));
                ctx.request_full_redraw();
                true
            }
            VK_NUMPAD0..=VK_NUMPAD9 => {
                self.trigger_key(BasicKey::Digit((vk_code - VK_NUMPAD0) as u8), ctx);
                true
            }
            VK_ADD => {
                self.trigger_key(BasicKey::Add, ctx);
                true
            }
            VK_SUBTRACT => {
                self.trigger_key(BasicKey::Subtract, ctx);
                true
            }
            VK_MULTIPLY => {
                self.trigger_key(BasicKey::Multiply, ctx);
                true
            }
            VK_DIVIDE => {
                self.trigger_key(BasicKey::Divide, ctx);
                true
            }
            VK_DECIMAL => {
                self.trigger_key(BasicKey::Decimal, ctx);
                true
            }
            _ => false,
        }
    }

    fn on_key_up(&mut self, vk_code: u16, ctx: &mut CalcHostCtx<'_>) {
        if vk_code == VK_SHIFT && self.shift_held_second {
            self.shift_held_second = false;
            self.engine.set_second_layer(false);
            ctx.request_full_redraw();
        }
    }

    fn on_char(&mut self, ch: char, ctx: &mut CalcHostCtx<'_>) -> bool {
        if self.modal_open || current_modifiers().ctrl || current_modifiers().alt {
            return false;
        }
        if self.engine.mode == CalcMode::Programmer {
            match ch {
                '0'..='9' => self.trigger_prog_key(ProgKey::Digit(ch as u8 - b'0'), ctx),
                'a'..='f' => self.trigger_prog_key(ProgKey::Digit(ch as u8 - b'a' + 10), ctx),
                'A'..='F' => self.trigger_prog_key(ProgKey::Digit(ch as u8 - b'A' + 10), ctx),
                '&' => self.trigger_prog_key(ProgKey::Op(ProgOp::And), ctx),
                '|' => self.trigger_prog_key(ProgKey::Op(ProgOp::Or), ctx),
                '~' => {
                    self.engine.programmer.op_not();
                    ctx.request_full_redraw();
                }
                '^' => self.trigger_prog_key(ProgKey::Op(ProgOp::Xor), ctx),
                '<' => self.trigger_prog_key(ProgKey::ShiftLeft1, ctx),
                '>' => self.trigger_prog_key(ProgKey::ShiftRight1, ctx),
                '%' => self.trigger_prog_key(ProgKey::Op(ProgOp::Mod), ctx),
                '(' => self.trigger_prog_key(ProgKey::LParen, ctx),
                ')' => self.trigger_prog_key(ProgKey::RParen, ctx),
                '+' => self.trigger_prog_key(ProgKey::Op(ProgOp::Add), ctx),
                '-' | '−' => self.trigger_prog_key(ProgKey::Op(ProgOp::Sub), ctx),
                '*' | '×' => self.trigger_prog_key(ProgKey::Op(ProgOp::Mul), ctx),
                '/' | '÷' => self.trigger_prog_key(ProgKey::Op(ProgOp::Div), ctx),
                '=' => self.trigger_prog_key(ProgKey::Equals, ctx),
                _ => return false,
            }
            return true;
        }
        match ch {
            '0'..='9' => self.trigger_key(BasicKey::Digit(ch as u8 - b'0'), ctx),
            '.' | ',' => self.trigger_key(BasicKey::Decimal, ctx),
            '+' => self.trigger_key(BasicKey::Add, ctx),
            '-' | '−' => self.trigger_key(BasicKey::Subtract, ctx),
            '*' | '×' => self.trigger_key(BasicKey::Multiply, ctx),
            '/' | '÷' => self.trigger_key(BasicKey::Divide, ctx),
            '%' => self.trigger_key(BasicKey::Percent, ctx),
            '=' => self.trigger_key(BasicKey::Equals, ctx),
            '(' => self.trigger_sci_key(SciKey::LParen, ctx),
            ')' => self.trigger_sci_key(SciKey::RParen, ctx),
            '^' => self.trigger_sci_key(SciKey::Pow, ctx),
            '!' => self.trigger_sci_key(SciKey::Factorial, ctx),
            'p' | 'P' => self.trigger_sci_key(SciKey::ConstPi, ctx),
            'e' => self.trigger_sci_key(SciKey::ConstE, ctx),
            'E' => self.trigger_sci_key(SciKey::Ee, ctx),
            'c' | 'C' => self.trigger_key(BasicKey::Clear, ctx),
            _ => return false,
        }
        true
    }

    fn on_focus(&mut self, focused: bool, ctx: &mut CalcHostCtx<'_>) {
        self.focused = focused;
        if !focused && self.shift_held_second {
            self.shift_held_second = false;
            self.engine.set_second_layer(false);
        }
        if !focused {
            let _ = self.clear_tooltip();
        }
        self.chrome.on_focus_changed(focused);
        ctx.request_full_redraw();
    }

    fn on_minimized(&mut self, minimized: bool, _ctx: &mut CalcHostCtx<'_>) {
        if minimized {
            self.flush_history_if_due(true);
            self.scene.release_glass();
            self.wallpaper = None;
            self.text.clear_caches();
        }
    }

    fn on_settings_changed(&mut self, ctx: &mut CalcHostCtx<'_>) {
        self.os_dark = windows_apps_use_dark_theme();
        let cfg = DockConfig::load_or_create(&dock_config_path()).unwrap_or_default();
        self.appearance = cfg.appearance();
        self.lang = self.appearance.menu_bar.language.resolve(system_ui_language());
        let reduced = system_prefers_reduced_motion() || self.appearance.reduce_motion;
        self.reduced_motion = reduced;
        self.buttons.set_reduced_motion(reduced);
        self.sidebar_physics.set_reduced_motion(reduced);
        self.scene.release_glass();
        self.recompute_layout();
        ctx.request_full_redraw();
    }

    fn on_close_requested(&mut self, _ctx: &mut CalcHostCtx<'_>) -> bool {
        self.flush_history_if_due(true);
        self.save_prefs();
        true
    }

    fn on_idle_release(&mut self) {
        self.flush_history_if_due(true);
        if !self.prefs.history_open {
            self.release_sidebar_resources();
        }
    }

    fn build_app_menus(&mut self) -> Vec<AppMenu> {
        build_app_menus(
            &mut self.menu_actions,
            CalcMenuState {
                lang: self.lang,
                mode: self.engine.mode,
                convert_enabled: self.engine.convert.enabled,
                rpn_enabled: self.engine.rpn_enabled,
                prog_show_binary: self.engine.programmer.show_binary,
                history_open: self.prefs.history_open,
                has_history: !self.engine.history.is_empty(),
                thousands_separator: self.prefs.thousands_separator,
                decimal_places: self.prefs.decimal_places,
                always_on_top: self.prefs.always_on_top,
                modal_open: self.modal_open,
            },
        )
    }

    fn on_menu_command(&mut self, id: u32, ctx: &mut CalcHostCtx<'_>) {
        let Some(action) = self.menu_actions.get(id) else {
            return;
        };
        match action {
            CalcMenuAction::ExportHistory => {
                if !self.engine.history.is_empty() {
                    self.pending_modal = Some(PendingAction {
                        kind: PendingModalKind::ExportHistory,
                    });
                    ctx.wake.wake();
                }
            }
            CalcMenuAction::Close => {
                self.flush_history_if_due(true);
                self.save_prefs();
                ctx.request_quit();
            }
            CalcMenuAction::Undo => {
                if self.engine.undo() {
                    ctx.request_full_redraw();
                }
            }
            CalcMenuAction::Redo => {
                if self.engine.redo() {
                    ctx.request_full_redraw();
                }
            }
            CalcMenuAction::CopyResult => self.copy_result(),
            CalcMenuAction::CopyExpr => self.copy_expression(),
            CalcMenuAction::Paste => self.paste_from_clipboard(ctx),
            CalcMenuAction::Clear => self.trigger_key(BasicKey::Clear, ctx),
            CalcMenuAction::ClearAll => {
                self.engine.clear_all();
                self.buttons.kick(BasicKey::Clear);
                ctx.request_animation();
                ctx.request_full_redraw();
            }
            CalcMenuAction::SetMode(mode) => self.set_mode(mode, ctx),
            CalcMenuAction::ToggleConvert => self.toggle_convert(ctx),
            CalcMenuAction::OpenMathNotes => self.open_math_notes(self.current_expr_for_notes()),
            CalcMenuAction::ToggleHistory => self.set_history_open(!self.prefs.history_open, ctx),
            CalcMenuAction::ToggleRpn => self.toggle_rpn(ctx),
            CalcMenuAction::ToggleBinaryPanel => self.toggle_binary_panel(ctx),
            CalcMenuAction::ToggleThousands => {
                self.prefs.thousands_separator = !self.prefs.thousands_separator;
                self.save_prefs();
                ctx.request_full_redraw();
            }
            CalcMenuAction::SetDecimalPlaces(places) => {
                self.prefs.decimal_places = places.map(|n| n.min(15));
                self.save_prefs();
                ctx.request_full_redraw();
            }
            CalcMenuAction::Minimize => ctx.minimize(),
            CalcMenuAction::ToggleAlwaysOnTop => {
                self.prefs.always_on_top = !self.prefs.always_on_top;
                ctx.set_always_on_top(self.prefs.always_on_top);
                self.save_prefs();
            }
            CalcMenuAction::ShowShortcuts => {
                self.pending_modal = Some(PendingAction {
                    kind: PendingModalKind::ShowShortcuts,
                });
                ctx.wake.wake();
            }
            CalcMenuAction::ShowAbout => {
                self.pending_modal = Some(PendingAction {
                    kind: PendingModalKind::ShowAbout,
                });
                ctx.wake.wake();
            }
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        if !self.tooltip_shown {
            self.tooltip_due_at
        } else {
            None
        }
    }

    fn on_deadline(&mut self, now: Instant, ctx: &mut CalcHostCtx<'_>) {
        if let Some(due) = self.tooltip_due_at
            && !self.tooltip_shown
            && now >= due
        {
            self.tooltip_shown = true;
            ctx.request_full_redraw();
        }
    }

    fn hit_test_body(&self, x: f32, y: f32) -> CalcHitZone {
        if !self.layout.body_rect.contains(x, y) {
            return CalcHitZone::Transparent;
        }
        if self.layout.is_drag_area(x, y) {
            CalcHitZone::Caption
        } else {
            CalcHitZone::Client
        }
    }

    fn cursor_for_body(&self, x: f32, y: f32) -> CalcCursor {
        match self.layout.hit_test(x, y) {
            Some(
                CalcHit::Key(_)
                | CalcHit::SciKey(_)
                | CalcHit::RpnPill(_)
                | CalcHit::ProgBase(_)
                | CalcHit::ConvertCategory
                | CalcHit::ConvertFromUnit
                | CalcHit::ConvertToUnit
                | CalcHit::ConvertSwap
                | CalcHit::SidebarToggle
                | CalcHit::ModeButton
                | CalcHit::Overflow
                | CalcHit::HistoryRow(_),
            ) => CalcCursor::Hand,
            Some(CalcHit::ProgKey(k)) if k.is_enabled(self.engine.programmer.base) => {
                CalcCursor::Hand
            }
            Some(CalcHit::ProgToggle(t))
                if !(t == ProgToggle::Negate && !self.engine.programmer.signed) =>
            {
                CalcCursor::Hand
            }
            Some(CalcHit::ProgBit(bit))
                if u32::from(bit) < self.engine.programmer.word_size.bits() =>
            {
                CalcCursor::Hand
            }
            Some(CalcHit::Trash) if !self.engine.history.is_empty() => CalcCursor::Hand,
            _ => CalcCursor::Arrow,
        }
    }

    fn step_animations(&mut self, now: Instant) -> bool {
        let dt = self
            .last_step
            .replace(now)
            .map_or(1.0 / 120.0, |prev| now.saturating_duration_since(prev).as_secs_f32().clamp(0.001, 0.05));
        let motion = if self.reduced_motion {
            MotionPreference::Reduced
        } else {
            MotionPreference::Full
        };
        let sb_width_moving = self.sidebar_spring.step_with_motion(dt, motion);
        let mode_moving = self.mode_spring.step_with_motion(dt, motion);
        let btn_moving = self.buttons.step(now);
        let row_moving = if let Some(sel) = self.selected_history {
            let idx = HistoryRowIndex {
                layout: &self.layout,
                selected: sel,
            };
            self.sidebar_physics.step(now, &idx)
        } else {
            false
        };
        if sb_width_moving || mode_moving {
            self.scene.release_glass();
            self.recompute_layout();
        }
        let still = sb_width_moving || mode_moving || btn_moving || row_moving;
        if !still {
            self.last_step = None;
        }
        still
    }

    fn take_damage(&mut self, frame_w: i32, frame_h: i32) -> Vec<ScreenRect> {
        vec![ScreenRect::new(0, 0, frame_w, frame_h)]
    }

    fn render_frame(&mut self, canvas: &mut Canvas<'_>, dirty: &[ScreenRect], frame_origin: (f32, f32)) {
        let labels = FnLabels::for_language(self.lang);
        let display = self.engine.display_state(
            self.lang,
            self.prefs.thousands_separator,
            self.prefs.decimal_places,
            &labels,
        );
        let tokens = self.tokens();
        let sb_motion = self.sidebar_physics.motion();
        let sidebar_luma = self.wallpaper.as_ref().and_then(|wp| {
            let card = self.layout.sidebar_card?;
            wp.luminance(ScreenRect::new(
                self.window_rect.x + card.x.round() as i32,
                self.window_rect.y + card.y.round() as i32,
                card.width.round() as i32,
                card.height.round() as i32,
            ))
        });

        let fmt_opts = FormatOptions {
            lang: self.lang,
            use_thousands: self.prefs.thousands_separator,
            max_sig: 12,
            fixed_decimals: self.prefs.decimal_places,
            compact_history: false,
        };
        let (rpn_z_str, rpn_y_str) = if self.engine.rpn_enabled {
            let t = calculator_strings_in(self.lang);
            let (z, y, _) = self.engine.rpn_view();
            let fmt_reg = |v: calc_core::CalcDecimal| {
                v.format(fmt_opts).unwrap_or_else(|| {
                    match v.kind() {
                        calc_core::DecimalKind::Undefined => t.error_undefined,
                        _ => t.error_generic,
                    }
                    .to_string()
                })
            };
            (Some(fmt_reg(z)), Some(fmt_reg(y)))
        } else {
            (None, None)
        };
        let tooltip = if self.tooltip_shown {
            self.tooltip_key.and_then(|sk| {
                let rect = self.layout.sci_keys.iter().find(|k| k.key == sk)?.rect;
                let text = sk.tooltip(self.engine.second_layer, self.lang)?;
                Some((rect, text))
            })
        } else {
            None
        };

        let press_fn = |k: BasicKey| self.buttons.motion(k).press.clamp(0.0, 1.0);
        let hover_fn = |k: BasicKey| self.buttons.motion(k).hover.clamp(0.0, 1.0);
        let view = CalcView {
            layout: &self.layout,
            tokens: &tokens,
            glass: self.appearance.glass,
            lang: self.lang,
            use_thousands: self.prefs.thousands_separator,
            display: &display,
            clear_is_ac: self.engine.clear_button_is_ac(),
            pending_op: self.engine.pending_operator(),
            angle_unit: self.engine.angle_unit,
            second_layer: self.engine.second_layer,
            has_memory: self.engine.has_memory(),
            rpn_z: rpn_z_str.as_deref(),
            rpn_y: rpn_y_str.as_deref(),
            prog: (self.engine.mode == CalcMode::Programmer).then_some(&self.engine.programmer),
            convert: self.engine.convert.enabled.then_some(&self.engine.convert),
            tooltip,
            focused_window: self.focused,
            modal_open: self.modal_open,
            hovered: self.hovered,
            pressed: self.pressed,
            kb_focus: self.kb_focus,
            chrome: &self.chrome,
            entries: self.engine.history.entries(),
            selected_history: self.selected_history,
            hover_pill_y: (sb_motion.hover_alpha > 0.01).then_some(sb_motion.hover_y),
            hover_pill_alpha: sb_motion.hover_alpha,
            selection_pill_y: sb_motion.selection_y,
            display_scroll_px: self.display_scroll_px,
            sidebar_luma,
            key_press_amount: &press_fn,
            key_hover_amount: &hover_fn,
            history_scroll_px: self.history_scroll_px,
        };
        self.scene.draw(canvas, &mut self.text, &view, dirty, frame_origin);
    }
}

/// Launches the zero-D3D11 Mako Calculator window and runs until closed.
pub fn run_calculator_app() -> Result<(), String> {
    let prefs_path = default_calculator_prefs_path();
    let history_path = default_history_path();
    let prefs = load_prefs(&prefs_path);
    let extra_overlay = if prefs.convert_enabled && prefs.mode != CalcMode::Programmer {
        CONVERT_EXTRA_H_DIP
    } else if prefs.rpn_enabled && prefs.mode != CalcMode::Programmer {
        RPN_EXTRA_H_DIP
    } else {
        0.0
    };
    let (pane_w_dip, body_h_dip) = match prefs.mode {
        CalcMode::Programmer => (
            PROG_WIDTH_DIP,
            PROG_HEIGHT_DIP
                + if prefs.prog_show_binary {
                    PROG_BINARY_EXTRA_H_DIP
                } else {
                    0.0
                },
        ),
        CalcMode::Scientific => (SCI_WIDTH_DIP, BASIC_HEIGHT_DIP + extra_overlay),
        CalcMode::Basic => (BASIC_WIDTH_DIP, BASIC_HEIGHT_DIP + extra_overlay),
    };
    let body_w_dip = if prefs.history_open {
        pane_w_dip + SIDEBAR_SPAN_DIP
    } else {
        pane_w_dip
    };
    let (pos, scale) = initial_window_position(prefs.window_pos, body_w_dip, body_h_dip);
    let always_on_top = prefs.always_on_top;
    let app = CalculatorApp::new(prefs, prefs_path, history_path, scale);
    let title = calculator_strings_in(app.lang).app_name;
    run_layered_calc_window(title, pos, always_on_top, app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_constants_match_ascii_and_win32_vk() {
        assert_eq!(VK_1, b'1' as u16);
        assert_eq!(VK_OEM_MINUS, 0xBD);
        assert_eq!(VK_NUMPAD0, 0x60);
        assert_eq!(VK_NUMPAD9, 0x69);
    }
}
