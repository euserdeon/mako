//! The window-animation overlay's frames, handed to the Dock's glass as they are drawn.
//!
//! The glass sees the desktop through DWM's shared visual, which takes in a window shown or moved
//! only when it is rebuilt, and each rebuild stalls the glass ~100 ms: more than half of an
//! activation, the part where the window moves most. So the overlay stays out of that visual for
//! good, and each frame is copied, where the glass's crops are, into a texture the capture draws
//! over the desktop (`CaptureSource::feed_overlay`). Of a Genie the glass gets the window only
//! until it is a funnel into the Dock (`renderer::dock_glass_opacity`).

use std::sync::Arc;

use shell_core::ScreenRect;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};

use crate::dock_capture::{
    CaptureSource, CropLock, MAX_FEED_SHEETS, OverlayFeedPart, SharedCrop, intersection,
};

pub(super) struct GlassFeed {
    /// Compact vertically packed atlases holding only the strips over glass crops (~350 KB–1.6 MB
    /// instead of an 8–18 MB full-overlay texture). They take turns: a capture may still draw from
    /// the one handed over last, and the next frame neither waits for it nor is left out.
    sheets: Vec<Arc<SharedCrop>>,
    /// The one written last.
    last: usize,
    /// The strips copied for the frame about to be presented (screen px + atlas offset), for each
    /// capture with a crop under the active animation.
    copied: Vec<(CaptureSource, Vec<OverlayFeedPart>)>,
    /// The captures that have a frame of ours.
    feeding: Vec<CaptureSource>,
}

impl GlassFeed {
    pub(super) const fn new() -> Self {
        Self {
            sheets: Vec::new(),
            last: 0,
            copied: Vec::new(),
            feeding: Vec::new(),
        }
    }

    /// Copies the parts of the overlay's back buffer (at `bounds` on screen, with non-transparent
    /// animation content bounded by `painted`) where the glass's crops are. Call before `Present`,
    /// and `publish` after. `shown` is false while the glass sees nothing of what is on the overlay
    /// (a Genie next to its icon): it gets no frame then.
    pub(super) fn copy(
        &mut self,
        (device, context): (&ID3D11Device, &ID3D11DeviceContext),
        backbuffer: impl FnOnce() -> Option<ID3D11Texture2D>,
        bounds: ScreenRect,
        painted: Option<ScreenRect>,
        sources: &[CaptureSource],
        shown: bool,
    ) {
        self.copied.clear();
        let mut wanted_sources = Vec::new();
        let mut wanted_rects = Vec::new();
        for source in sources.iter().filter(|source| source.uses_dwm_visual()) {
            let parts = if shown {
                feed_parts(&source.client_regions(), bounds, painted)
            } else {
                Vec::new()
            };
            if !parts.is_empty() {
                wanted_sources.push(source.clone());
                wanted_rects.push(parts);
            } else {
                self.end_where(|fed| fed.same_as(source));
            }
        }
        if wanted_sources.is_empty() {
            return;
        }
        let Some(frame) = backbuffer() else {
            return;
        };
        let (packed_size, packed_parts) = pack_feed_parts(&wanted_rects);
        let Some(crop) = self.next_sheet(device, packed_size) else {
            return;
        };
        // Free a moment ago: skipping one frame is fine.
        let Ok(Some(lock)) = CropLock::acquire(crop.mutex()) else {
            return;
        };
        for part in packed_parts.iter().flatten() {
            let (sx, sy) = (
                (part.rect.x - bounds.x) as u32,
                (part.rect.y - bounds.y) as u32,
            );
            let src = D3D11_BOX {
                left: sx,
                top: sy,
                front: 0,
                right: sx + part.rect.width as u32,
                bottom: sy + part.rect.height as u32,
                back: 1,
            };
            // SAFETY: `part.rect` lies inside `bounds` (the back buffer), `part.dst` +
            // `(width, height)` lies inside `crop` (`packed_size <= crop.size`), and the feed's
            // keyed mutex is held.
            unsafe {
                context.CopySubresourceRegion(
                    crop.texture(),
                    0,
                    part.dst.0,
                    part.dst.1,
                    0,
                    &frame,
                    0,
                    Some(&src),
                );
            }
        }
        // SAFETY: Submits the copies before the keyed mutex goes to the capture.
        unsafe { context.Flush() };
        drop(lock);
        self.copied = wanted_sources.into_iter().zip(packed_parts).collect();
    }

