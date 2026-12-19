//! Floating Liquid Glass System HUD service (Volume, Mute, Brightness).
//!
//! Runs on a dedicated thread with its own hidden message window, Core Audio endpoint callbacks
//! (`IAudioEndpointVolumeCallback` + `IMMNotificationClient`), and optional low-level volume key
//! hook (`WH_KEYBOARD_LL`). When hidden or holding still, the thread sleeps on
//! `MsgWaitForMultipleObjectsEx(INFINITE)` at `0.00%` CPU and `0.00%` GPU.
//!
//! The HUD window is click-through (`WS_EX_TRANSPARENT`), never steals focus (`WS_EX_NOACTIVATE`),
//! stays `WDA_NONE` + excluded from live preview (preserving `dwm_capture`), and shares the Dock's
//! live `CaptureSource` through `MenuShader` (with automatic `HostBackdrop` fallback).

mod audio_watch;
mod key_hook;
mod native_osd;
mod render;

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{
    HudPhase, Language, MediaPlaybackState, MediaTrackTracker, SystemHudEvent, SystemHudKind,
    SystemHudState,
};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    UnregisterPowerSettingNotification,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST, IDC_ARROW,
    KillTimer, LoadCursorW, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PBT_POWERSETTINGCHANGE, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT, RegisterClassExW,
    REGISTER_NOTIFICATION_FLAGS, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage,
    WDA_NONE, WM_APP, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_PAINT,
    WM_POWERBROADCAST, WM_QUIT, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::core::{GUID, PCWSTR, w};

use crate::alerts::AlertLook;
use crate::island::IslandHandle;
use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::glass_menu::gpu::{GlassText, MenuMaterial, MenuShader};
use crate::glass_menu::{HighResTimer, primary_refresh_period};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_styler::MenuPalette;
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::system_status::MediaWatcher;
use crate::tracker::ComStaGuard;
use crate::{primary_monitor_metrics, system_ui_language};

use self::audio_watch::AudioWatcher;
use self::key_hook::{HudKeyAction, VolumeKeyHook};
use self::render::{HudLayout, above_dock, hud_morph_frame, paint_hud_overlay, paint_media_hud_overlay};

const HOLD_TIMER_ID: usize = 1;
/// Goes off once nothing was shown for `RESTS_AFTER_MS`: its window goes then, with its surface and
/// its place in the capture.
const REST_TIMER_ID: usize = 2;
const RESTS_AFTER_MS: u32 = 60_000;
const WM_HUD_COMMAND: u32 = WM_APP + 60;
pub(crate) const WM_HUD_VOLUME_KEY: u32 = WM_APP + 61;
pub(crate) const WM_HUD_AUDIO_CHANGED: u32 = WM_APP + 62;
pub(crate) const WM_HUD_AUDIO_REBIND: u32 = WM_APP + 63;
const WM_HUD_MEDIA_CHANGED: u32 = WM_APP + 64;

const SPI_SETWORKAREA: usize = 0x2F;
const HUD_PLAIN_BLUR: f32 = 8.0;
/// `GUID_DEVICE_POWER_POLICY_VIDEO_BRIGHTNESS` (`{aded5e82-b909-4619-9949-f5d71dac0bcb}`):
/// fires `WM_POWERBROADCAST(PBT_POWERSETTINGCHANGE)` whenever laptop/system display brightness changes.
const GUID_VIDEO_BRIGHTNESS: GUID = GUID::from_u128(0xaded5e82_b909_4619_9949_f5d71dac0bcb);
/// `DEVICE_NOTIFY_WINDOW_HANDLE` (0x00000000).
const DEVICE_NOTIFY_WINDOW_HANDLE: u32 = 0;

struct PowerBrightnessWatch(HPOWERNOTIFY);

impl PowerBrightnessWatch {
    fn install(hwnd: HWND) -> Option<Self> {
        // SAFETY: `hwnd` is owned by this HUD thread; unregistered cleanly in `Drop`.
        let handle = unsafe {
            RegisterPowerSettingNotification(
                HANDLE(hwnd.0),
                &GUID_VIDEO_BRIGHTNESS,
                REGISTER_NOTIFICATION_FLAGS(DEVICE_NOTIFY_WINDOW_HANDLE),
            )
        }
        .ok()?;
        Some(Self(handle))
    }
}

