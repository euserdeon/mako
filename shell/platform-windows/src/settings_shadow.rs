//! A macOS-style drop shadow for the Settings window.
//!
//! Settings draws its own rounded window shape (a composition clip), so DWM's frame, which
//! assumes Windows' small corners, is turned off for it. This window supplies the shadow
//! instead: a click-through, never-activated layered popup kept directly beneath Settings,
//! painted with a soft ambient shadow, a tight contact shadow and a hairline outline that all
//! follow the large corner radius. The area under the window itself stays clear, so the
//! translucent sidebar is not darkened.

use finder_render::primitives::Canvas;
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
const MARGIN: f32 = 44.0;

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
        let mut pixels = vec![0u32; (w * h) as usize];
        let s = look.dpi;
        let body = RectF::new(
            margin as f32,
            margin as f32,
            look.width as f32,
            look.height as f32,
        );
        {
            let mut canvas = Canvas::new(&mut pixels, w as usize, h as usize);
            // macOS: a wide ambient shadow that drops below, lighter when inactive, plus a
            // tight contact shadow hugging the edge.
            let (ambient, contact) = match (look.active, look.dark) {
                (true, true) => (0.55, 0.40),
                (true, false) => (0.32, 0.22),
                (false, true) => (0.32, 0.30),
                (false, false) => (0.16, 0.14),
            };
            canvas.draw_rounded_shadow(
                body,
                look.radius,
                36.0 * s,
                14.0 * s,
                (((ambient * 255.0) as u32) << 24) & 0xFF00_0000,
            );
            canvas.draw_rounded_shadow(
                body,
                look.radius,
                4.0 * s,
                1.0 * s,
                (((contact * 255.0) as u32) << 24) & 0xFF00_0000,
            );
        }
        // Clear under the window and lay a hairline just outside its edge, both following
        // the same rounded outline as the window's own clip.
        let outline = if look.dark {
            0xB0_000000u32
        } else {
            0x2E_000000u32
        };
        let line = s.max(1.0);
        for py in 0..h {
            for px in 0..w {
                let d = rounded_rect_distance(px as f32 + 0.5, py as f32 + 0.5, body, look.radius);
                let index = (py * w + px) as usize;
                let inside = (0.5 - d).clamp(0.0, 1.0);
                if inside > 0.0 {
                    pixels[index] = scale_premul(pixels[index], 1.0 - inside);
                }
                let ring = (d + 0.5).min(line - d + 0.5).clamp(0.0, 1.0);
                if ring > 0.0 {
                    pixels[index] = over(pixels[index], scale_premul(outline, ring));
                }
            }
        }
        upload_layered(self.hwnd, &pixels, x, y, w, h)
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

/// Scales every channel of a premultiplied pixel (which scales its alpha too).
fn scale_premul(px: u32, t: f32) -> u32 {
    [24u32, 16, 8, 0].into_iter().fold(0, |acc, shift| {
        acc | ((((px >> shift) & 0xFF) as f32 * t).round() as u32) << shift
    })
}

fn over(dst: u32, src: u32) -> u32 {
    let keep = 1.0 - (src >> 24) as f32 / 255.0;
    [24u32, 16, 8, 0].into_iter().fold(0, |acc, shift| {
        let v = ((src >> shift) & 0xFF) as f32 + ((dst >> shift) & 0xFF) as f32 * keep;
        acc | (v.round().min(255.0) as u32) << shift
    })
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
