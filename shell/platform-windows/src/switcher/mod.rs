//! Floating Liquid Glass `Alt+Tab` Window Switcher service (macOS-style app switcher).
//!
//! Runs on a dedicated thread with its own fail-safe `WH_KEYBOARD_LL` hook, MRU window tracker,
//! pre-cached `Win32IconProvider`, and interactive `WS_EX_NOACTIVATE` Liquid Glass capsule carved
//! from the Dock's own `MenuShader` + `CaptureSource` (`WDA_NONE`, `0.00%` idle CPU/GPU).

mod key_hook;
mod render;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{
    Language, MruWindowOrder, SwitcherAppEntry, SwitcherPhase, WindowId, WindowInfo,
    WindowSwitcherState,
};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    HWND_TOPMOST, IDC_ARROW, LoadCursorW, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage, WDA_NONE, WM_APP,
    WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN, WM_SETTINGCHANGE, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::alerts::AlertLook;
use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::glass_menu::gpu::{MenuMaterial, MenuShader};
use crate::glass_menu::{HighResTimer, primary_refresh_period};
use crate::icons::{WM_APP_ICON_READY, Win32IconProvider};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_styler::MenuPalette;
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::tracker::ComStaGuard;
use crate::window::DockWakeHandle;
use crate::{primary_monitor_metrics, system_ui_language};

use self::key_hook::{SwitcherKeyAction, SwitcherKeyHook, set_hook_active};
use self::render::{SwitcherLayout, paint_switcher_overlay, switcher_morph_frame};

const WM_SWITCHER_COMMAND: u32 = WM_APP + 70;
pub(crate) const WM_SWITCHER_KEY: u32 = WM_APP + 71;
const WM_MOUSELEAVE: u32 = 0x02A3;
const SPI_SETWORKAREA: usize = 0x2F;
const SWITCHER_PLAIN_BLUR: f32 = 10.0;

/// Window action emitted by the Liquid Glass Switcher for the main Dock thread to execute
/// (reusing Genie restore/minimize and smooth close animations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitcherAction {
    Activate {
        app_id: String,
        window_id: WindowId,
    },
    HideWindows {
        app_id: String,
        windows: Vec<WindowId>,
    },
    CloseWindows {
        windows: Vec<WindowId>,
    },
}

enum Command {
    Windows(Arc<Vec<WindowInfo>>),
    Look(Box<AlertLook>),
    Enabled(bool),
    Quit,
}

/// Handle to the running `Alt+Tab` Window Switcher service thread.
pub struct WindowSwitcherService {
    commands: Sender<Command>,
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl WindowSwitcherService {
    /// Starts the dedicated switcher thread sharing the Dock's live `CaptureSource`.
    pub fn start(
        look: AlertLook,
        capture: Option<CaptureSource>,
        shell_pid: u32,
        initial_windows: Arc<Vec<WindowInfo>>,
        enabled: bool,
        action_tx: Sender<SwitcherAction>,
        dock_wake: DockWakeHandle,
    ) -> Option<Self> {
        let (commands, inbox) = mpsc::channel();
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("mako-window-switcher".into())
            .spawn(move || {
                run_switcher_thread(
                    inbox,
                    look,
                    capture,
                    shell_pid,
                    initial_windows,
                    enabled,
                    action_tx,
                    dock_wake,
                    ready_tx,
                );
            })
            .ok()?;
        let window = ready.recv().ok().filter(|&raw| raw != 0)?;
        Some(Self {
            commands,
            window,
            thread: Some(thread),
        })
    }

    fn send(&self, cmd: Command) {
        if self.commands.send(cmd).is_ok() {
            // SAFETY: Thread-safe wake of our hidden service HWND.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.window as *mut c_void)),
                    WM_SWITCHER_COMMAND,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }

    /// Feeds the latest live window snapshot to keep MRU order and icons hot.
    pub fn update_windows(&self, windows: Arc<Vec<WindowInfo>>) {
        self.send(Command::Windows(windows));
    }

    /// Updates Liquid Glass theme, accent, and language live.
    pub fn set_look(&self, look: AlertLook) {
        self.send(Command::Look(Box::new(look)));
    }

    /// Enables or disables the `Alt+Tab` hook live.
    pub fn set_enabled(&self, enabled: bool) {
        self.send(Command::Enabled(enabled));
    }
}

impl Drop for WindowSwitcherService {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            crate::msg_wait::join_answering_messages(
                thread,
                Instant::now() + Duration::from_secs(2),
            );
        }
    }
}

