//! A macOS-style drop shadow for the Settings window.
//!
//! Settings draws its own rounded window shape (a composition clip), so DWM's frame, which
//! assumes Windows' small corners, is turned off for it. This window supplies the shadow
//! instead: a click-through, never-activated layered popup kept directly beneath Settings,
//! painted with a soft ambient shadow, a tight contact shadow and a hairline outline that all
//! follow the large corner radius. The area under the window itself stays clear, so the
//! translucent sidebar is not darkened.

use shell_core::ScreenRect;
use shell_ui::RectF;
use std::cell::RefCell;
use windows::Win32::Foundation::RECT;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, WM_ACTIVATE, WM_DESTROY, WM_SHOWWINDOW,
    WM_WINDOWPOSCHANGED,
};
use windows::core::w;

thread_local! {
    /// The Settings window this thread hosts, and its shadow.
    static ATTACHED: RefCell<Option<Attached>> = const { RefCell::new(None) };
}

struct Attached {
    owner: HWND,
    shadow: SettingsShadow,
    radius: f32,
    active: bool,
    dark: bool,
}

/// Gives `owner` (a Settings window on this thread) a macOS shadow. Returns `false` when the
/// shadow window could not be made, so the caller keeps the system frame instead.
pub(crate) fn attach(owner: HWND, radius_dip: f32, dark: bool) -> bool {
    let Some(shadow) = SettingsShadow::new() else {
        return false;
    };
    ATTACHED.with(|cell| {
        *cell.borrow_mut() = Some(Attached {
            owner,
            shadow,
            radius: radius_dip,
            active: false,
            dark,
        })
    });
    true
}

pub(crate) fn set_dark(owner: HWND, dark: bool) {
    with_owner(owner, |a| a.dark = dark);
}

/// Called first thing for every message of a Settings window: keeps the shadow glued beneath
/// it. Never consumes the message and never borrows the window's own state, so it is safe
/// from re-entrant notifications too.
pub(crate) fn observe(owner: HWND, msg: u32, wparam: usize) {
    match msg {
        WM_ACTIVATE => with_owner(owner, |a| a.active = (wparam & 0xFFFF) != 0),
        WM_WINDOWPOSCHANGED | WM_SHOWWINDOW => with_owner(owner, |_| {}),
        WM_DESTROY => {
            ATTACHED.with(|cell| {
                let mut slot = cell.borrow_mut();
                if slot.as_ref().is_some_and(|a| a.owner == owner) {
                    *slot = None;
                }
            });
        }
        _ => {}
    }
}

fn with_owner(owner: HWND, update: impl FnOnce(&mut Attached)) {
    ATTACHED.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return;
        };
        let Some(a) = slot.as_mut().filter(|a| a.owner == owner) else {
            return;
        };
        update(a);
        // SAFETY: Read-only queries on this thread's own window.
        let frame = unsafe {
            let shown = IsWindowVisible(owner).as_bool()
                && !IsIconic(owner).as_bool()
                && !IsZoomed(owner).as_bool();
            let mut rc = RECT::default();
            (shown && GetWindowRect(owner, &mut rc).is_ok())
                .then(|| ScreenRect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
        };
        // SAFETY: Per-window DPI query on our own window.
        let dpi = match unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(owner) } {
            0 => 1.0,
            d => d as f32 / 96.0,
        };
        let (radius, active, dark) = ((a.radius * dpi).round(), a.active, a.dark);
        a.shadow.follow(owner, frame, radius, dpi, active, dark);
    });
}

/// Shadow reach around the window, in DIPs.
const MARGIN: f32 = 60.0;

#[derive(Clone, Copy, PartialEq)]
struct Look {
    width: i32,
    height: i32,
    radius: f32,
    dpi: f32,
    active: bool,
    dark: bool,
}

pub(crate) struct SettingsShadow {
    hwnd: HWND,
    painted: Option<Look>,
    visible: bool,
}

