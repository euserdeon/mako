//! A macOS-style drop shadow for the Settings window.
//!
//! Settings draws its own rounded window shape (a composition clip), so DWM's frame, which
//! assumes Windows' small corners, is turned off for it. This window supplies the shadow
//! instead: a click-through, never-activated layered popup kept directly beneath Settings,
//! painted with a soft ambient shadow, and a faint contact shadow that both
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
    HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetWindowLongW, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, WM_ACTIVATE,
    WM_DESTROY, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_SHOWWINDOW, WM_WINDOWPOSCHANGED,
};
use windows::core::w;

thread_local! {
    /// Shadow windows hosted by this thread, keyed by their owner HWND.
    static ATTACHED: RefCell<Vec<Attached>> = const { RefCell::new(Vec::new()) };
}

struct Attached {
    owner: HWND,
    shadow: SettingsShadow,
    radius: f32,
    active: bool,
    dark: bool,
    /// True while the user is actively dragging/resizing (`WM_ENTERSIZEMOVE..WM_EXITSIZEMOVE`).
    /// Keeps the staging DIB allocated across resize steps, then releases it back to 0 bytes idle.
    resizing: bool,
}

/// Gives `owner` (a Settings window on this thread) a macOS shadow. Returns `false` when the
/// shadow window could not be made, so the caller keeps the system frame instead.
pub(crate) fn attach(owner: HWND, radius_dip: f32, dark: bool) -> bool {
    let Some(shadow) = SettingsShadow::new() else {
        return false;
    };
    ATTACHED.with(|cell| {
        let mut list = cell.borrow_mut();
        list.retain(|a| a.owner != owner);
        list.push(Attached {
            owner,
            shadow,
            radius: radius_dip,
            active: false,
            dark,
            resizing: false,
        });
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
        WM_ENTERSIZEMOVE => update_attached(owner, |a| a.resizing = true),
        WM_EXITSIZEMOVE => update_attached(owner, |a| {
            a.resizing = false;
            a.shadow.release_surface();
        }),
        WM_DESTROY => {
            ATTACHED.with(|cell| {
                cell.borrow_mut().retain(|a| a.owner != owner);
            });
        }
        _ => {}
    }
}

fn update_attached(owner: HWND, update: impl FnOnce(&mut Attached)) {
    ATTACHED.with(|cell| {
        let Ok(mut list) = cell.try_borrow_mut() else {
            return;
        };
        if let Some(a) = list.iter_mut().find(|a| a.owner == owner) {
            update(a);
        }
    });
}

fn with_owner(owner: HWND, update: impl FnOnce(&mut Attached)) {
    ATTACHED.with(|cell| {
        let Ok(mut list) = cell.try_borrow_mut() else {
            return;
        };
        let Some(a) = list.iter_mut().find(|a| a.owner == owner) else {
            return;
        };
        update(a);
        // SAFETY: Read-only queries on this thread's own window.
        let frame = unsafe {
            // Maximized or in full screen, it has no edge to cast a shadow from.
            let full_screen =
                crate::app_window::is_full_screen_style(GetWindowLongW(owner, GWL_STYLE) as u32);
            let shown = IsWindowVisible(owner).as_bool()
                && !IsIconic(owner).as_bool()
                && !IsZoomed(owner).as_bool()
                && !full_screen;
            let mut rc = RECT::default();
            (shown && GetWindowRect(owner, &mut rc).is_ok())
                .then(|| ScreenRect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
        };
        // SAFETY: Per-window DPI query on our own window.
        let dpi = match unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(owner) } {
            0 => 1.0,
            d => d as f32 / 96.0,
        };
        let (radius, active, dark, resizing) =
            ((a.radius * dpi).round(), a.active, a.dark, a.resizing);
        a.shadow.follow(owner, frame, radius, dpi, active, dark, resizing);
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
    /// The bitmap the shadow is painted into, kept from one size to the next.
    surface: Option<Surface>,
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
                surface: None,
            })
        }
    }

    /// Places the shadow under `owner`'s `frame` (physical screen pixels), repainting only
    /// when its size or look changed. `None` hides it (minimized, maximized, hidden).
    ///
    /// When `keep_surface` is `false` (idle outside an active drag-resize), the GDI DIB staging
    /// bitmap is released immediately after `UpdateLayeredWindow` hands the shadow pixels to DWM.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn follow(
        &mut self,
        owner: HWND,
        frame: Option<ScreenRect>,
        radius: f32,
        dpi: f32,
        active: bool,
        dark: bool,
        keep_surface: bool,
    ) {
        let Some(frame) = frame.filter(|f| f.width > 0 && f.height > 0) else {
            if self.visible {
                // SAFETY: Hides this thread's own shadow window.
                let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                self.visible = false;
            }
            // Hidden (minimized, maximized): nothing to paint, so its bitmap goes too.
            self.surface = None;
            self.painted = None;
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
        if self.painted != Some(look) && self.paint(look, margin, x, y, w, h, keep_surface) {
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

    /// Drops the GDI DIB staging surface so an idle window holds 0 bytes of shadow staging RAM.
    pub(crate) fn release_surface(&mut self) {
        self.surface = None;
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        look: Look,
        margin: i32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        keep_surface: bool,
    ) -> bool {
        if !self.surface.as_ref().is_some_and(|s| s.holds(w, h)) {
            // Dropped first, so the old bitmap is gone before the new one is made.
            self.surface = None;
            let (sw, sh) = surface_alloc_size(w, h, keep_surface);
            self.surface = Surface::new(sw, sh);
        }
        let Some(surface) = self.surface.as_mut() else {
            return false;
        };
        let stride = surface.width as usize;
        render_into(surface.pixels(), stride, look, margin, w, h);
        let ok = surface.present(self.hwnd, x, y, w, h);
        // `UpdateLayeredWindow` already copied the layered bitmap into DWM synchronously.
        // Outside an interactive resize drag, drop our CPU DIB section immediately to free 8–15 MiB.
        if !keep_surface {
            self.surface = None;
        }
        ok
    }
}

/// How the shadow falls around a window: what one pixel of it is.
struct Shade {
    body: RectF,
    radius: f32,
    corner_span: f32,
    ambient: f32,
    contact: f32,
    ambient_sigma: f32,
    ambient_drop: f32,
    contact_sigma: f32,
    contact_drop: f32,
}

impl Shade {
    fn of(look: Look, margin: i32) -> Self {
        let s = look.dpi;
        // macOS: a wide, soft ambient shadow that sinks a little below the window, plus a tight
        // contact shadow hugging its edge; both lighter when the window is inactive. Each is a
        // Gaussian-blurred copy of the window shape, so there is no hard band anywhere.
        let (ambient, contact) = match (look.active, look.dark) {
            (true, true) => (0.50, 0.14),
            (true, false) => (0.26, 0.08),
            (false, true) => (0.30, 0.09),
            (false, false) => (0.14, 0.05),
        };
        let corner_span = tidal_glass::math::continuous_corner_span(
            tidal_glass::math::Vec2::new(look.width as f32 * 0.5, look.height as f32 * 0.5),
            look.radius,
        );
        Self {
            body: RectF::new(
                margin as f32,
                margin as f32,
                look.width as f32,
                look.height as f32,
            ),
            radius: look.radius,
            corner_span,
            ambient,
            contact,
            ambient_sigma: 14.0 * s,
            ambient_drop: 10.0 * s,
            // Wider and fainter than an outline: macOS draws no line around app windows.
            contact_sigma: 3.0 * s,
            contact_drop: 1.5 * s,
        }
    }

    /// The pixel whose centre is `(fx, fy)`: premultiplied black.
    fn at(&self, fx: f32, fy: f32) -> u32 {
        let d = rounded_rect_distance(fx, fy, self.body, self.radius);
        // Under the window itself stays clear, so the translucent sidebar is untouched.
        let outside = (d + 0.5).clamp(0.0, 1.0);
        if outside <= 0.0 {
            return 0;
        }
        let far = rounded_rect_distance(fx, fy - self.ambient_drop, self.body, self.radius);
        let near = rounded_rect_distance(fx, fy - self.contact_drop, self.body, self.radius);
        let shadow = 1.0
            - (1.0 - self.ambient * gaussian_edge(far, self.ambient_sigma))
                * (1.0 - self.contact * gaussian_edge(near, self.contact_sigma));
        let alpha = shadow * outside;
        ((alpha * 255.0).round() as u32) << 24
    }

    /// How far a row is past the body's straight sides, for the window's edge and for each of
    /// the two shadows cast from above it. None of them above zero: the row crosses the body
    /// between its corners.
    fn rows_past(&self, fy: f32) -> [f32; 3] {
        let (centre, height) = (self.body.center_y(), self.body.height);
        [fy, fy - self.ambient_drop, fy - self.contact_drop]
            .map(|y| overhang(y, centre, height, self.corner_span))
    }
}

/// The shadow bitmap (premultiplied black) for a window of `look`'s size, `margin` px around.
#[cfg(test)]
fn render(look: Look, margin: i32, w: i32, h: i32) -> Vec<u32> {
    let mut pixels = vec![0u32; (w * h) as usize];
    render_into(&mut pixels, w as usize, look, margin, w, h);
    pixels
}

/// Paints the shadow into the top-left `w` by `h` of `pixels`, whose rows are `stride` wide.
/// Every pixel there is written, so what the buffer held before does not matter.
///
/// Only the corners are worked out pixel by pixel. Between them the shadow is the same all the
/// way along a side: a row that crosses the body between its corners is the same as the row
/// above, and the pixels above or below the body between its corners are one value a row. Both
/// follow from the distance itself (it stops depending on the other axis there), so the bitmap
/// is the same to the bit as shading every pixel, and a resize costs the corners, not the area.
fn render_into(pixels: &mut [u32], stride: usize, look: Look, margin: i32, w: i32, h: i32) {
    let (w, h) = (w.max(0) as usize, h.max(0) as usize);
    if w == 0 || h == 0 {
        return;
    }
    let shade = Shade::of(look, margin);
    // The columns that lie between the body's corners. Under them the body covers the pixel
    // only if the corner radius is at least the half pixel the edge is softened by.
    let between = |px: usize| {
        overhang(
            px as f32 + 0.5,
            shade.body.center_x(),
            shade.body.width,
            shade.corner_span,
        ) <= 0.0
    };
    let (left, right) = match (0..w).find(|&px| between(px)) {
        Some(first) if shade.corner_span >= 0.5 => {
            let last = (first..w).rfind(|&px| between(px)).unwrap_or(first);
            (first, last + 1)
        }
        _ => (w, w),
    };
    // The last row found to cross the body between its corners: the next one is a copy.
    let mut straight: Option<usize> = None;
    for py in 0..h {
        let fy = py as f32 + 0.5;
        let past = shade.rows_past(fy);
        let start = py * stride;
        if left < right && past.iter().all(|&q| q <= 0.0) {
            if let Some(from) = straight {
                pixels.copy_within(from * stride..from * stride + w, start);
                continue;
            }
            straight = Some(py);
        }
        let row = &mut pixels[start..start + w];
        for (px, pixel) in row.iter_mut().enumerate().take(left) {
            *pixel = shade.at(px as f32 + 0.5, fy);
        }
        if left < right {
            if past[0] <= 0.0 {
                // Under the body.
                row[left..right].fill(0);
            } else if past[1] > 0.0 && past[2] > 0.0 {
                // Above or below it, clear of the corners: one value all the way along.
                row[left..right].fill(shade.at(left as f32 + 0.5, fy));
            } else {
                for (px, pixel) in row.iter_mut().enumerate().take(right).skip(left) {
                    *pixel = shade.at(px as f32 + 0.5, fy);
                }
            }
        }
        for (px, pixel) in row.iter_mut().enumerate().skip(right) {
            *pixel = shade.at(px as f32 + 0.5, fy);
        }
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
    tidal_glass::math::sdf_continuous_rect(
        tidal_glass::math::Vec2::new(px - rect.center_x(), py - rect.center_y()),
        tidal_glass::math::Vec2::new(rect.width * 0.5, rect.height * 0.5),
        radius,
    )
}

/// How far `p` is past the straight part of a side `span` long about `centre`: above zero, it
/// is level with a corner.
fn overhang(p: f32, centre: f32, span: f32, radius: f32) -> f32 {
    (p - centre).abs() - (span * 0.5 - radius)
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

/// A size at least `needed`, with room to grow: a window being dragged larger asks for a few
/// pixels more at every step, and a new bitmap at each one is what made resizing slow.
fn roomy(needed: i32) -> i32 {
    const STEP: i32 = 128;
    (needed.max(1) + STEP - 1) / STEP * STEP
}

/// Whether a side `have` long holds `need` pixels without being far longer than they call for:
/// a window made much smaller gives the memory back.
fn fits(have: i32, need: i32) -> bool {
    need <= have && have <= roomy(need) + 256
}

/// Allocates exact dimensions for one-shot idle paints and `roomy` padded dimensions while
/// interactively resizing so drag-resize frames avoid reallocating the DIB section.
fn surface_alloc_size(w: i32, h: i32, keep_surface: bool) -> (i32, i32) {
    if keep_surface {
        (roomy(w), roomy(h))
    } else {
        (w.max(1), h.max(1))
    }
}

/// The bitmap the shadow is painted into and shown from: a 32bpp top-down DIB section selected
/// into a memory DC, kept while actively resizing and released once idle.
struct Surface {
    memory: HDC,
    bitmap: HBITMAP,
    /// What the memory DC held before the bitmap was selected into it.
    previous: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Surface {
    /// A surface with exact room for `width` by `height` pixels, or `None` if GDI would not make one.
    fn new(width: i32, height: i32) -> Option<Self> {
        let (width, height) = (width.max(1), height.max(1));
        // SAFETY: A memory DC and a standard 32bpp top-down DIB section selected into it. Both
        // are released in `Drop`, or right here if the section could not be made.
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            match CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) if !bits.is_null() => {
                    let previous = SelectObject(memory, HGDIOBJ(bitmap.0));
                    Some(Self {
                        memory,
                        bitmap,
                        previous,
                        bits: bits.cast::<u32>(),
                        width,
                        height,
                    })
                }
                Ok(bitmap) => {
                    let _ = DeleteObject(HGDIOBJ(bitmap.0));
                    let _ = DeleteDC(memory);
                    None
                }
                Err(_) => {
                    let _ = DeleteDC(memory);
                    None
                }
            }
        }
    }

    /// Whether a `w` by `h` shadow fits, without the surface being far larger than it needs.
    fn holds(&self, w: i32, h: i32) -> bool {
        fits(self.width, w) && fits(self.height, h)
    }

    /// The surface's pixels, premultiplied BGRA, `width` to a row.
    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: `bits` is the DIB section's own memory, `width * height` pixels of it, alive
        // until `Drop`; GDI never draws into it, and `&mut self` keeps this the only view.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }

    /// Shows the top-left `w` by `h` of the surface as the layered window, at `(x, y)`.
    fn present(&self, hwnd: HWND, x: i32, y: i32, w: i32, h: i32) -> bool {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: Our own layered window, fed from our own memory DC; the screen DC is released
        // before returning.
        unsafe {
            let screen = GetDC(None);
            let ok = UpdateLayeredWindow(
                hwnd,
                Some(screen),
                Some(&POINT { x, y }),
                Some(&SIZE { cx: w, cy: h }),
                Some(self.memory),
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok();
            ReleaseDC(None, screen);
            ok
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: Puts back what the DC held, then releases the bitmap and the DC we made.
        unsafe {
            SelectObject(self.memory, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.memory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(pixels: &[u32], w: i32, x: i32, y: i32) -> f32 {
        (pixels[(y * w + x) as usize] >> 24) as f32 / 255.0
    }

    /// The shadow with every pixel shaded on its own: what `render_into` must match.
    fn render_every_pixel(look: Look, margin: i32, w: i32, h: i32) -> Vec<u32> {
        let shade = Shade::of(look, margin);
        let mut pixels = vec![0u32; (w * h) as usize];
        for py in 0..h {
            for px in 0..w {
                pixels[(py * w + px) as usize] = shade.at(px as f32 + 0.5, py as f32 + 0.5);
            }
        }
        pixels
    }

    #[test]
    fn the_shadow_is_the_same_to_the_bit_as_shading_every_pixel() {
        // Ordinary windows at each scale, then the shapes where the shortcut has least to
        // stand on: corners that meet, a radius smaller than the shadows' drop, none at all,
        // and odd sizes.
        let shapes: [(i32, i32, f32, f32); 9] = [
            (400, 300, 26.0, 1.0),
            (611, 437, 39.0, 1.5),
            (800, 600, 52.0, 2.0),
            (333, 271, 32.5, 1.25),
            (60, 40, 26.0, 1.0),
            (52, 300, 26.0, 1.0),
            (300, 200, 4.0, 1.0),
            (300, 200, 0.25, 1.0),
            (1, 1, 26.0, 1.0),
        ];
        for (width, height, radius, dpi) in shapes {
            for (active, dark) in [(true, true), (true, false), (false, true), (false, false)] {
                let look = Look {
                    width,
                    height,
                    radius,
                    dpi,
                    active,
                    dark,
                };
                let margin = (MARGIN * dpi).round() as i32;
                let (w, h) = (width + margin * 2, height + margin * 2);
                assert!(
                    render(look, margin, w, h) == render_every_pixel(look, margin, w, h),
                    "{width}x{height} r{radius} at {dpi}x, active {active}, dark {dark}"
                );
            }
        }
    }

    #[test]
    fn a_wider_surface_gets_the_same_shadow_and_nothing_left_over_from_before() {
        let look = Look {
            width: 300,
            height: 200,
            radius: 26.0,
            dpi: 1.0,
            active: true,
            dark: false,
        };
        let margin = 60;
        let (w, h) = (300 + margin * 2, 200 + margin * 2);
        let stride = roomy(w) as usize;
        let mut surface = vec![0xDEAD_BEEFu32; stride * roomy(h) as usize];
        render_into(&mut surface, stride, look, margin, w, h);
        let whole = render_every_pixel(look, margin, w, h);
        for y in 0..h as usize {
            assert!(
                surface[y * stride..y * stride + w as usize]
                    == whole[y * w as usize..(y + 1) * w as usize],
                "row {y}"
            );
        }
    }

    #[test]
    fn a_surface_has_room_to_grow_and_lets_go_when_far_too_large() {
        assert_eq!(roomy(1), 128);
        assert_eq!(roomy(128), 128);
        assert_eq!(roomy(129), 256);
        // Growing a few pixels at a time stays within one size for a while.
        assert_eq!(roomy(700), roomy(760));
        assert!(fits(roomy(700), 760));
        assert!(fits(roomy(700), 500), "a little smaller keeps it");
        assert!(!fits(roomy(700), 769), "too small");
        assert!(!fits(roomy(1400), 300), "far too large");
        assert_eq!(surface_alloc_size(700, 500, false), (700, 500));
        assert_eq!(surface_alloc_size(700, 500, true), (roomy(700), roomy(500)));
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