// ---- Thread-local message queues filled by `service_wnd_proc` & `popup_wnd_proc` -----------

#[derive(Debug, Clone, Copy)]
enum PointerEvent {
    Move(f32, f32),
    Leave,
    LeftClick(f32, f32),
    RightClick,
    Wheel(i32),
}

const WAKE_DISPLAY: u32 = 1;
const WAKE_ICONS: u32 = 2;
const WAKE_LIVE_FRAME: u32 = 4;

thread_local! {
    static WAKE_FLAGS: Cell<u32> = const { Cell::new(0) };
    static KEY_QUEUE: RefCell<Vec<SwitcherKeyAction>> = const { RefCell::new(Vec::new()) };
    static POINTER_QUEUE: RefCell<Vec<PointerEvent>> = const { RefCell::new(Vec::new()) };
    static TRACKING_LEAVE: Cell<bool> = const { Cell::new(false) };
}

fn set_wake(flag: u32) {
    WAKE_FLAGS.with(|f| f.set(f.get() | flag));
}

unsafe extern "system" fn service_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SWITCHER_COMMAND => return LRESULT(0),
        WM_SWITCHER_KEY => {
            if let Some(action) = SwitcherKeyAction::from_wparam(wparam.0) {
                KEY_QUEUE.with(|q| q.borrow_mut().push(action));
            }
            return LRESULT(0);
        }
        WM_APP_ICON_READY => {
            set_wake(WAKE_ICONS);
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE => {
            set_wake(WAKE_DISPLAY);
            return LRESULT(0);
        }
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA => {
            set_wake(WAKE_DISPLAY);
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Standard default processing for hidden service window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_APP_LIVE_FRAME => {
            set_wake(WAKE_LIVE_FRAME);
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            if !TRACKING_LEAVE.with(Cell::get) {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    TRACKING_LEAVE.with(|t| t.set(true));
                }
            }
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::Move(x, y)));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            TRACKING_LEAVE.with(|t| t.set(false));
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::Leave));
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::LeftClick(x, y)));
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::RightClick));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let step = if delta > 0 { -1 } else { 1 };
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::Wheel(step)));
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Standard default processing for switcher overlay window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn ensure_classes() {
    static REG: OnceLock<()> = OnceLock::new();
    REG.get_or_init(|| {
        let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let classes: [(PCWSTR, unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT); 2] =
            [
                (w!("MakoSwitcherService"), service_wnd_proc),
                (w!("MakoSwitcherPopup"), popup_wnd_proc),
            ];
        for (name, proc_fn) in classes {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_fn),
                hInstance: module.into(),
                hCursor: cursor,
                lpszClassName: name,
                ..Default::default()
            };
            let _ = unsafe { RegisterClassExW(&wc) };
        }
    });
}

fn create_service_window() -> Option<HWND> {
    ensure_classes();
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    // SAFETY: Hidden tool window owned by the switcher thread.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("MakoSwitcherService"),
            w!("Mako Window Switcher Service"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )
        .ok()
    }
}

enum SwitcherGlass {
    Shader(Box<MenuShader>),
    Plain(HostBackdrop),
}

struct OwnedSwitcherHwnd(HWND);

impl Drop for OwnedSwitcherHwnd {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
}

struct SwitcherWindow {
    hwnd: HWND,
    glass: SwitcherGlass,
    layout: SwitcherLayout,
    overlay: Vec<u32>,
    mask: Vec<u32>,
    shown: bool,
    // Dropped LAST so `SwitcherGlass` releases its DirectComposition target before `DestroyWindow`.
    _owned_hwnd: OwnedSwitcherHwnd,
}