    /// The texture to write a frame of `size` into: one that no capture draws from, and not the one
    /// handed over last while there is another.
    fn next_sheet(&mut self, device: &ID3D11Device, size: (u32, u32)) -> Option<Arc<SharedCrop>> {
        let count = self.sheets.len();
        let free = (1..count).map(|step| (self.last + step) % count).find(|&at| {
            matches!(CropLock::acquire_now(self.sheets[at].mutex()), Ok(Some(_)))
        });
        // Keep monotonic capacity across the strips of a display so toggling between strips
        // doesn't reallocate mid-animation; released after idle via `release()`.
        let room = self.sheets.iter().fold(size, |room, sheet| {
            (room.0.max(sheet.size.0), room.1.max(sheet.size.1))
        });
        let made = || SharedCrop::new(device, room, false).ok().map(Arc::new);
        let at = match free {
            Some(at) => at,
            None if count < MAX_FEED_SHEETS => {
                self.sheets.push(made()?);
                count
            }
            None => self.last,
        };
        let sheet = &mut self.sheets[at];
        if sheet.size.0 < size.0 || sheet.size.1 < size.1 {
            // The capture opens the new one; the old one goes once it lets it go.
            *sheet = made()?;
        }
        self.last = at;
        Some(Arc::clone(sheet))
    }

    /// Hands the frame just presented to the captures `copy` copied it for.
    pub(super) fn publish(&mut self) {
        let Some(crop) = self.sheets.get(self.last) else {
            return;
        };
        for (source, parts) in self.copied.drain(..) {
            source.feed_overlay(crop, parts);
            if !self.feeding.iter().any(|fed| fed.same_as(&source)) {
                self.feeding.push(source);
            }
        }
    }

    /// The overlay went: its frames leave the glass.
    pub(super) fn end(&mut self) {
        self.copied.clear();
        self.end_where(|_| true);
    }

    /// Only `sources` are fed from now on: the frames leave the others.
    pub(super) fn keep_only(&mut self, sources: &[CaptureSource]) {
        self.end_where(|fed| !sources.iter().any(|source| source.same_as(fed)));
    }

    fn end_where(&mut self, ends: impl Fn(&CaptureSource) -> bool) {
        self.feeding.retain(|fed| {
            let ends = ends(fed);
            if ends {
                fed.end_overlay_feed();
            }
            !ends
        });
    }

    /// Lets the texture go with the overlay's surface (after a long idle).
    pub(super) fn release(&mut self) {
        self.sheets.clear();
        self.last = 0;
    }
}

/// The parts of an overlay frame at `bounds` (painted inside `painted`, if narrowed) the glass's
/// crops need: each crop's intersecting strip on it.
pub(super) fn feed_parts(
    regions: &[ScreenRect],
    bounds: ScreenRect,
    painted: Option<ScreenRect>,
) -> Vec<ScreenRect> {
    let clip = match painted {
        Some(rect) => intersection(bounds, rect),
        None => bounds,
    };
    if clip.is_empty() {
        return Vec::new();
    }
    regions
        .iter()
        .map(|region| intersection(*region, clip))
        .filter(|part| !part.is_empty())
        .collect()
}