impl Drop for PowerBrightnessWatch {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Balances `RegisterPowerSettingNotification`.
            let _ = unsafe { UnregisterPowerSettingNotification(self.0) };
        }
    }
}

enum Command {
    Look(Box<AlertLook>),
    Enabled(bool),
    MediaEnabled(bool),
    Event(SystemHudEvent),
    Island(Option<IslandHandle>),
    Quit,
}

/// Handle to the running System HUD service thread. Dropping cleanly unhooks and joins.
pub struct SystemHudService {
    commands: Sender<Command>,
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl SystemHudService {
    /// Starts the dedicated HUD thread sharing `capture` (the Dock's live desktop capture).
    pub fn start(
        look: AlertLook,
        capture: Option<CaptureSource>,
        enabled: bool,
        media_enabled: bool,
    ) -> Option<Self> {
        let (commands, inbox) = mpsc::channel();
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("mako-system-hud".into())
            .spawn(move || run_hud_thread(inbox, look, capture, enabled, media_enabled, ready_tx))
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
            // SAFETY: Thread-safe wake of our hidden service window.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.window as *mut c_void)),
                    WM_HUD_COMMAND,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }

    /// Updates Liquid Glass theme, accent, and language live.
    pub fn set_look(&self, look: AlertLook) {
        self.send(Command::Look(Box::new(look)));
    }

    /// Enables or disables the Volume/Brightness HUD and its hardware volume key hook live.
    pub fn set_enabled(&self, enabled: bool) {
        self.send(Command::Enabled(enabled));
    }

    /// Enables or disables the Now Playing track-change HUD and its SMTC watcher live.
    pub fn set_media_enabled(&self, enabled: bool) {
        self.send(Command::MediaEnabled(enabled));
    }

    /// With an island, the volume and the brightness show there in place of here.
    pub fn set_island(&self, island: Option<IslandHandle>) {
        self.send(Command::Island(island));
    }

    /// Triggers the Liquid Glass Brightness HUD with `percent` (`0..=100`).
    pub fn show_brightness(&self, percent: u8) {
        self.send(Command::Event(SystemHudEvent::Brightness {
            percent: percent.min(100),
        }));
    }

    /// Triggers the Liquid Glass Volume HUD directly.
    pub fn show_volume(&self, percent: u8, muted: bool) {
        self.send(Command::Event(SystemHudEvent::Volume {
            percent: percent.min(100),
            muted,
        }));
    }
}

impl Drop for SystemHudService {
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

// ---- Thread-local wakeup flags written by `service_wnd_proc` & `hud_wnd_proc` ---------------

const WAKE_HOLD_EXPIRED: u32 = 1;
const WAKE_DISPLAY: u32 = 2;
const WAKE_REBIND_AUDIO: u32 = 4;
const WAKE_LIVE_FRAME: u32 = 8;
const WAKE_MEDIA_CHANGED: u32 = 16;
const WAKE_REST: u32 = 32;

thread_local! {
    static WAKE_FLAGS: Cell<u32> = const { Cell::new(0) };
    static PENDING_KEY: Cell<usize> = const { Cell::new(0) };
    static PENDING_AUDIO: Cell<Option<(u8, bool)>> = const { Cell::new(None) };
    static PENDING_BRIGHTNESS: Cell<Option<u8>> = const { Cell::new(None) };
    static LAST_BRIGHTNESS: Cell<Option<u8>> = const { Cell::new(None) };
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
        WM_HUD_COMMAND => return LRESULT(0),
        WM_HUD_VOLUME_KEY => {
            PENDING_KEY.with(|k| k.set(wparam.0));
            return LRESULT(0);
        }
        WM_HUD_AUDIO_CHANGED => {
            let pct = (wparam.0 & 0xFF).min(100) as u8;
            let muted = lparam.0 != 0;
            PENDING_AUDIO.with(|a| a.set(Some((pct, muted))));
            return LRESULT(0);
        }
        WM_HUD_AUDIO_REBIND => {
            set_wake(WAKE_REBIND_AUDIO);
            return LRESULT(0);
        }
        WM_HUD_MEDIA_CHANGED => {
            set_wake(WAKE_MEDIA_CHANGED);
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == HOLD_TIMER_ID => {
            let _ = unsafe { KillTimer(Some(hwnd), HOLD_TIMER_ID) };
            set_wake(WAKE_HOLD_EXPIRED);
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == REST_TIMER_ID => {
            let _ = unsafe { KillTimer(Some(hwnd), REST_TIMER_ID) };
            set_wake(WAKE_REST);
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
        WM_POWERBROADCAST if wparam.0 == PBT_POWERSETTINGCHANGE as usize && lparam.0 != 0 => {
            // SAFETY: Win32 passes a valid `POWERBROADCAST_SETTING` pointer for `PBT_POWERSETTINGCHANGE`.
            let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
            if setting.PowerSetting == GUID_VIDEO_BRIGHTNESS && setting.DataLength >= 4 {
                let raw = unsafe {
                    std::ptr::read_unaligned(setting.Data.as_ptr().cast::<u32>())
                };
                let pct = raw.min(100) as u8;
                // First broadcast on registration seeds the baseline without flashing the HUD.
                let prev = LAST_BRIGHTNESS.with(|slot| slot.replace(Some(pct)));
                if prev.is_some_and(|old| old != pct) {
                    PENDING_BRIGHTNESS.with(|slot| slot.set(Some(pct)));
                }
            }
            return LRESULT(1);
        }
        _ => {}
    }
    // SAFETY: Standard default processing for hidden service HWND.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn hud_wnd_proc(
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
        _ => {}
    }
    // SAFETY: Standard default processing for click-through HUD HWND.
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
                (w!("MakoSystemHudService"), service_wnd_proc),
                (w!("MakoSystemHudPill"), hud_wnd_proc),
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
            // SAFETY: Registers once for the process.
            let _ = unsafe { RegisterClassExW(&wc) };
        }
    });
}

