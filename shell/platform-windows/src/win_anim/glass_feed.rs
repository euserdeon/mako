//! The window-animation overlay's frames, handed to the Dock's glass as they are drawn.
//!
//! The glass sees the desktop through DWM's shared visual, which takes in a window shown or moved
//! only when it is rebuilt, and each rebuild stalls the glass ~100 ms: more than half of an
//! activation, the part where the window moves most. So the overlay stays out of that visual for
//! good, and each frame is copied, where the glass's crops are, into a texture the capture draws
//! over the desktop (`CaptureSource::feed_overlay`). A Genie is not handed over: it goes into
//! the Dock itself, and seeing it again in the glass behind the icons reads as a glitch.

use std::sync::Arc;

use shell_core::ScreenRect;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};

use crate::dock_capture::{CaptureSource, CropLock, SharedCrop, intersection};

pub(super) struct GlassFeed {
    /// The texture handed over: as large as the overlay's surface, each part at its place there.
    crop: Option<Arc<SharedCrop>>,
    /// The parts copied for the frame about to be presented (screen px).
    copied: Vec<ScreenRect>,
    /// Whether the capture has a frame of ours.
    feeding: bool,
}

impl GlassFeed {
    pub(super) const fn new() -> Self {
        Self {
            crop: None,
            copied: Vec::new(),
            feeding: false,
        }
    }

    /// Copies the parts of `frame` (the overlay's back buffer, at `bounds` on screen) where the
    /// glass's crops are. Call it before `Present`, and `publish` after. `shown` is false while a
    /// Genie is on the overlay: the glass gets no frame then.
    pub(super) fn copy(
        &mut self,
        (device, context): (&ID3D11Device, &ID3D11DeviceContext),
        frame: &ID3D11Texture2D,
        bounds: ScreenRect,
        source: Option<&CaptureSource>,
        shown: bool,
    ) {
        self.copied.clear();
        let Some(source) = source.filter(|source| source.uses_dwm_visual()) else {
            return;
        };
        let parts = feed_parts(&source.client_regions(), bounds);
        if !shown || parts.is_empty() {
            self.end(Some(source));
            return;
        }
        let size = (bounds.width.max(1) as u32, bounds.height.max(1) as u32);
        if self
            .crop
            .as_ref()
            .is_none_or(|crop| crop.size.0 < size.0 || crop.size.1 < size.1)
        {
            // The capture opens the new one; the old one goes once it lets it go.
            self.crop = SharedCrop::new(device, size, false).ok().map(Arc::new);
        }
        let Some(crop) = &self.crop else {
            return;
        };
        // The capture holds it only while it draws a frame in; skipping one frame is fine.
        let Ok(Some(lock)) = CropLock::acquire(crop.mutex()) else {
            return;
        };
        for part in &parts {
            let (x, y) = ((part.x - bounds.x) as u32, (part.y - bounds.y) as u32);
            let src = D3D11_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + part.width as u32,
                bottom: y + part.height as u32,
                back: 1,
            };
            // SAFETY: `part` lies inside both `frame` and the feed (as large as the surface), and
            // the feed's keyed mutex is held.
            unsafe {
                context.CopySubresourceRegion(crop.texture(), 0, x, y, 0, frame, 0, Some(&src));
            }
        }
        // SAFETY: Submits the copies before the keyed mutex goes to the capture.
        unsafe { context.Flush() };
        drop(lock);
        self.copied = parts;
    }

    /// Hands the frame just presented to the capture, if `copy` copied it.
    pub(super) fn publish(&mut self, source: Option<&CaptureSource>, bounds: ScreenRect) {
        if self.copied.is_empty() {
            return;
        }
        let (Some(source), Some(crop)) = (source, &self.crop) else {
            return;
        };
        source.feed_overlay(crop, (bounds.x, bounds.y), std::mem::take(&mut self.copied));
        self.feeding = true;
    }

    /// The overlay went (or a Genie took it): its frames leave the glass.
    pub(super) fn end(&mut self, source: Option<&CaptureSource>) {
        self.copied.clear();
        if std::mem::take(&mut self.feeding)
            && let Some(source) = source
        {
            source.end_overlay_feed();
        }
    }

    /// Lets the texture go with the overlay's surface (after a long idle).
    pub(super) fn release(&mut self) {
        self.crop = None;
    }
}

/// The parts of an overlay frame at `bounds` the glass's crops need: each crop's region on it.
pub(super) fn feed_parts(regions: &[ScreenRect], bounds: ScreenRect) -> Vec<ScreenRect> {
    regions
        .iter()
        .map(|region| intersection(*region, bounds))
        .filter(|part| !part.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_parts_of_the_overlay_over_a_crop_are_handed_to_the_glass() {
        let overlay = ScreenRect::new(0, 28, 1920, 1052);
        let dock = ScreenRect::new(600, 940, 720, 140);
        let menu_bar = ScreenRect::new(0, 0, 1920, 40);
        let other_display = ScreenRect::new(-1920, 900, 800, 120);
        assert_eq!(
            feed_parts(&[dock, menu_bar, other_display], overlay),
            vec![dock, ScreenRect::new(0, 28, 1920, 12)],
            "the Dock whole, the menu bar's strip over the overlay, nothing off it"
        );
        assert!(
            feed_parts(&[], overlay).is_empty(),
            "no crop, nothing to copy"
        );
    }
}
