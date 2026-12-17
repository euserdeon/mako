//! What a desktop window shows: one picture with transparent pixels, composed by Windows over
//! the wallpaper. Only the parts that changed are sent, and nothing runs between two changes.

use mako_ui::ClipRect;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D11::{D3D11_BOX, ID3D11Texture2D};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionSurface, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};

use crate::dcomp::DCompContext;

pub(super) struct Surface {
    surface: IDCompositionSurface,
    _visual: IDCompositionVisual,
    _target: IDCompositionTarget,
    size: (usize, usize),
}

impl Surface {
    pub(super) fn new(
        gpu: &DCompContext,
        hwnd: HWND,
        size: (usize, usize),
    ) -> windows::core::Result<Self> {
        let device = gpu.composition();
        // SAFETY: `hwnd` is a window of this thread made without a redirection surface, and the
        // objects are kept together for as long as it shows them.
        unsafe {
            let surface = device.CreateSurface(
                size.0 as u32,
                size.1 as u32,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )?;
            let visual = device.CreateVisual()?;
            visual.SetContent(&surface)?;
            let target = device.CreateTargetForHwnd(hwnd, true)?;
            target.SetRoot(&visual)?;
            Ok(Self {
                surface,
                _visual: visual,
                _target: target,
                size,
            })
        }
    }

    pub(super) const fn size(&self) -> (usize, usize) {
        self.size
    }

    /// Sends the changed `parts` of `pixels`. The first time, they are to cover everything. An
    /// error means that the device is lost, and everything is to be made again.
    pub(super) fn send(
        &self,
        gpu: &DCompContext,
        pixels: &[u32],
        parts: &[ClipRect],
    ) -> windows::core::Result<()> {
        let (width, height) = self.size;
        debug_assert_eq!(pixels.len(), width * height);
        let turn = gpu.gpu().turn();
        for part in parts {
            let part = part.intersect(ClipRect::from_size(width, height));
            if part.is_empty() {
                continue;
            }
            let rect = RECT {
                left: part.x0,
                top: part.y0,
                right: part.x1,
                bottom: part.y1,
            };
            let first = part.y0 as usize * width + part.x0 as usize;
            // SAFETY: The texture is only written between `BeginDraw` and `EndDraw`, in the
            // part asked for. The source starts at the part's first pixel, and its rows are
            // `width` pixels apart, so the last one read is the part's last pixel.
            unsafe {
                let mut offset = POINT::default();
                let texture: ID3D11Texture2D =
                    self.surface.BeginDraw(Some(&rect), &raw mut offset)?;
                let to = D3D11_BOX {
                    left: offset.x as u32,
                    top: offset.y as u32,
                    front: 0,
                    right: (offset.x + part.x1 - part.x0) as u32,
                    bottom: (offset.y + part.y1 - part.y0) as u32,
                    back: 1,
                };
                turn.UpdateSubresource(
                    &texture,
                    0,
                    Some(&to),
                    pixels[first..].as_ptr().cast(),
                    (width * 4) as u32,
                    0,
                );
                drop(texture);
                self.surface.EndDraw()?;
            }
        }
        // SAFETY: Shows what was sent, all of it in one frame.
        unsafe { gpu.composition().Commit() }
    }
}