fn create_service_window() -> Option<HWND> {
    ensure_classes();
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    // SAFETY: Hidden top-level tool window owned by the HUD service thread.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("MakoSystemHudService"),
            w!("Mako System HUD Service"),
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

enum HudGlass {
    Shader(Box<MenuShader>),
    Plain(HostBackdrop),
}

/// Owns the HUD HWND as the LAST field of `HudWindow` so `HudGlass` (`MenuShader` / `HostBackdrop`)
/// always releases its DirectComposition target BEFORE `DestroyWindow`.
struct OwnedHudHwnd(HWND);

impl Drop for OwnedHudHwnd {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Our thread owns this popup window and its DComp resources have already dropped.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
}

struct HudWindow {
    hwnd: HWND,
    glass: HudGlass,
    layout: HudLayout,
    overlay: Vec<u32>,
    mask: Vec<u32>,
    shown: bool,
    _owned_hwnd: OwnedHudHwnd,
}

impl HudWindow {
    fn create(
        layout: HudLayout,
        dcomp: Option<&DCompContext>,
        capture: Option<&CaptureSource>,
        look: &AlertLook,
    ) -> Option<Self> {
        ensure_classes();
        let module = unsafe { GetModuleHandleW(None) }.ok()?;
        let r = layout.win_rect;
        // SAFETY: Click-through, never-activating topmost DirectComposition popup window.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW,
                w!("MakoSystemHudPill"),
                w!("Mako System HUD"),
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
        // Keep WDA_NONE so screen capture sees the HUD and `dwm_capture` never regresses.
        let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };

        let shader_glass = dcomp
            .zip(capture)
            .filter(|(_, cap)| cap.uses_dwm_visual() && set_excluded_from_live_preview(hwnd, true))
            .and_then(|(ctx, cap)| match MenuShader::new(ctx, hwnd, r, Some(cap)) {
                Ok(shader) => {
                    if let Some(ready) = shader.waitable_handle() {
                        let _ = unsafe { WaitForSingleObject(ready, 100) };
                    }
                    Some(HudGlass::Shader(Box::new(shader)))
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
                [0.105, 0.112, 0.132, 0.52]
            } else {
                [0.97, 0.982, 0.996, 0.62]
            };
            let (tint, tone_curve) = MenuPalette::for_dock_theme(theme).plain(theme, tint);
            HostBackdrop::new_menu(
                hwnd,
                r,
                &dxgi,
                theme.mode,
                tint,
                theme.glass.blurred(theme.mode, HUD_PLAIN_BLUR),
                theme.glass.saturation_boost,
                tone_curve,
            )
            .ok()
            .map(HudGlass::Plain)
        });

        let Some(glass) = glass else {
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        };

        let len = (r.width.max(1) as usize) * (r.height.max(1) as usize);
        let mask = match glass {
            HudGlass::Plain(_) => vec![0u32; len],
            HudGlass::Shader(_) => Vec::new(),
        };
        Some(Self {
            hwnd,
            glass,
            layout,
            overlay: vec![0u32; len],
            mask,
            shown: false,
            _owned_hwnd: OwnedHudHwnd(hwnd),
        })
    }

    fn set_seen(&self, seen: bool) {
        if let HudGlass::Shader(shader) = &self.glass {
            shader.set_seen(seen);
        }
    }

    fn show(&mut self) {
        if !self.shown {
            self.set_seen(true);
            // SAFETY: Displays the HUD window topmost without activating or stealing focus.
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
            // SAFETY: Hides our own HUD window so it has zero compositor cost at idle.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
            self.set_seen(false);
        }
    }

    fn present(
        &mut self,
        state: &SystemHudState,
        look: &AlertLook,
        lang: Language,
        vsync: bool,
    ) {
        let opacity = state.opacity();
        let morph = hud_morph_frame(&self.layout, state.morph_progress(), opacity);
        let text = match &mut self.glass {
            HudGlass::Shader(shader) => {
                let rect = self.layout.win_rect;
                let half = [rect.width as f32 * 0.5, rect.height as f32 * 0.5];
                shader.text_over([half[0], half[1], half[0], half[1]], &look.theme)
            }
            HudGlass::Plain(_) => GlassText::of_theme(&look.theme),
        };
        let dark = text.light;
        let accent_argb = if look.appearance.accent == shell_core::AccentColor::Multicolor {
            if dark { 0xFF_0A84FF } else { 0xFF_007AFF }
        } else {
            look.appearance.accent.rgb()
        };
        let accent = xrgb_to_rgb(accent_argb);
        match state.kind() {
            SystemHudKind::MediaTrack => paint_media_hud_overlay(
                &mut self.overlay,
                &self.layout,
                state.media_title(),
                state.media_artist(),
                state.media_playing(),
                state.media_artwork(),
                dark,
                accent,
                opacity,
            ),
            SystemHudKind::Volume | SystemHudKind::Brightness => paint_hud_overlay(
                &mut self.overlay,
                &self.layout,
                state.kind(),
                state.percent(),
                state.display_level(),
                state.is_muted(),
                dark,
                accent,
                lang,
                opacity,
            ),
        }

        let palette = MenuPalette::for_dock_theme(&look.theme);
        match &mut self.glass {
            HudGlass::Shader(shader) => {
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
                )
                .with_text(text, &look.theme);
                let _ = shader.present(Some(&self.overlay), material, vsync);
            }
            HudGlass::Plain(plain) => {
                let bw = self.layout.win_rect.width as usize;
                let bh = self.layout.win_rect.height as usize;
                let cx = morph.body.center.x;
                let cy = morph.body.center.y;
                let hw = morph.body.half_size.x;
                let hh = morph.body.half_size.y;
                let rad = morph.body.corner_radius.min(hw).min(hh);
                let tint = if dark {
                    (28u32, 32u32, 42u32, (0.72 * opacity * 255.0) as u32)
                } else {
                    (246u32, 248u32, 252u32, (0.82 * opacity * 255.0) as u32)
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
            && let HudGlass::Shader(shader) = &mut self.glass
        {
            let _ = shader.present_backdrop();
        }
    }
}

impl Drop for HudWindow {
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

fn start_media_watcher(service_hwnd: HWND) -> MediaWatcher {
    let watcher = MediaWatcher::start(MediaPlaybackState::default());
    let raw_hwnd = service_hwnd.0 as isize;
    watcher.on_change(move || {
        // SAFETY: `PostMessageW` is thread-safe and wakes the HUD service message loop.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(raw_hwnd as *mut c_void)),
                WM_HUD_MEDIA_CHANGED,
                WPARAM(0),
                LPARAM(0),
            )
        };
    });
    watcher
}

struct HudRuntime {
    service_hwnd: HWND,
    look: AlertLook,
    system_lang: Language,
    enabled: bool,
    media_enabled: bool,
    capture: Option<CaptureSource>,
    /// While there is something to draw with it (`REST_TIMER_ID`).
    dcomp: Option<DCompContext>,
    audio: Option<AudioWatcher>,
    key_hook: Option<VolumeKeyHook>,
    brightness_watch: Option<PowerBrightnessWatch>,
    media_watch: Option<MediaWatcher>,
    media_tracker: MediaTrackTracker,
    hud_window: Option<HudWindow>,
    state: SystemHudState,
    hold_timer_armed: bool,
    /// Short window after a trigger during which we suppress any late-arriving native Windows
    /// volume/brightness flyout (HID knobs, Bluetooth headsets, brightness keys); `None` at idle.
    suppress_osd_until: Option<Instant>,
    last_osd_suppress: Option<Instant>,
    island: Option<IslandHandle>,
    dirty: bool,
}

impl HudRuntime {
    fn new(
        service_hwnd: HWND,
        look: AlertLook,
        capture: Option<CaptureSource>,
        enabled: bool,
        media_enabled: bool,
    ) -> Self {
        let audio = if enabled {
            AudioWatcher::install(service_hwnd)
        } else {
            None
        };
        let key_hook = if enabled {
            VolumeKeyHook::install(service_hwnd)
        } else {
            None
        };
        let brightness_watch = if enabled {
            PowerBrightnessWatch::install(service_hwnd)
        } else {
            None
        };
        let media_watch = if media_enabled {
            Some(start_media_watcher(service_hwnd))
        } else {
            None
        };
        Self {
            service_hwnd,
            look,
            system_lang: system_ui_language(),
            enabled,
            media_enabled,
            capture,
            dcomp: None,
            audio,
            key_hook,
            brightness_watch,
            media_watch,
            media_tracker: MediaTrackTracker::new(),
            hud_window: None,
            state: SystemHudState::new(),
            hold_timer_armed: false,
            suppress_osd_until: None,
            last_osd_suppress: None,
            island: None,
            dirty: false,
        }
    }

    fn resolved_lang(&self) -> Language {
        self.look.appearance.menu_bar.language.resolve(self.system_lang)
    }

    fn clear_hold_timer(&mut self) {
        if self.hold_timer_armed {
            let _ = unsafe { KillTimer(Some(self.service_hwnd), HOLD_TIMER_ID) };
            self.hold_timer_armed = false;
        }
    }

    fn hide_window(&mut self) {
        if let Some(win) = &mut self.hud_window {
            win.hide();
            // SAFETY: A timer of this thread's own window; set again, it starts again.
            let _ = unsafe {
                SetTimer(Some(self.service_hwnd), REST_TIMER_ID, RESTS_AFTER_MS, None)
            };
        }
    }

    /// Nothing was shown for a while.
    fn rest(&mut self) {
        if !self.state.is_visible() {
            (self.hud_window, self.dcomp) = (None, None);
        }
    }

    fn arm_hold_timer_if_needed(&mut self) {
        if let Some(ms) = self.state.hold_timer_ms() {
            if !self.hold_timer_armed {
                let _ = unsafe { SetTimer(Some(self.service_hwnd), HOLD_TIMER_ID, ms, None) };
                self.hold_timer_armed = true;
            }
        } else {
            self.clear_hold_timer();
        }
    }

    fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if enabled {
            if self.audio.is_none() {
                self.audio = AudioWatcher::install(self.service_hwnd);
            }
            if self.key_hook.is_none() {
                self.key_hook = VolumeKeyHook::install(self.service_hwnd);
            }
            if self.brightness_watch.is_none() {
                LAST_BRIGHTNESS.with(|slot| slot.set(None));
                self.brightness_watch = PowerBrightnessWatch::install(self.service_hwnd);
            }
        } else {
            self.key_hook = None;
            self.brightness_watch = None;
            self.audio = None;
            if self.state.kind() != SystemHudKind::MediaTrack {
                self.clear_hold_timer();
                self.state.reset_hidden();
                self.hide_window();
            }
        }
    }

    fn set_media_enabled(&mut self, enabled: bool) {
        if self.media_enabled == enabled {
            return;
        }
        self.media_enabled = enabled;
        if enabled {
            self.media_tracker.reset();
            if self.media_watch.is_none() {
                self.media_watch = Some(start_media_watcher(self.service_hwnd));
            }
        } else {
            self.media_watch = None;
            self.media_tracker.reset();
            if self.state.kind() == SystemHudKind::MediaTrack {
                self.clear_hold_timer();
                self.state.reset_hidden();
                self.hide_window();
            }
        }
    }

    fn trigger(&mut self, event: SystemHudEvent) {
        let is_media = matches!(event, SystemHudEvent::MediaTrack { .. });
        if is_media {
            if !self.media_enabled {
                return;
            }
        } else if !self.enabled {
            return;
        }
        if !is_media {
            let now = Instant::now();
            self.suppress_osd_until = Some(now + Duration::from_millis(280));
            self.last_osd_suppress = Some(now);
            native_osd::suppress_native_osd(primary_monitor_metrics());
            if let Some(island) = &self.island {
                island.show(event);
                return;
            }
        }
        self.clear_hold_timer();
        self.state.trigger(event);
        self.dirty = true;
    }

    fn handle_media_changed(&mut self) {
        if !self.media_enabled {
            return;
        }
        let Some(snapshot) = self.media_watch.as_ref().and_then(MediaWatcher::take) else {
            return;
        };
        if let Some(event) = self.media_tracker.observe(&snapshot) {
            self.trigger(event);
        }
    }

    fn handle_key(&mut self, action: HudKeyAction) {
        if !self.enabled {
            return;
        }
        let result = match action {
            HudKeyAction::Up => self.audio.as_mut().and_then(|a| a.adjust_volume(1)),
            HudKeyAction::Down => self.audio.as_mut().and_then(|a| a.adjust_volume(-1)),
            HudKeyAction::Mute => self.audio.as_mut().and_then(AudioWatcher::toggle_mute),
        };
        if let Some((percent, muted)) = result {
            self.trigger(SystemHudEvent::Volume { percent, muted });
        }
    }

    fn ensure_window(&mut self) -> Option<&mut HudWindow> {
        let lift = above_dock(self.look.appearance.dock);
        let layout = HudLayout::for_monitor_kind(primary_monitor_metrics(), self.state.kind(), lift);
        let needs_new = self
            .hud_window
            .as_ref()
            .is_none_or(|w| w.layout != layout);
        if needs_new {
            if self.dcomp.is_none() {
                self.dcomp = DCompContext::new();
            }
            self.hud_window = HudWindow::create(
                layout,
                self.dcomp.as_ref(),
                self.capture.as_ref(),
                &self.look,
            );
        }
        self.hud_window.as_mut()
    }

    /// Windows' own flyout may come a moment after the key.
    fn suppress_late_osd(&mut self) {
        if let Some(until) = self.suppress_osd_until {
            let now = Instant::now();
            if now <= until {
                let due = self
                    .last_osd_suppress
                    .is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(28));
                if due {
                    native_osd::suppress_native_osd(primary_monitor_metrics());
                    self.last_osd_suppress = Some(now);
                }
            } else {
                self.suppress_osd_until = None;
                self.last_osd_suppress = None;
            }
        }
    }

    fn tick(&mut self, dt: f32) {
        self.suppress_late_osd();
        let stepped = if self.state.is_animating() {
            self.state.step(dt)
        } else {
            false
        };
        if !stepped && !self.dirty {
            self.arm_hold_timer_if_needed();
            return;
        }
        self.dirty = false;

        if self.state.phase() == HudPhase::Hidden {
            self.clear_hold_timer();
            self.hide_window();
            return;
        }

        let lang = self.resolved_lang();
        let look = self.look.clone();
        let state = self.state.clone();
        let vsync = state.is_animating();
        if let Some(win) = self.ensure_window() {
            win.show();
            win.present(&state, &look, lang, vsync);
        }
        self.arm_hold_timer_if_needed();
    }

    fn shut_down(&mut self) {
        self.clear_hold_timer();
        self.key_hook = None;
        self.brightness_watch = None;
        self.audio = None;
        self.media_watch = None;
        self.hud_window = None;
    }
}

