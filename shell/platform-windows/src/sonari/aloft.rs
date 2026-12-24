//! A tab off its window, on its way over the screen.
//!
//! Inside the window the held tab is drawn in glass, in a layer over the page (`show_ghost`); a layer
//! ends where its window does, so out of it the tab goes in a small window of its own, which takes
//! neither the mouse nor the keyboard and is gone when the tab is let go.

use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::gdi_dib::DibSurface;

const CLASS: PCWSTR = w!("MakoSonariTabAloft");

pub(super) struct Aloft {
    hwnd: HWND,
    picture: DibSurface,
    shown: bool,
}

impl Aloft {
    /// A window for a picture of `width` by `height`.
    pub(super) fn new(width: u32, height: u32) -> Option<Self> {
        let picture = DibSurface::new(width, height).ok()?;
        // SAFETY: A small window of this thread's, of a class with no resources, never activated and
        // passed through by the mouse.
        let hwnd = unsafe {
            let module = GetModuleHandleW(None).ok()?;
            let class = WNDCLASSW { lpfnWndProc: Some(aloft_proc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() };
            // Refused when it is known already.
            let _ = RegisterClassW(&class);
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            CreateWindowExW(style, CLASS, None, WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None::<*const c_void>).ok()?
        };
        Some(Self { hwnd, picture, shown: false })
    }

    pub(super) fn fits(&self, width: u32, height: u32) -> bool {
        self.picture.width() == width && self.picture.height() == height
    }

    /// Shows `pixels` (premultiplied, of the size it was made for) with their corner at `at` of the
    /// screen.
    pub(super) fn show(&mut self, at: (i32, i32), pixels: &[u32]) {
        let held = self.picture.pixels_mut();
        let count = held.len().min(pixels.len());
        held[..count].copy_from_slice(&pixels[..count]);
        let size = SIZE { cx: self.picture.width() as i32, cy: self.picture.height() as i32 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        // SAFETY: This thread's own window, and a picture alive through the call.
        unsafe {
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&POINT { x: at.0, y: at.1 }),
                Some(&size),
                Some(self.picture.mem_dc()),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if !std::mem::replace(&mut self.shown, true) {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }
}

impl Drop for Aloft {
    fn drop(&mut self) {
        // SAFETY: This thread's own window.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

extern "system" fn aloft_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: What any window does.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