impl SwitcherWindow {
    fn create(
        layout: SwitcherLayout,
        dcomp: Option<&DCompContext>,
        capture: Option<&CaptureSource>,
        look: &AlertLook,
    ) -> Option<Self> {
        ensure_classes();
        let module = unsafe { GetModuleHandleW(None) }.ok()?;
        let r = layout.win_rect;
        // SAFETY: Interactive topmost popup that never steals focus while Alt is held.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW,
                w!("MakoSwitcherPopup"),
                w!("Mako Window Switcher"),
                WS_POPUP,
                r.x,
                r.y,
                r.width,
                r.height,
                None,
                None,
                Some(module.into()),
                None,
            )
            .ok()?
        };
        let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };

        let shader_glass = dcomp
            .zip(capture)
            .filter(|(_, cap)| cap.uses_dwm_visual() && set_excluded_from_live_preview(hwnd, true))
            .and_then(|(ctx, cap)| match MenuShader::new(ctx, hwnd, r, Some(cap)) {
                Ok(shader) => {
                    if let Some(ready) = shader.waitable_handle() {
                        let _ = unsafe { WaitForSingleObject(ready, 100) };
                    }
                    Some(SwitcherGlass::Shader(Box::new(shader)))
                }
                Err(_) => {
                    set_excluded_from_live_preview(hwnd, false);
                    None
                }
            });

        let glass = shader_glass.or_else(|| {
            let ctx = dcomp?;
            let dxgi = ctx.dxgi_device().ok()?;
            let theme = &look.theme;
            let tint = if theme.mode.is_dark() {
                [0.105, 0.112, 0.132, 0.56]
            } else {
                [0.97, 0.982, 0.996, 0.68]
            };
            HostBackdrop::new_menu(
                hwnd,
                r,
                &dxgi,
                theme.mode,
                tint,
                SWITCHER_PLAIN_BLUR,
                theme.glass.saturation_boost,
                MenuPalette::for_dock_theme(theme).tone_curve,
            )
            .ok()
            .map(SwitcherGlass::Plain)
        });

        let Some(glass) = glass else {
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        };

        let len = (r.width.max(1) as usize) * (r.height.max(1) as usize);
        let mask = match glass {
            SwitcherGlass::Plain(_) => vec![0u32; len],
            SwitcherGlass::Shader(_) => Vec::new(),
        };
        Some(Self {
            hwnd,
            glass,
            layout,
            overlay: vec![0u32; len],
            mask,
            shown: false,
            _owned_hwnd: OwnedSwitcherHwnd(hwnd),
        })
    }

    fn show(&mut self) {
        if !self.shown {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.shown = true;
        }
    }

    fn hide(&mut self) {
        if self.shown {
            TRACKING_LEAVE.with(|t| t.set(false));
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
        }
    }

    fn present(
        &mut self,
        state: &WindowSwitcherState,
        icons: &Win32IconProvider,
        look: &AlertLook,
        lang: Language,
        vsync: bool,
    ) {
        let opacity = state.opacity();
        let morph = switcher_morph_frame(&self.layout, state.morph_progress(), opacity);
        let dark = look.theme.mode.is_dark();
        let accent = xrgb_to_rgb(look.appearance.accent.rgb());
        paint_switcher_overlay(
            &mut self.overlay,
            &self.layout,
            state,
            |entry| icons.get_cached(&entry.app_id),
            dark,
            accent,
            lang,
        );

        let palette = MenuPalette::for_dock_theme(&look.theme);
        match &mut self.glass {
            SwitcherGlass::Shader(shader) => {
                let mut morph_fx = morph.morph_fx;
                morph_fx[3] = 0.0; // Dock clear Liquid Glass material.
                let material = MenuMaterial::new(
                    morph.body,
                    morph.meniscus,
                    morph_fx,
                    morph.bead,
                    [0.0; 4],
                    [0.0, 0.0],
                    self.layout.scale,
                    &look.theme,
                    &palette,
                );
                let _ = shader.present(Some(&self.overlay), material, vsync);
            }
            SwitcherGlass::Plain(plain) => {
                let bw = self.layout.win_rect.width as usize;
                let bh = self.layout.win_rect.height as usize;
                let cx = morph.body.center.x;
                let cy = morph.body.center.y;
                let hw = morph.body.half_size.x;
                let hh = morph.body.half_size.y;
                let rad = morph.body.corner_radius.min(hw).min(hh);
                let tint = if dark {
                    (28u32, 32u32, 42u32, (0.76 * opacity * 255.0) as u32)
                } else {
                    (246u32, 248u32, 252u32, (0.86 * opacity * 255.0) as u32)
                };
                self.mask.fill(0);
                for py in 0..bh {
                    let dy = py as f32 + 0.5 - cy;
                    for px in 0..bw {
                        let dx = px as f32 + 0.5 - cx;
                        let d = crate::menu_bar_icons::sd_rounded_box(dx, dy, hw, hh, rad);
                        let cov = (0.5 - d).clamp(0.0, 1.0);
                        if cov > 0.004 {
                            let a = ((tint.3 as f32 * cov).round() as u32).min(255);
                            let r = (tint.0 * a) / 255;
                            let g = (tint.1 * a) / 255;
                            let b = (tint.2 * a) / 255;
                            self.mask[py * bw + px] = (a << 24) | (r << 16) | (g << 8) | b;
                        }
                    }
                }
                let _ = plain.present(self.layout.win_rect, &self.overlay, &self.mask);
            }
        }
    }

    fn present_live_backdrop(&mut self) {
        if self.shown
            && let SwitcherGlass::Shader(shader) = &mut self.glass
        {
            let _ = shader.present_backdrop();
        }
    }
}

