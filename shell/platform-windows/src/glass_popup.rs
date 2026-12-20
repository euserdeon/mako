//! Shared Win32 Liquid Glass popup surface bootstrap for floating shell overlays
//! (`alerts`, `hud`, `island`, `switcher`).
//!
//! Centralizes the three invariants every floating glass overlay relies on:
//! 1. `WDA_NONE` display affinity so screen capture sees the overlay and `dwm_capture` never regresses.
//! 2. `DwmVisual` exclusion (`set_excluded_from_live_preview`) + `MenuShader` creation with clean
//!    rollback when shader creation fails.
//! 3. `HostBackdrop::new_menu` plain-glass fallback using the unified `MenuPalette` and `DockTheme`.

use shell_core::{DockTheme, ScreenRect};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_NONE};

use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::glass_menu::gpu::MenuShader;
use crate::menu_styler::MenuPalette;
use crate::probe_dwm_visual::set_excluded_from_live_preview;

/// Keeps `hwnd` visible to screen capture (`WDA_NONE`) so `dwm_capture` never regresses.
pub(crate) fn configure_capture_visible(hwnd: HWND) {
    // SAFETY: `hwnd` is a top-level popup window owned by the calling thread.
    let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };
}

/// Attempts to attach a live `MenuShader` backed by DWM visual capture to `hwnd`.
///
/// Excludes `hwnd` from the DWM live preview before creating the shader so the overlay does not
/// refract itself, waits briefly for the initial swap-chain frame latency handle, and automatically
/// rolls back the live-preview exclusion if shader creation fails.
pub(crate) fn try_create_dwm_shader(
    dcomp: Option<&DCompContext>,
    hwnd: HWND,
    rect: ScreenRect,
    capture: Option<&CaptureSource>,
    diag_tag: &str,
) -> Option<Box<MenuShader>> {
    let ctx = dcomp?;
    let cap = capture?;
    if !cap.uses_dwm_visual() || !set_excluded_from_live_preview(hwnd, true) {
        return None;
    }
    match MenuShader::new(ctx, hwnd, rect, Some(cap)) {
        Ok(shader) => {
            if let Some(ready) = shader.waitable_handle() {
                // SAFETY: `ready` is the newly created swap chain's own frame-latency waitable event.
                let _ = unsafe { WaitForSingleObject(ready, 100) };
            }
            Some(Box::new(shader))
        }
        Err(err) => {
            crate::shell_diag(&format!("{diag_tag}: glass shader: {err}"));
            set_excluded_from_live_preview(hwnd, false);
            None
        }
    }
}

/// Creates a frosted `HostBackdrop` fallback for a floating glass popup window using the active
/// `DockTheme` and `MenuPalette`.
pub(crate) fn create_plain_glass_backdrop(
    dcomp: Option<&DCompContext>,
    hwnd: HWND,
    rect: ScreenRect,
    theme: &DockTheme,
    base_tint: [f32; 4],
    base_blur: f32,
    diag_tag: &str,
) -> Option<HostBackdrop> {
    let dxgi = dcomp?
        .dxgi_device()
        .inspect_err(|err| crate::shell_diag(&format!("{diag_tag}: DXGI device: {err}")))
        .ok()?;
    let (tint, tone_curve) = MenuPalette::for_dock_theme(theme).plain(theme, base_tint);
    HostBackdrop::new_menu(
        hwnd,
        rect,
        &dxgi,
        theme.mode,
        tint,
        theme.glass.blurred(theme.mode, base_blur),
        theme.glass.saturation_boost,
        tone_curve,
    )
    .inspect_err(|err| crate::shell_diag(&format!("{diag_tag}: plain glass: {err}")))
    .ok()
}