fn run_hud_thread(
    commands: Receiver<Command>,
    look: AlertLook,
    capture: Option<CaptureSource>,
    enabled: bool,
    media_enabled: bool,
    ready: mpsc::SyncSender<isize>,
) {
    let _com = ComStaGuard::init();
    let Some(service_hwnd) = create_service_window() else {
        let _ = ready.send(0);
        return;
    };
    let _ = ready.send(service_hwnd.0 as isize);

    let mut rt = HudRuntime::new(service_hwnd, look, capture, enabled, media_enabled);
    let frames = HighResTimer::new();
    let period = primary_refresh_period();
    let mut last = Instant::now();

    loop {
        let animating =
            rt.state.is_animating() || rt.dirty || rt.suppress_osd_until.is_some();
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
        // SAFETY: Parks at 0.00% CPU when idle; wakes instantly on volume key, Core Audio, or command.
        unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };

        let mut msg = MSG::default();
        // SAFETY: Pumps this thread's own message queue (required for WH_KEYBOARD_LL and timers).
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
                Command::Look(new_look) => {
                    rt.look = *new_look;
                    if rt.state.is_visible() {
                        rt.dirty = true;
                    }
                }
                Command::Enabled(on) => rt.set_enabled(on),
                Command::MediaEnabled(on) => rt.set_media_enabled(on),
                Command::Event(ev) => rt.trigger(ev),
                Command::Island(island) => rt.island = island,
                Command::Quit => {
                    rt.shut_down();
                    let _ = unsafe { DestroyWindow(service_hwnd) };
                    return;
                }
            }
        }

        let key_raw = PENDING_KEY.with(|k| k.replace(0));
        if let Some(action) = HudKeyAction::from_wparam(key_raw) {
            rt.handle_key(action);
        }

        if let Some((pct, muted)) = PENDING_AUDIO.with(|a| a.replace(None)) {
            rt.trigger(SystemHudEvent::Volume {
                percent: pct,
                muted,
            });
        }

        if let Some(pct) = PENDING_BRIGHTNESS.with(|b| b.replace(None)) {
            rt.trigger(SystemHudEvent::Brightness { percent: pct });
        }

        let woken = WAKE_FLAGS.with(|f| f.replace(0));
        if woken & WAKE_REBIND_AUDIO != 0
            && let Some(audio) = &mut rt.audio
        {
            audio.rebind();
            if let Some(island) = &rt.island
                && let Some(name) = audio.output_name()
            {
                island.show_output(name);
            }
        }
        if woken & WAKE_MEDIA_CHANGED != 0 {
            rt.handle_media_changed();
        }
        if woken & WAKE_HOLD_EXPIRED != 0 {
            rt.hold_timer_armed = false;
            rt.state.begin_close();
            rt.dirty = true;
        }
        if woken & WAKE_REST != 0 {
            rt.rest();
        }
        if woken & WAKE_DISPLAY != 0 {
            rt.hud_window = None;
            if rt.state.is_visible() {
                rt.dirty = true;
            }
        }
        if woken & WAKE_LIVE_FRAME != 0
            && let Some(win) = &mut rt.hud_window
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