impl Drop for SwitcherWindow {
    fn drop(&mut self) {
        self.hide();
    }
}

#[inline]
fn xrgb_to_rgb(xrgb: u32) -> (u8, u8, u8) {
    (
        ((xrgb >> 16) & 0xFF) as u8,
        ((xrgb >> 8) & 0xFF) as u8,
        (xrgb & 0xFF) as u8,
    )
}

struct SwitcherRuntime {
    service_hwnd: HWND,
    shell_pid: u32,
    look: AlertLook,
    system_lang: Language,
    enabled: bool,
    capture: Option<CaptureSource>,
    dcomp: Option<DCompContext>,
    key_hook: Option<SwitcherKeyHook>,
    icons: Win32IconProvider,
    mru: MruWindowOrder,
    cached_entries: Vec<SwitcherAppEntry>,
    state: WindowSwitcherState,
    window: Option<SwitcherWindow>,
    action_tx: Sender<SwitcherAction>,
    dock_wake: DockWakeHandle,
    dirty: bool,
}

impl SwitcherRuntime {
    #[allow(clippy::too_many_arguments)]
    fn new(
        service_hwnd: HWND,
        look: AlertLook,
        capture: Option<CaptureSource>,
        shell_pid: u32,
        initial_windows: Arc<Vec<WindowInfo>>,
        enabled: bool,
        action_tx: Sender<SwitcherAction>,
        dock_wake: DockWakeHandle,
    ) -> Self {
        let dcomp = DCompContext::new();
        let mut icons = Win32IconProvider::new();
        icons.attach_async_loader(service_hwnd);
        let key_hook = if enabled {
            SwitcherKeyHook::install(service_hwnd)
        } else {
            None
        };
        let mut rt = Self {
            service_hwnd,
            shell_pid,
            look,
            system_lang: system_ui_language(),
            enabled,
            capture,
            dcomp,
            key_hook,
            icons,
            mru: MruWindowOrder::new(),
            cached_entries: Vec::new(),
            state: WindowSwitcherState::new(),
            window: None,
            action_tx,
            dock_wake,
            dirty: false,
        };
        rt.update_windows(&initial_windows);
        rt
    }

    fn resolved_lang(&self) -> Language {
        self.look.appearance.menu_bar.language.resolve(self.system_lang)
    }

    fn emit_action(&self, action: SwitcherAction) {
        if self.action_tx.send(action).is_ok() {
            self.dock_wake.wake();
        }
    }

    fn update_windows(&mut self, windows: &[WindowInfo]) {
        self.cached_entries = self.mru.sync_and_build(windows, self.shell_pid);
        let active_keys: Vec<String> = self
            .cached_entries
            .iter()
            .map(|entry| {
                self.icons.ensure_icon_async(
                    &entry.app_id,
                    &entry.exec_path,
                    Some(entry.primary_window),
                    96,
                )
            })
            .collect();
        self.icons.retain_keys(&active_keys);
    }

    /// Promotes whichever app currently owns `GetForegroundWindow()` to MRU index 0 right before
    /// opening, so rapid `Alt+Tab` presses right after switching windows never lag behind async sync.
    fn promote_live_foreground(&mut self) {
        // SAFETY: Read-only foreground HWND query.
        let fg_raw = unsafe { GetForegroundWindow() }.0 as u64;
        if fg_raw == 0 {
            return;
        }
        let fg_id = WindowId(fg_raw);
        if let Some(pos) = self
            .cached_entries
            .iter()
            .position(|e| e.windows.contains(&fg_id))
            && pos > 0
        {
            let entry = self.cached_entries.remove(pos);
            self.cached_entries.insert(0, entry);
        }
    }

    fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if enabled {
            if self.key_hook.is_none() {
                self.key_hook = SwitcherKeyHook::install(self.service_hwnd);
            }
        } else {
            self.key_hook = None;
            set_hook_active(false);
            self.state.reset_hidden();
            if let Some(win) = &mut self.window {
                win.hide();
            }
        }
    }

    fn handle_key(&mut self, action: SwitcherKeyAction) {
        if !self.enabled {
            set_hook_active(false);
            return;
        }
        match action {
            SwitcherKeyAction::OpenForward | SwitcherKeyAction::OpenReverse => {
                self.promote_live_foreground();
                if self.cached_entries.is_empty() {
                    set_hook_active(false);
                    return;
                }
                let reverse = action == SwitcherKeyAction::OpenReverse;
                let layout =
                    SwitcherLayout::for_monitor(primary_monitor_metrics(), self.cached_entries.len());
                self.state.set_visible_slots(layout.visible_slots);
                if self.state.open(self.cached_entries.clone(), reverse) {
                    set_hook_active(true);
                    self.dirty = true;
                } else {
                    set_hook_active(false);
                }
            }
            SwitcherKeyAction::Next => {
                self.state.step_selection(1);
                self.dirty = true;
            }
            SwitcherKeyAction::Prev => {
                self.state.step_selection(-1);
                self.dirty = true;
            }
            SwitcherKeyAction::CloseSelected => {
                if let Some(removed) = self.state.remove_selected() {
                    self.emit_action(SwitcherAction::CloseWindows {
                        windows: removed.windows,
                    });
                    if !self.state.is_interactive() {
                        set_hook_active(false);
                    }
                    self.dirty = true;
                }
            }
            SwitcherKeyAction::HideSelected => {
                if let Some(hidden) = self.state.mark_selected_minimized() {
                    self.emit_action(SwitcherAction::HideWindows {
                        app_id: hidden.app_id,
                        windows: hidden.windows,
                    });
                    self.dirty = true;
                }
            }
            SwitcherKeyAction::Commit => {
                set_hook_active(false);
                if let Some(chosen) = self.state.commit() {
                    self.emit_action(SwitcherAction::Activate {
                        app_id: chosen.app_id,
                        window_id: chosen.primary_window,
                    });
                    self.dirty = true;
                }
            }
            SwitcherKeyAction::Cancel => {
                set_hook_active(false);
                self.state.cancel();
                self.dirty = true;
            }
        }
    }

    fn handle_pointer(&mut self, ev: PointerEvent) {
        if !self.state.is_interactive() {
            return;
        }
        let Some(layout) = self.window.as_ref().map(|w| w.layout) else {
            return;
        };
        match ev {
            PointerEvent::Move(lx, ly) => {
                let hit = layout.hit_test_slot(
                    lx,
                    ly,
                    self.state.entries().len(),
                    self.state.scroll_slot(),
                );
                if hit != self.state.hovered_index() {
                    self.state.set_hover(hit);
                    self.dirty = true;
                }
            }
            PointerEvent::Leave => {
                if self.state.hovered_index().is_some() {
                    self.state.set_hover(None);
                    self.dirty = true;
                }
            }
            PointerEvent::LeftClick(lx, ly) => {
                if let Some(idx) = layout.hit_test_slot(
                    lx,
                    ly,
                    self.state.entries().len(),
                    self.state.scroll_slot(),
                ) {
                    self.state.select_index(idx);
                    self.handle_key(SwitcherKeyAction::Commit);
                } else {
                    self.handle_key(SwitcherKeyAction::Cancel);
                }
            }
            PointerEvent::RightClick => {
                self.handle_key(SwitcherKeyAction::Cancel);
            }
            PointerEvent::Wheel(step) => {
                self.state.step_selection(step);
                self.dirty = true;
            }
        }
    }

    fn ensure_window(&mut self) -> Option<&mut SwitcherWindow> {
        let count = self.state.entries().len().max(1);
        let layout = SwitcherLayout::for_monitor(primary_monitor_metrics(), count);
        self.state.set_visible_slots(layout.visible_slots);
        let needs_new = self.window.as_ref().is_none_or(|w| w.layout != layout);
        if needs_new {
            self.window = SwitcherWindow::create(
                layout,
                self.dcomp.as_ref(),
                self.capture.as_ref(),
                &self.look,
            );
        }
        self.window.as_mut()
    }

    fn tick(&mut self, dt: f32) {
        let stepped = if self.state.is_animating() {
            self.state.step(dt)
        } else {
            false
        };
        if !stepped && !self.dirty {
            return;
        }
        self.dirty = false;

        if self.state.phase() == SwitcherPhase::Hidden {
            set_hook_active(false);
            if let Some(win) = &mut self.window {
                win.hide();
            }
            return;
        }

        let lang = self.resolved_lang();
        let look = self.look.clone();
        let vsync = self.state.is_animating();
        // Rebuild/resize window if entry count changed (e.g. pressing Q to close an app).
        let _ = self.ensure_window();
        if let Some(win) = &mut self.window {
            win.show();
            win.present(&self.state, &self.icons, &look, lang, vsync);
        }
    }

    fn shut_down(&mut self) {
        set_hook_active(false);
        self.key_hook = None;
        self.window = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn run_switcher_thread(
    commands: Receiver<Command>,
    look: AlertLook,
    capture: Option<CaptureSource>,
    shell_pid: u32,
    initial_windows: Arc<Vec<WindowInfo>>,
    enabled: bool,
    action_tx: Sender<SwitcherAction>,
    dock_wake: DockWakeHandle,
    ready: mpsc::SyncSender<isize>,
) {
    let _com = ComStaGuard::init();
    let Some(service_hwnd) = create_service_window() else {
        let _ = ready.send(0);
        return;
    };
    let _ = ready.send(service_hwnd.0 as isize);

    let mut rt = SwitcherRuntime::new(
        service_hwnd,
        look,
        capture,
        shell_pid,
        initial_windows,
        enabled,
        action_tx,
        dock_wake,
    );
    let frames = HighResTimer::new();
    let period = primary_refresh_period();
    let mut last = Instant::now();

    loop {
        let animating = rt.state.is_animating() || rt.dirty;
        let frame = if animating {
            frames.as_ref().and_then(|timer| timer.arm(period))
        } else {
            None
        };
        let handles: Vec<HANDLE> = frame.into_iter().collect();
        let timeout = match (animating, handles.is_empty()) {
            (true, true) => period.as_millis().max(1) as u32,
            _ => INFINITE,
        };
        // SAFETY: Parks at 0.00% CPU when hidden or settled; wakes immediately on Alt+Tab or mouse.
        unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };

        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                rt.shut_down();
                let _ = unsafe { DestroyWindow(service_hwnd) };
                return;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        while let Ok(cmd) = commands.try_recv() {
            match cmd {
                Command::Windows(wins) => rt.update_windows(&wins),
                Command::Look(new_look) => {
                    rt.look = *new_look;
                    if rt.state.is_visible() {
                        rt.dirty = true;
                    }
                }
                Command::Enabled(on) => rt.set_enabled(on),
                Command::Quit => {
                    rt.shut_down();
                    let _ = unsafe { DestroyWindow(service_hwnd) };
                    return;
                }
            }
        }

        let keys = KEY_QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()));
        for action in keys {
            rt.handle_key(action);
        }

        let pointers = POINTER_QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()));
        for ev in pointers {
            rt.handle_pointer(ev);
        }

        let woken = WAKE_FLAGS.with(|f| f.replace(0));
        if woken & WAKE_ICONS != 0 {
            let active_keys: Vec<String> = rt
                .cached_entries
                .iter()
                .map(|e| e.app_id.clone())
                .collect();
            if rt.icons.drain_ready(&active_keys) && rt.state.is_visible() {
                rt.dirty = true;
            }
        }
        if woken & WAKE_DISPLAY != 0 {
            rt.window = None;
            if rt.state.is_visible() {
                rt.dirty = true;
            }
        }
        if woken & WAKE_LIVE_FRAME != 0
            && let Some(win) = &mut rt.window
        {
            win.present_live_backdrop();
        }

        let now = Instant::now();
        let dt = if animating {
            now.duration_since(last).as_secs_f32().min(0.05)
        } else {
            period.as_secs_f32()
        };
        last = now;
        rt.tick(dt);
    }
}
