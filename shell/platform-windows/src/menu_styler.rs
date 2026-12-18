use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use shell_core::{AccentColor, DockTheme, DockThemeMode};
use tidal_glass::math::ColorRgb;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_SHOW, EVENT_SYSTEM_MENUPOPUPSTART, GetClassNameW, IsWindowVisible,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

use crate::comp_backdrop::BackdropToneCurve;

pub(crate) const SELECTION_BLUE: u32 = 0x006ADE;
pub(crate) const SELECTION_OPACITY: f32 = 0.94;

/// Theme colors for Mako's own popup, shared across its presentation paths.
pub(crate) struct MenuPalette {
    pub(crate) text: ColorRgb,
    pub(crate) destructive: ColorRgb,
    pub(crate) tint: [f32; 4],
    pub(crate) tone_curve: BackdropToneCurve,
    pub(crate) fallback_opacity: f32,
    pub(crate) accent: u32,
}

impl MenuPalette {
    pub(crate) fn for_theme(mode: DockThemeMode) -> Self {
        match mode {
            DockThemeMode::Light | DockThemeMode::DynamicLight => Self {
                text: ColorRgb::from_xrgb(0x0A0C10),
                destructive: ColorRgb::from_xrgb(
                    mako_ui::ThemeTokens::light().destructive & 0x00FF_FFFF,
                ),
                tint: [0.96, 0.985, 1.0, 0.08],
                // Backdrop brightness squeezed into the top of the range, so the frosted card
                // stays near-white paper over dark apps (macOS's light menu material).
                tone_curve: BackdropToneCurve {
                    amplitude: 0.34,
                    exponent: 0.85,
                    offset: 0.66,
                },
                fallback_opacity: 0.68,
                accent: SELECTION_BLUE,
            },
            DockThemeMode::Dark | DockThemeMode::DynamicDark => Self {
                text: ColorRgb::WHITE,
                destructive: ColorRgb::from_xrgb(
                    mako_ui::ThemeTokens::dark().destructive & 0x00FF_FFFF,
                ),
                tint: [0.045, 0.048, 0.052, 0.07],
                tone_curve: BackdropToneCurve {
                    amplitude: 0.44,
                    exponent: 0.80,
                    offset: 0.0,
                },
                fallback_opacity: 0.67,
                accent: SELECTION_BLUE,
            },
        }
    }

    /// The system's blur in place of the Dock's glass (`HostBackdrop`), tinted `tint` at the theme's
    /// own tone: thicker with more of it, and clearer with less, as far as its labels, which cannot
    /// follow what is behind it, still read.
    pub(crate) fn plain(&self, theme: &DockTheme, [r, g, b, opacity]: [f32; 4]) -> ([f32; 4], BackdropToneCurve) {
        let keep = 0.35 + 0.65 * theme.tone_kept();
        let default = theme.mode.default_tint_level();
        let more = ((theme.tint_level - default) / (1.0 - default)).max(0.0);
        let [r, g, b] = theme.glass.colorize([r, g, b], 0.33);
        let curve = self.tone_curve;
        (
            [r, g, b, opacity * keep + (0.96 - opacity).max(0.0) * more],
            BackdropToneCurve {
                amplitude: 1.0 + (curve.amplitude - 1.0) * keep,
                exponent: 1.0 + (curve.exponent - 1.0) * keep,
                offset: curve.offset * keep,
            },
        )
    }

    /// The same glass with its labels light or dark.
    /// `light`: `0..=1`, between the two while the one turns into the other.
    pub(crate) fn set_light_text(&mut self, light: f32) {
        let (from, to) = (Self::for_theme(DockThemeMode::Light), Self::for_theme(DockThemeMode::Dark));
        let mix = |a: f32, b: f32| a + (b - a) * light;
        let between = |a: ColorRgb, b: ColorRgb| ColorRgb { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b) };
        self.text = between(from.text, to.text);
        self.destructive = between(from.destructive, to.destructive);
    }

    pub(crate) fn for_dock_theme(theme: &DockTheme) -> Self {
        let mut palette = Self::for_theme(theme.mode);
        if theme.accent != AccentColor::Multicolor {
            palette.accent = theme.accent.selection();
        }
        let level = theme.tint_level - theme.mode.default_tint_level();
        let [r, g, b] = theme.glass.colorize([palette.tint[0], palette.tint[1], palette.tint[2]], 0.33);
        palette.tint = [r, g, b, (palette.tint[3] + level * 0.55).clamp(0.0, 1.0)];
        palette.fallback_opacity = (palette.fallback_opacity + level * 0.32).clamp(0.53, 0.96);
        if theme.mode.is_dynamic() {
            palette.tone_curve.exponent = if theme.mode.is_dark() { 1.04 } else { 0.72 };
        }
        palette
    }
}