impl SettingsShadow {
    pub(crate) fn new() -> Option<Self> {
        // SAFETY: Registers a plain class (repeat registration fails harmlessly) and creates a
        // layered, click-through, non-activating popup owned by this thread.
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(shadow_wnd_proc),
                hInstance: module.into(),
                lpszClassName: w!("MakoSettingsShadow"),
                ..Default::default()
            };
            let _ = RegisterClassExW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("MakoSettingsShadow"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(module.into()),
                None,
            )
            .ok()?;
            Some(Self {
                hwnd,
                painted: None,
                visible: false,
            })
        }
    }

    /// Places the shadow under `owner`'s `frame` (physical screen pixels), repainting only
    /// when its size or look changed. `None` hides it (minimized, maximized, hidden).
    pub(crate) fn follow(
        &mut self,
        owner: HWND,
        frame: Option<ScreenRect>,
        radius: f32,
        dpi: f32,
        active: bool,
        dark: bool,
    ) {
        let Some(frame) = frame.filter(|f| f.width > 0 && f.height > 0) else {
            if self.visible {
                // SAFETY: Hides this thread's own shadow window.
                let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                self.visible = false;
            }
            return;
        };
        let margin = (MARGIN * dpi).round() as i32;
        let look = Look {
            width: frame.width,
            height: frame.height,
            radius,
            dpi,
            active,
            dark,
        };
        let (x, y) = (frame.x - margin, frame.y - margin);
        let (w, h) = (frame.width + margin * 2, frame.height + margin * 2);
        if self.painted != Some(look) && self.paint(look, margin, x, y, w, h) {
            self.painted = Some(look);
        }
        // SAFETY: Moves our own shadow directly beneath the Settings window without
        // activating either window.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(owner),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
        self.visible = true;
    }

    fn paint(&self, look: Look, margin: i32, x: i32, y: i32, w: i32, h: i32) -> bool {
        let pixels = render(look, margin, w, h);
        upload_layered(self.hwnd, &pixels, x, y, w, h)
    }
}

/// The shadow bitmap (premultiplied black) for a window of `look`'s size, `margin` px around.
fn render(look: Look, margin: i32, w: i32, h: i32) -> Vec<u32> {
    {
        let mut pixels = vec![0u32; (w * h) as usize];
        let s = look.dpi;
        let body = RectF::new(
            margin as f32,
            margin as f32,
            look.width as f32,
            look.height as f32,
        );
        // macOS: a wide, soft ambient shadow that sinks a little below the window, plus a tight
        // contact shadow hugging its edge; both lighter when the window is inactive. Each is a
        // Gaussian-blurred copy of the window shape, so there is no hard band anywhere.
        let (ambient, contact) = match (look.active, look.dark) {
            (true, true) => (0.50, 0.32),
            (true, false) => (0.26, 0.16),
            (false, true) => (0.30, 0.22),
            (false, false) => (0.14, 0.10),
        };
        let (ambient_sigma, ambient_drop) = (14.0 * s, 10.0 * s);
        let (contact_sigma, contact_drop) = (1.5 * s, 1.0 * s);
        // A barely-there hairline: it separates the window from same-coloured backgrounds
        // without reading as a drawn outline.
        let outline = if look.dark { 0.30 } else { 0.10 };
        let line = s.max(1.0);
        for py in 0..h {
            let fy = py as f32 + 0.5;
            for px in 0..w {
                let fx = px as f32 + 0.5;
                let d = rounded_rect_distance(fx, fy, body, look.radius);
                // Under the window itself stays clear, so the translucent sidebar is untouched.
                let outside = (d + 0.5).clamp(0.0, 1.0);
                if outside <= 0.0 {
                    continue;
                }
                let far = rounded_rect_distance(fx, fy - ambient_drop, body, look.radius);
                let near = rounded_rect_distance(fx, fy - contact_drop, body, look.radius);
                let shadow = 1.0
                    - (1.0 - ambient * gaussian_edge(far, ambient_sigma))
                        * (1.0 - contact * gaussian_edge(near, contact_sigma));
                let ring = (d + 0.5).min(line - d + 0.5).clamp(0.0, 1.0) * outline;
                let alpha = (1.0 - (1.0 - shadow) * (1.0 - ring)) * outside;
                pixels[(py * w + px) as usize] = ((alpha * 255.0).round() as u32) << 24;
            }
        }
        pixels
    }
}