/// Packs strips from all active capture sources vertically into a tight atlas so `SharedCrop`
/// only allocates the sum of strip heights instead of the entire overlay surface.
pub(super) fn pack_feed_parts(sources: &[Vec<ScreenRect>]) -> ((u32, u32), Vec<Vec<OverlayFeedPart>>) {
    let mut max_w = 1u32;
    let mut cursor_y = 0u32;
    let mut packed = Vec::with_capacity(sources.len());
    for parts in sources {
        let mut out = Vec::with_capacity(parts.len());
        for &rect in parts {
            if rect.is_empty() {
                continue;
            }
            let w = rect.width as u32;
            let h = rect.height as u32;
            out.push(OverlayFeedPart {
                rect,
                dst: (0, cursor_y),
            });
            max_w = max_w.max(w);
            cursor_y = cursor_y.saturating_add(h);
        }
        packed.push(out);
    }
    ((max_w, cursor_y.max(1)), packed)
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
            feed_parts(&[dock, menu_bar, other_display], overlay, None),
            vec![dock, ScreenRect::new(0, 28, 1920, 12)],
            "the Dock whole, the menu bar's strip over the overlay, nothing off it"
        );
        assert!(
            feed_parts(&[], overlay, None).is_empty(),
            "no crop, nothing to copy"
        );
        // A centered window that touches neither the Dock nor the menu bar needs zero feed strips.
        let middle_window = ScreenRect::new(300, 200, 900, 600);
        assert!(
            feed_parts(&[dock, menu_bar], overlay, Some(middle_window)).is_empty(),
            "animations clear of glass must skip feed copies completely"
        );
    }

    /// The capture had the only one while it drew, and the glass went without each frame that came
    /// meanwhile.
    #[test]
    fn a_frame_finds_a_texture_while_a_capture_draws_from_the_last() {
        use crate::gpu::Gpu;
        use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;
        use windows::core::Interface;
        let (Some(ours), Some(theirs)) = (Gpu::alone(None), Gpu::alone(None)) else {
            return;
        };
        let mut feed = GlassFeed::new();
        let mut next = |size| feed.next_sheet(ours.device(), size).expect("a texture");
        let first = next((64, 32));
        let second = next((64, 32));
        assert!(!Arc::ptr_eq(&first, &second), "the one handed over last is left alone");
        assert!(Arc::ptr_eq(&next((64, 32)), &first), "two are enough while nobody is slow");
        // A capture is slow with the second, and then with the first as well.
        let lock = |sheet: &Arc<SharedCrop>| -> IDXGIKeyedMutex {
            sheet.open(theirs.device()).expect("opened").cast().expect("its lock")
        };
        let (of_first, of_second) = (lock(&first), lock(&second));
        let held = CropLock::acquire(&of_second).expect("a lock").expect("free");
        let third = next((64, 32));
        assert!(!Arc::ptr_eq(&third, &first) && !Arc::ptr_eq(&third, &second));
        let held_too = CropLock::acquire(&of_first).expect("a lock").expect("free");
        // Never more than there may be, whoever has them.
        assert!(Arc::ptr_eq(&next((64, 32)), &third));
        drop((held, held_too));
        // A larger frame gets a larger one, and the others keep up in their turn.
        let wide = next((128, 16));
        assert_eq!(wide.size, (128, 32));
    }

    #[test]
    fn pack_feed_parts_shrinks_atlas_far_below_full_overlay() {
        let dock_a = ScreenRect::new(600, 940, 720, 140);
        let bar_a = ScreenRect::new(0, 0, 1920, 28);
        let dock_b = ScreenRect::new(-1500, 960, 700, 120);
        let ((w, h), packed) = pack_feed_parts(&[vec![dock_a, bar_a], vec![dock_b]]);
        assert_eq!((w, h), (1920, 140 + 28 + 120));
        assert_eq!(packed[0][0], OverlayFeedPart { rect: dock_a, dst: (0, 0) });
        assert_eq!(packed[0][1], OverlayFeedPart { rect: bar_a, dst: (0, 140) });
        assert_eq!(packed[1][0], OverlayFeedPart { rect: dock_b, dst: (0, 168) });
        // Packed VRAM (~2.2 MB) vs dual-monitor 3840x1174 full-overlay (~18 MB).
        assert!((w as usize) * (h as usize) * 4 < 3 * 1024 * 1024);
    }
}