static STYLER_DARK_MODE: AtomicBool = AtomicBool::new(false);

/// Safe, zero-DLL-injection enhancer for Windows context menus (`#32768` classic Win32 menus and
/// `Xaml_WindowedPopupClass` Windows 11 Explorer / Desktop context menus).
///
/// Uses lightweight out-of-context WinEvent hooks (`0.00%` idle CPU, zero game or anti-cheat
/// interference) to apply native GPU-antialiased rounded corners, theme-synced Light/Dark chrome,
/// Acrylic transient glass backdrop (on WinUI XAML popups), and a subtle glass-matched border.
pub struct Win32MenuStylerGuard {
    menu_hook: HWINEVENTHOOK,
    show_hook: HWINEVENTHOOK,
}

impl Win32MenuStylerGuard {
    pub fn install(dark_mode: bool) -> Self {
        STYLER_DARK_MODE.store(dark_mode, Ordering::Relaxed);
        crate::glass_menu::prewarm_shader();
        // SAFETY: Out-of-context WinEvent hooks (`WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS`),
        // cleanly unhooked in `Drop`. Never injects into any foreign process.
        let menu_hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_MENUPOPUPSTART,
                EVENT_SYSTEM_MENUPOPUPSTART,
                None,
                Some(menu_popup_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        let show_hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                None,
                Some(menu_popup_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        Self {
            menu_hook,
            show_hook,
        }
    }

    pub fn set_dark_mode(&self, dark_mode: bool) {
        STYLER_DARK_MODE.store(dark_mode, Ordering::Relaxed);
    }
}

impl Drop for Win32MenuStylerGuard {
    fn drop(&mut self) {
        // SAFETY: Unhooks the handles created by `SetWinEventHook` above.
        unsafe {
            if !self.menu_hook.is_invalid() {
                let _ = UnhookWinEvent(self.menu_hook);
            }
            if !self.show_hook.is_invalid() {
                let _ = UnhookWinEvent(self.show_hook);
            }
        }
    }
}

fn utf16_eq_ascii(slice: &[u16], ascii: &str) -> bool {
    slice.len() == ascii.len() && slice.iter().zip(ascii.bytes()).all(|(&w, b)| w == b as u16)
}

unsafe extern "system" fn menu_popup_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    // Only inspect window-level events (`OBJID_WINDOW == 0`) to skip child control noise instantly.
    if id_object != 0 || hwnd.is_invalid() || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return;
    }

    let mut class_buf = [0u16; 40];
    // SAFETY: Valid buffer length passed to `GetClassNameW`.
    let len = unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize;
    if len == 0 {
        return;
    }
    let cls = &class_buf[..len];

    let is_classic = utf16_eq_ascii(cls, "#32768");
    let is_xaml_popup = !is_classic && utf16_eq_ascii(cls, "Xaml_WindowedPopupClass");
    if !is_classic && !is_xaml_popup {
        return;
    }

    let is_dark = STYLER_DARK_MODE.load(Ordering::Relaxed);
    let corner_pref = DWMWCP_ROUND;
    let dark_val: i32 = if is_dark { 1 } else { 0 };
    // Crisp glass-matched hairline border (`COLORREF` = `0x00BBGGRR`).
    let border_color: u32 = if is_dark { 0x00_56504A } else { 0x00_FCF8F4 };

    // SAFETY: Standard documented DWM attributes applied safely to verified popup HWNDs.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&corner_pref).cast::<c_void>(),
            std::mem::size_of_val(&corner_pref) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            std::ptr::from_ref(&dark_val).cast::<c_void>(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            std::ptr::from_ref(&border_color).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        );
        if is_xaml_popup {
            // Enable native DWM Acrylic glass backdrop on Windows 11 Explorer / Desktop popups
            // (WinUI DirectComposition-safe; never applied to legacy GDI `#32768` menus!).
            let backdrop = DWMSBT_TRANSIENTWINDOW;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                std::ptr::from_ref(&backdrop).cast::<c_void>(),
                std::mem::size_of_val(&backdrop) as u32,
            );
        }
    }
}