unsafe extern "system" fn shadow_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    // SAFETY: Default handling for our own plain popup.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

impl Drop for SettingsShadow {
    fn drop(&mut self) {
        // SAFETY: Destroys our own window on its thread.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

fn rounded_rect_distance(px: f32, py: f32, rect: RectF, radius: f32) -> f32 {
    let qx = (px - rect.center_x()).abs() - (rect.width * 0.5 - radius);
    let qy = (py - rect.center_y()).abs() - (rect.height * 0.5 - radius);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - radius
}

/// Coverage of a Gaussian-blurred edge at signed distance `d` (0.5 on the edge).
fn gaussian_edge(d: f32, sigma: f32) -> f32 {
    0.5 * (1.0 - erf(d / (sigma * std::f32::consts::SQRT_2)))
}

/// Abramowitz–Stegun 7.1.26 approximation of erf (max error 1.5e-7).
fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let poly = t
        * (0.254_829_6
            + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152_1 + t * 1.061_405_4))));
    (1.0 - poly * (-x * x).exp()).copysign(x)
}

/// Pushes premultiplied BGRA `pixels` to a layered window with per-pixel alpha.
fn upload_layered(hwnd: HWND, pixels: &[u32], x: i32, y: i32, w: i32, h: i32) -> bool {
    // SAFETY: Standard 32bpp top-down DIB section, selected into a memory DC for the
    // duration of `UpdateLayeredWindow`; every GDI object is released before returning.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let ok = match CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) if !bits.is_null() => {
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
                let previous = SelectObject(memory, HGDIOBJ(bitmap.0));
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let ok = UpdateLayeredWindow(
                    hwnd,
                    Some(screen),
                    Some(&POINT { x, y }),
                    Some(&SIZE { cx: w, cy: h }),
                    Some(memory),
                    Some(&POINT { x: 0, y: 0 }),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
                .is_ok();
                SelectObject(memory, previous);
                let _ = DeleteObject(HGDIOBJ(HBITMAP(bitmap.0).0));
                ok
            }
            _ => false,
        };
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(pixels: &[u32], w: i32, x: i32, y: i32) -> f32 {
        (pixels[(y * w + x) as usize] >> 24) as f32 / 255.0
    }

    #[test]
    fn shadow_fades_smoothly_below_the_window_with_no_hard_band() {
        let look = Look {
            width: 400,
            height: 300,
            radius: 26.0,
            dpi: 1.0,
            active: true,
            dark: true,
        };
        let margin = 60;
        let (w, h) = (400 + margin * 2, 300 + margin * 2);
        let pixels = render(look, margin, w, h);
        let column = w / 2;
        let bottom = margin + 300;
        // Under the window: clear.
        assert_eq!(alpha_at(&pixels, w, column, margin + 150), 0.0);
        // Below it: strongest near the edge, then strictly fading out, never a flat plateau.
        let mut previous = alpha_at(&pixels, w, column, bottom + 2);
        assert!(previous < 0.6, "soft at the edge: {previous}");
        for y in bottom + 3..bottom + 50 {
            let a = alpha_at(&pixels, w, column, y);
            assert!(a <= previous, "fades at y={y}: {a} > {previous}");
            previous = a;
        }
        assert!(previous < 0.03, "gone by the margin: {previous}");
        // The sides are lighter than the bottom (the shadow sinks below).
        let side = alpha_at(&pixels, w, margin + 400 + 4, margin + 150);
        assert!(
            side < alpha_at(&pixels, w, column, bottom + 4),
            "side {side}"
        );
    }
}
