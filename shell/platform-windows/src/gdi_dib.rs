//! Shared RAII wrapper over a 32-bit top-down BGRA Win32 `DIBSection` + memory `HDC`.
//!
//! Replaces the duplicate `WindowDib` / `DibSurface` wrappers across app window hosts and
//! layered fallback presenters.

use std::ffi::c_void;

use shell_core::ScreenRect;
use shell_ports::PortError;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SRCCOPY, SelectObject,
};

pub(crate) struct DibSurface {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    width: u32,
    height: u32,
}

impl DibSurface {
    pub(crate) fn new(width: u32, height: u32) -> Result<Self, PortError> {
        let w = width.max(1);
        let h = height.max(1);
        // SAFETY: Creates a screen-compatible memory DC owned until `Drop`.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return Err(PortError::OsError {
                op: "CreateCompatibleDC",
                message: "returned null HDC".to_string(),
            });
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw_bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: Allocates a reusable 32-bit top-down BGRA DIB section owned until `Drop`.
        let bitmap =
            unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0) }
                .map_err(|e| {
                    let _ = unsafe { DeleteDC(mem_dc) };
                    PortError::OsError {
                        op: "CreateDIBSection",
                        message: e.to_string(),
                    }
                })?;
        if raw_bits.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
            }
            return Err(PortError::OsError {
                op: "CreateDIBSection",
                message: "null pixel pointer".to_string(),
            });
        }
        // SAFETY: Selects our DIB into `mem_dc`; restored in `Drop`.
        let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(bitmap.0)) };
        Ok(Self {
            mem_dc,
            bitmap,
            old_obj,
            bits: raw_bits.cast::<u32>(),
            width: w,
            height: h,
        })
    }

    #[inline]
    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    #[inline]
    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub(crate) fn mem_dc(&self) -> HDC {
        self.mem_dc
    }

    #[inline]
    pub(crate) fn pixels_mut(&mut self) -> &mut [u32] {
        let len = (self.width as usize) * (self.height as usize);
        // SAFETY: `self.bits` covers `self.width * self.height` valid `u32` elements.
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    pub(crate) fn copy_rect(&mut self, src: &[u32], src_w: usize, rect: ScreenRect) {
        let x0 = rect.x.max(0) as usize;
        let y0 = rect.y.max(0) as usize;
        let x1 = (rect.right().min(self.width as i32)).max(0) as usize;
        let y1 = (rect.bottom().min(self.height as i32)).max(0) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let dw = self.width as usize;
        let dst = self.pixels_mut();
        let span = x1 - x0;
        for y in y0..y1 {
            let s_off = y * src_w + x0;
            let d_off = y * dw + x0;
            if s_off + span <= src.len() && d_off + span <= dst.len() {
                dst[d_off..d_off + span].copy_from_slice(&src[s_off..s_off + span]);
            }
        }
    }

    pub(crate) fn blit_rect(&self, dst_dc: HDC, rect: ScreenRect) {
        if rect.is_empty() {
            return;
        }
        // SAFETY: Copies the requested dirty rectangle from our memory DC into `dst_dc`.
        let _ = unsafe {
            BitBlt(
                dst_dc,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                Some(self.mem_dc),
                rect.x,
                rect.y,
                SRCCOPY,
            )
        };
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        // SAFETY: Restores previous GDI object and frees DIB + memory DC.
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                }
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
        }
    }
}
