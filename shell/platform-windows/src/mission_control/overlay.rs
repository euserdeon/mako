//! The window Mission Control draws on one display: the wallpaper, blurred and darker, under the
//! live windows (`DwmRegisterThumbnail`, drawn by DWM over this window's own pixels), the ring and
//! name of the window the pointer is on, and App Exposé's row of minimized windows.
//!
//! It is three layered windows (`Overlay`). Their pixels are uploaded when what they show changes
//! (the ring moves, a card lights up); while the blurred wallpaper fades only its opacity is given
//! to Windows. The windows themselves move by their thumbnails' places alone, which DWM draws.

use std::sync::Arc;

use shell_core::{ExposeRect, IconBitmap, MonitorMetrics, ScreenRect, StripLayout, remove_button};
use shell_ports::BackdropProvider;
use shell_ui::RectF;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, SIZE};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, HDC};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumWindows, GWLP_USERDATA, HWND_TOPMOST, IsWindowVisible,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindow,
    UpdateLayeredWindowIndirect, WINDOW_EX_STYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, w};

use crate::gdi_dib::DibSurface;
use crate::menu_bar_icons::sd_rounded_box;
use crate::ui_text::{self, Align, TextStyle};
use crate::wallpaper::Win32WallpaperBackdrop;
use crate::window_query;

/// How much darker the wallpaper is behind the windows.
const BACKDROP_SHADE: f32 = 0.66;
/// The wallpaper is blurred at a quarter of its size (three box passes of this radius there:
/// about 20 px of blur at 100%).
const BLUR_STEP: usize = 4;
const BLUR_RADIUS: usize = 5;

/// The ring round the window the pointer or the keys are on, in DIPs.
const RING_WIDTH_DIP: f32 = 3.0;
const RING_GAP_DIP: f32 = 3.0;
const RING_RADIUS_DIP: f32 = 12.0;
/// The name under that window: a capsule, in DIPs.
pub(super) const CAPTION_HEIGHT_DIP: f32 = 26.0;
const CAPTION_GAP_DIP: f32 = 8.0;
const CAPTION_PAD_DIP: f32 = 12.0;
const CAPTION_TEXT_DIP: f32 = 13.0;
/// A minimized window's card in App Exposé, in DIPs.
pub(super) const CARD_DIP: f32 = 112.0;
const CARD_RADIUS_DIP: f32 = 16.0;
const CARD_ICON_DIP: f32 = 56.0;

/// The ring, round a window's place (screen pixels), with its name under it.
pub(super) type Ring = Option<(ExposeRect, String)>;

/// What is drawn over the backdrop.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Decor {
    pub ring: Ring,
    /// App Exposé's minimized windows: where each card is (screen pixels), its title, and
    /// whether the pointer or the keys are on it.
    pub cards: Vec<Card>,
    pub dark: bool,
    pub accent: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Card {
    pub rect: ExposeRect,
    pub title: String,
    pub icon: Option<Arc<IconBitmap>>,
    pub lit: bool,
}

/// What the Spaces strip along the top shows (screen pixels).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct StripPaint {
    pub layout: StripLayout,
    pub names: Vec<String>,
    pub current: usize,
    pub hovered: Option<usize>,
    /// Each desktop's wallpaper, small.
    pub pictures: Vec<Option<Arc<super::spaces::Picture>>>,
    /// Each desktop's windows (raw handles, from the back), with where they are as shares of the
    /// display (0..1): their live pictures are drawn in its picture.
    pub windows: Vec<Vec<(isize, ExposeRect)>>,
    /// Out of sight while Windows goes to another desktop and back.
    pub windows_hidden: bool,
    pub accent: u32,
}

/// The wallpaper of a display as it is and blurred, both opaque and the display's size.
pub(super) struct Backdrops {
    pub sharp: Arc<Vec<u32>>,
    pub frosted: Arc<Vec<u32>>,
}

/// A live picture of one window.
struct Thumb {
    id: isize,
    source: HWND,
    /// Where its visible frame is in its window.
    inset: (i32, i32),
    size: (i32, i32),
    /// Where it was put last, to tell DWM only of changes.
    placed: Option<(ScreenRect, bool)>,
    /// The part of the window drawn, when only a part is.
    clipped: Option<RECT>,
}

impl Thumb {
    /// Draws the part of it that falls in `clip` when it is at `place` (screen pixels of its host
    /// over `display`), or none of it.
    fn put_clipped(&mut self, display: ScreenRect, place: ExposeRect, clip: ExposeRect) {
        let left = place.x.max(clip.x);
        let top = place.y.max(clip.y);
        let right = place.right().min(clip.right());
        let bottom = place.bottom().min(clip.bottom());
        if right - left < 1.0 || bottom - top < 1.0 || place.w < 1.0 || place.h < 1.0 {
            self.put(display, None);
            return;
        }
        let shown = ExposeRect::new(left, top, right - left, bottom - top);
        let at = shown.snapped();
        let at = ScreenRect::new(at.x - display.x, at.y - display.y, at.width, at.height);
        // The same part of the window.
        let (fx, fy) = (self.size.0 as f32 / place.w, self.size.1 as f32 / place.h);
        let source = RECT {
            left: self.inset.0 + ((left - place.x) * fx).round() as i32,
            top: self.inset.1 + ((top - place.y) * fy).round() as i32,
            right: self.inset.0 + ((right - place.x) * fx).round() as i32,
            bottom: self.inset.1 + ((bottom - place.y) * fy).round() as i32,
        };
        if self.placed == Some((at, true)) && self.clipped == Some(source) {
            return;
        }
        self.placed = Some((at, true));
        self.clipped = Some(source);
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_OPACITY
                | DWM_TNP_VISIBLE
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT { left: at.x, top: at.y, right: at.right(), bottom: at.bottom() },
            rcSource: source,
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
        };
        // SAFETY: Our own thumbnail, with a sized struct.
        let _ = unsafe { DwmUpdateThumbnailProperties(self.id, &raw const properties) };
    }

    /// The picture of `source`, whose part `frame` (screen pixels) is drawn, on `host`.
    fn new(host: HWND, source: HWND, frame: ScreenRect) -> Option<Self> {
        let outer = window_query::window_rect(source).unwrap_or(frame);
        // SAFETY: Both are top-level windows; the thumbnail is ours until it drops.
        let id = unsafe { DwmRegisterThumbnail(host, source) }.ok()?;
        Some(Self {
            id,
            source,
            inset: ((frame.x - outer.x).max(0), (frame.y - outer.y).max(0)),
            size: (frame.width.max(1), frame.height.max(1)),
            placed: None,
            clipped: None,
        })
    }

    /// Draws it at `place` (screen pixels) of its host over `display`, or not at all.
    fn put(&mut self, display: ScreenRect, place: Option<ExposeRect>) {
        let (at, visible) = match place {
            Some(place) => {
                let snapped = place.snapped();
                (ScreenRect::new(snapped.x - display.x, snapped.y - display.y, snapped.width, snapped.height), true)
            }
            None => (ScreenRect::default(), false),
        };
        if self.placed == Some((at, visible)) && self.clipped.is_none() {
            return;
        }
        self.placed = Some((at, visible));
        self.clipped = None;
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_OPACITY
                | DWM_TNP_VISIBLE
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT { left: at.x, top: at.y, right: at.right(), bottom: at.bottom() },
            rcSource: RECT {
                left: self.inset.0,
                top: self.inset.1,
                right: self.inset.0 + self.size.0,
                bottom: self.inset.1 + self.size.1,
            },
            opacity: 255,
            fVisible: visible.into(),
            fSourceClientAreaOnly: false.into(),
        };
        // SAFETY: Our own thumbnail, with a sized struct.
        let _ = unsafe { DwmUpdateThumbnailProperties(self.id, &raw const properties) };
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        // SAFETY: Our own thumbnail, unregistered once.
        let _ = unsafe { DwmUnregisterThumbnail(self.id) };
    }
}

/// One layered window over the whole display, with its pixels.
struct Layer {
    hwnd: HWND,
    dib: DibSurface,
    alpha: u8,
}

impl Layer {
    /// A hidden layer over all of `r`, for the display at `index`; the pointer goes through it
    /// with `click_through`.
    fn new(r: ScreenRect, index: usize, click_through: bool) -> Option<Self> {
        let through = if click_through { WS_EX_TRANSPARENT } else { WINDOW_EX_STYLE(0) };
        // SAFETY: A popup of this thread, destroyed in `Drop`.
        let hwnd = unsafe {
            let module = GetModuleHandleW(None).ok()?;
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | through,
                w!("MakoMissionControl"),
                w!("Mako Mission Control"),
                WS_POPUP,
                r.x,
                r.y,
                r.width,
                r.height,
                None,
                None,
                Some(module.into()),
                None,
            )
            .ok()?
        };
        // SAFETY: Our own window; the index is read back by its window procedure.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, index as isize + 1) };
        crate::glass_popup::configure_capture_visible(hwnd);
        let Ok(dib) = DibSurface::new(r.width as u32, r.height as u32) else {
            // SAFETY: Just made by this thread.
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        };
        Some(Self { hwnd, dib, alpha: 0 })
    }

    /// Gives Windows its pixels within `dirty` (pixels of the layer; all of them for `None`).
    fn upload(&self, r: ScreenRect, dirty: Option<ScreenRect>) {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: self.alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dst = POINT { x: r.x, y: r.y };
        let size = SIZE { cx: r.width, cy: r.height };
        let src = POINT { x: 0, y: 0 };
        let dirty = dirty.map(|d| RECT { left: d.x, top: d.y, right: d.right(), bottom: d.bottom() });
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: HDC::default(),
            pptDst: &raw const dst,
            psize: &raw const size,
            hdcSrc: self.dib.mem_dc(),
            pptSrc: &raw const src,
            crKey: COLORREF(0),
            pblend: &raw const blend,
            dwFlags: ULW_ALPHA,
            prcDirty: dirty.as_ref().map_or(std::ptr::null(), |d| d as *const RECT),
        };
        // SAFETY: Our own layered window and DIB; every pointer outlives the call.
        let _ = unsafe { UpdateLayeredWindowIndirect(self.hwnd, &raw const info) };
    }

    /// Gives Windows its opacity alone: it keeps the pixels it has.
    fn set_alpha(&mut self, alpha: u8) {
        if alpha == self.alpha {
            return;
        }
        self.alpha = alpha;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: Our own layered window, which already has its pixels.
        let _ = unsafe {
            UpdateLayeredWindow(self.hwnd, None, None, None, None, None, COLORREF(0), Some(&blend), ULW_ALPHA)
        };
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: Our own window, made on this thread.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The Spaces strip of one display: its layer, the live pictures of the desktops' windows on it,
/// and a small layer over those for the `×` of the desktop the pointer is on.
struct Strip {
    layer: Layer,
    rect: ScreenRect,
    painted: Option<StripPaint>,
    /// Each window's picture, by desktop and window, in the order they were made.
    thumbs: Vec<((usize, isize), Option<Thumb>)>,
    badge: Layer,
    badge_at: Option<ScreenRect>,
}

/// Mission Control on one display, in three layers, from the top:
///
/// - `top`: clear but for the ring and the name; it holds the pictures of the windows, which are
///   drawn as opaque as it is, so it stays opaque.
/// - `frost`: the wallpaper blurred and darker, and App Exposé's cards: it fades in and out.
/// - `base`: the wallpaper as it is and the desktop's icons, opaque from the first frame, so the
///   apps' own windows never show through while their pictures move.
pub(super) struct Overlay {
    rect: ScreenRect,
    scale: f32,
    thumbs: Vec<Option<Thumb>>,
    /// The pictures from the back to the front, by their slot.
    stack: Vec<usize>,
    desktop: Option<Thumb>,
    frosted: Arc<Vec<u32>>,
    /// What the top and the frost show now, with the theme and accent they were drawn in.
    ring: Option<(Ring, bool, u32)>,
    /// Where the ring and its name are drawn on the top layer (its pixels), to clear them.
    ring_bounds: Option<ScreenRect>,
    cards: Option<(Vec<Card>, bool, u32)>,
    /// The Spaces strip, over everything (Mission Control only, not App Exposé).
    strip: Option<Strip>,
    top: Layer,
    frost: Layer,
    base: Layer,
    shown: bool,
}

impl Overlay {
    /// Hidden layers over `display`, from its `backdrops`. `index` comes back with their pointer
    /// messages.
    /// `strip_height`: how tall the Spaces strip may get (pixels), when it is there.
    pub(super) fn create(
        display: MonitorMetrics,
        backdrops: &Backdrops,
        index: usize,
        strip_height: Option<i32>,
    ) -> Option<Self> {
        let r = display.screen_rect;
        let len = (r.width.max(0) as usize) * (r.height.max(0) as usize);
        if r.is_empty() || backdrops.frosted.len() != len || backdrops.sharp.len() != len {
            return None;
        }
        super::ensure_classes();
        let mut top = Layer::new(r, index, false)?;
        let mut frost = Layer::new(r, index, false)?;
        let mut base = Layer::new(r, index, false)?;
        top.dib.pixels_mut().fill(0);
        top.alpha = 255;
        top.upload(r, None);
        frost.dib.pixels_mut().copy_from_slice(&backdrops.frosted);
        frost.upload(r, None);
        base.dib.pixels_mut().copy_from_slice(&backdrops.sharp);
        base.alpha = 255;
        base.upload(r, None);
        let desktop = desktop_window(r).and_then(|(source, place)| {
            let mut thumb = Thumb::new(base.hwnd, source, place)?;
            thumb.put(r, Some(ExposeRect::from_screen(place)));
            Some(thumb)
        });
        Some(Self {
            rect: r,
            scale: display.dpi_scale.max(0.5),
            thumbs: Vec::new(),
            stack: Vec::new(),
            desktop,
            frosted: Arc::clone(&backdrops.frosted),
            ring: None,
            ring_bounds: None,
            cards: None,
            strip: strip_height.and_then(|height| {
                let rect = ScreenRect::new(r.x, r.y, r.width, height.clamp(1, r.height));
                let mut layer = Layer::new(rect, index, false)?;
                layer.dib.pixels_mut().fill(0);
                layer.upload(rect, None);
                let side = ((shell_core::spaces::REMOVE_RADIUS_DIP * 2.0 + 4.0) * display.dpi_scale.max(0.5)).ceil() as i32;
                // Clicks go through it to the strip, which knows where the `×` is.
                let badge = Layer::new(ScreenRect::new(r.x, r.y, side, side), index, true)?;
                Some(Strip { layer, rect, painted: None, thumbs: Vec::new(), badge, badge_at: None })
            }),
            top,
            frost,
            base,
            shown: false,
        })
    }

    pub(super) const fn rect(&self) -> ScreenRect {
        self.rect
    }

    /// The clear layer that holds the pictures: the glass of the Dock and the menus leaves it
    /// out, and sees the blurred wallpaper under it, as the Mac's Dock does over Mission Control.
    pub(super) const fn top_window(&self) -> HWND {
        self.top.hwnd
    }

    /// Adds the live picture of `source` (raw `HWND`), whose visible frame is `frame`, over what
    /// was added before. Its slot is the order it was added in.
    pub(super) fn add_window(&mut self, source: isize, frame: ScreenRect) {
        let thumb = Thumb::new(self.top.hwnd, window_query::hwnd(source), frame);
        self.stack.push(self.thumbs.len());
        self.thumbs.push(thumb);
    }

    /// Puts window `slot` at `place` (screen pixels), or out of sight.
    pub(super) fn place(&mut self, slot: usize, place: Option<ExposeRect>) {
        let display = self.rect;
        if let Some(Some(thumb)) = self.thumbs.get_mut(slot) {
            thumb.put(display, place);
        }
    }

    /// Brings window `slot` over all the others: it is drawn again on top (DWM draws a window's
    /// thumbnails in the order they were made).
    pub(super) fn raise(&mut self, slot: usize) {
        let Some(Some(old)) = self.thumbs.get(slot) else {
            return;
        };
        let (source, inset, size, placed) = (old.source, old.inset, old.size, old.placed);
        self.thumbs[slot] = None;
        // SAFETY: As in `Thumb::new`.
        let fresh = unsafe { DwmRegisterThumbnail(self.top.hwnd, source) }.ok().map(|id| Thumb {
            id,
            source,
            inset,
            size,
            placed: None,
            clipped: None,
        });
        self.thumbs[slot] = fresh;
        self.stack.retain(|&s| s != slot);
        self.stack.push(slot);
        if let Some((at, visible)) = placed {
            let r = self.rect;
            let place = visible.then(|| {
                ExposeRect::new((at.x + r.x) as f32, (at.y + r.y) as f32, at.width as f32, at.height as f32)
            });
            self.place(slot, place);
        }
    }

    /// The slots from the back to the front.
    pub(super) fn stack(&self) -> &[usize] {
        &self.stack
    }

    /// Draws `decor`: the ring and the name on the top layer, the cards on the frost, each only
    /// when it changed.
    pub(super) fn set_decor(&mut self, decor: &Decor) {
        let ring = (decor.ring.clone(), decor.dark, decor.accent);
        if self.ring.as_ref() != Some(&ring) {
            self.paint_ring(decor);
            self.ring = Some(ring);
        }
        let cards = (decor.cards.clone(), decor.dark, decor.accent);
        if self.cards.as_ref() != Some(&cards) {
            self.paint_cards(decor);
            self.cards = Some(cards);
        }
    }

    fn paint_ring(&mut self, decor: &Decor) {
        let r = self.rect;
        let (w, h) = (r.width as usize, r.height as usize);
        let s = self.scale;
        let pixels = self.top.dib.pixels_mut();
        let old = self.ring_bounds.take();
        if let Some(old) = old {
            for y in old.y.max(0) as usize..(old.bottom().max(0) as usize).min(h) {
                let row = y * w;
                pixels[row + old.x.max(0) as usize..row + (old.right().max(0) as usize).min(w)].fill(0);
            }
        }
        let mut drawn = None;
        if let Some((place, title)) = &decor.ring {
            let local = ExposeRect::new(place.x - r.x as f32, place.y - r.y as f32, place.w, place.h);
            let ring = local.grown((RING_GAP_DIP + RING_WIDTH_DIP * 0.5) * s);
            stroke_rounded(pixels, (w, h), ring, RING_RADIUS_DIP * s, RING_WIDTH_DIP * s, opaque(decor.accent));
            let caption = paint_caption(pixels, (w, h), local, title, decor.dark, s);
            let mut bounds = ring.grown(RING_WIDTH_DIP * s + 2.0);
            if let Some(caption) = caption {
                let right = bounds.right().max(caption.right() + 2.0);
                let bottom = bounds.bottom().max(caption.bottom() + 2.0);
                bounds.x = bounds.x.min(caption.x - 2.0);
                bounds.w = right - bounds.x;
                bounds.h = bottom - bounds.y;
            }
            drawn = Some(clip(bounds, w, h));
        }
        self.ring_bounds = drawn;
        // All of it: a dirty rectangle left the old ring on the screen where it moved from.
        if old.is_some() || drawn.is_some() {
            self.top.upload(r, None);
        }
    }

    fn paint_cards(&mut self, decor: &Decor) {
        let r = self.rect;
        let (w, h) = (r.width as usize, r.height as usize);
        let s = self.scale;
        let pixels = self.frost.dib.pixels_mut();
        pixels.copy_from_slice(&self.frosted);
        for card in &decor.cards {
            let local = ExposeRect::new(card.rect.x - r.x as f32, card.rect.y - r.y as f32, card.rect.w, card.rect.h);
            paint_card(pixels, (w, h), local, card, decor, s);
        }
        self.frost.upload(r, None);
    }

    /// How opaque the blurred wallpaper, the cards and the strip are, 0..=1.
    pub(super) fn set_opacity(&mut self, opacity: f32) {
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        self.frost.set_alpha(alpha);
        if let Some(strip) = &mut self.strip {
            strip.layer.set_alpha(alpha);
            if strip.badge_at.is_some() {
                strip.badge.alpha = alpha;
                strip.badge.set_alpha(alpha);
            }
        }
    }

    /// Draws the Spaces strip, when what it shows changed: its pictures and names, the live
    /// pictures of each desktop's windows in them, and the `×` of the one the pointer is on.
    pub(super) fn set_strip(&mut self, paint: &StripPaint) {
        let scale = self.scale;
        let Some(strip) = &mut self.strip else {
            return;
        };
        if strip.painted.as_ref() == Some(paint) {
            return;
        }
        // The windows' pictures, made again only when which windows there are changed.
        let wanted: Vec<(usize, isize)> = paint
            .windows
            .iter()
            .enumerate()
            .flat_map(|(desktop, on)| on.iter().map(move |(raw, _)| (desktop, *raw)))
            .collect();
        if strip.thumbs.len() != wanted.len() || strip.thumbs.iter().zip(&wanted).any(|((key, _), want)| key != want) {
            strip.thumbs.clear();
            for &(desktop, raw) in &wanted {
                let hwnd = window_query::hwnd(raw);
                let frame = window_query::frame_rect(hwnd).or_else(|| window_query::window_rect(hwnd));
                let thumb = frame.and_then(|frame| Thumb::new(strip.layer.hwnd, hwnd, frame));
                strip.thumbs.push(((desktop, raw), thumb));
            }
        }
        let open = paint.layout.tiles.first().is_some_and(|tile| tile.h > 2.0);
        let mut missing: Vec<Vec<ExposeRect>> = vec![Vec::new(); paint.layout.tiles.len()];
        let mut index = 0;
        for (desktop, on) in paint.windows.iter().enumerate() {
            let tile = paint.layout.tiles.get(desktop).copied();
            for (_, share) in on {
                let Some((_, thumb)) = strip.thumbs.get_mut(index) else {
                    break;
                };
                index += 1;
                let Some(tile) = tile.filter(|_| open && !paint.windows_hidden) else {
                    if let Some(thumb) = thumb {
                        thumb.put(strip.rect, None);
                    }
                    continue;
                };
                let place = ExposeRect::new(
                    tile.x + share.x * tile.w,
                    tile.y + share.y * tile.h,
                    share.w * tile.w,
                    share.h * tile.h,
                );
                match thumb {
                    Some(thumb) => thumb.put_clipped(strip.rect, place, tile),
                    None => missing[desktop].push(place),
                }
            }
        }
        let (w, h) = (strip.rect.width as usize, strip.rect.height as usize);
        let origin = (strip.rect.x as f32, strip.rect.y as f32);
        let pixels = strip.layer.dib.pixels_mut();
        pixels.fill(0);
        paint_strip(pixels, (w, h), origin, paint, &missing, scale);
        strip.layer.upload(strip.rect, None);

        // The `×`, over the pictures of the windows.
        let badge_at = paint.hovered.filter(|_| open && paint.layout.tiles.len() > 1).and_then(|i| {
            let cross = remove_button(*paint.layout.tiles.get(i)?, scale);
            let side = strip.badge.dib.width() as i32;
            let (cx, cy) = cross.center();
            Some(ScreenRect::new((cx - side as f32 * 0.5).round() as i32, (cy - side as f32 * 0.5).round() as i32, side, side))
        });
        if badge_at != strip.badge_at {
            match badge_at {
                Some(at) => {
                    let side = at.width as usize;
                    let px = strip.badge.dib.pixels_mut();
                    px.fill(0);
                    paint_cross(px, (side, side), scale);
                    strip.badge.alpha = strip.layer.alpha;
                    strip.badge.upload(at, None);
                    // SAFETY: Our own window.
                    let _ = unsafe { ShowWindow(strip.badge.hwnd, SW_SHOWNOACTIVATE) };
                }
                None => {
                    // SAFETY: Our own window.
                    let _ = unsafe { ShowWindow(strip.badge.hwnd, SW_HIDE) };
                }
            }
            strip.badge_at = badge_at;
        }
        strip.painted = Some(paint.clone());
    }

    /// The wallpaper under it goes at once: what was there is about to change (another desktop).
    pub(super) fn hide_base(&mut self) {
        // SAFETY: Our own window.
        let _ = unsafe { ShowWindow(self.base.hwnd, SW_HIDE) };
        self.desktop = None;
    }

    /// Shows it right under the Docks (`fronts`), over everything else, without taking the
    /// keyboard from the app that has it. The pictures first, right over the windows they are of,
    /// then what goes under them: nothing is ever missing for a frame.
    pub(super) fn show(&mut self, fronts: &[HWND]) {
        if self.shown {
            return;
        }
        self.shown = true;
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        // SAFETY: Our own windows.
        unsafe {
            let _ = SetWindowPos(self.top.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            crate::z_order::put_behind(self.top.hwnd, fronts);
            let _ = ShowWindow(self.top.hwnd, SW_SHOWNOACTIVATE);
            if let Some(strip) = &self.strip {
                // Over the pictures, under the Docks: the `×`, then the strip.
                let _ = SetWindowPos(strip.badge.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                crate::z_order::put_behind(strip.badge.hwnd, fronts);
                let _ = SetWindowPos(strip.layer.hwnd, Some(strip.badge.hwnd), 0, 0, 0, 0, flags);
                let _ = SetWindowPos(self.top.hwnd, Some(strip.layer.hwnd), 0, 0, 0, 0, flags);
                let _ = ShowWindow(strip.layer.hwnd, SW_SHOWNOACTIVATE);
            }
            let _ = SetWindowPos(self.frost.hwnd, Some(self.top.hwnd), 0, 0, 0, 0, flags);
            let _ = ShowWindow(self.frost.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(self.base.hwnd, Some(self.frost.hwnd), 0, 0, 0, 0, flags);
            let _ = ShowWindow(self.base.hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // Gone, every picture is right over the window it is of. What is under the pictures goes
        // first, so the windows show under them; the pictures then go with nothing between. The
        // other way round, the wallpaper alone shows for a frame and every window blinks.
        // SAFETY: Our own windows.
        unsafe {
            let _ = ShowWindow(self.base.hwnd, SW_HIDE);
            let _ = ShowWindow(self.frost.hwnd, SW_HIDE);
            if let Some(strip) = &mut self.strip {
                let _ = ShowWindow(strip.badge.hwnd, SW_HIDE);
                let _ = ShowWindow(strip.layer.hwnd, SW_HIDE);
                // Its pictures before the window they are drawn on.
                strip.thumbs.clear();
            }
        }
        self.desktop = None;
        // The pictures before the window they are drawn on.
        self.thumbs.clear();
    }
}

fn clip(rect: ExposeRect, w: usize, h: usize) -> ScreenRect {
    let left = rect.x.floor().clamp(0.0, w as f32) as i32;
    let top = rect.y.floor().clamp(0.0, h as f32) as i32;
    let right = rect.right().ceil().clamp(0.0, w as f32) as i32;
    let bottom = rect.bottom().ceil().clamp(0.0, h as f32) as i32;
    ScreenRect::new(left, top, (right - left).max(0), (bottom - top).max(0))
}

/// Mako's desktop window (its icons) on `display`, and the part of it there, when it runs.
fn desktop_window(display: ScreenRect) -> Option<(HWND, ScreenRect)> {
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Vec` below, alive for the whole enumeration.
        let found = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        // SAFETY: Plain read.
        if unsafe { IsWindowVisible(hwnd) }.as_bool() && window_query::class_name(hwnd) == "MakoDesktopWindow" {
            found.push(hwnd);
        }
        true.into()
    }
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: The callback only pushes into `found`.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut found as isize)) };
    found.into_iter().find_map(|hwnd| {
        let rect = window_query::window_rect(hwnd)?;
        let left = rect.x.max(display.x);
        let top = rect.y.max(display.y);
        let right = rect.right().min(display.right());
        let bottom = rect.bottom().min(display.bottom());
        (right > left && bottom > top).then(|| (hwnd, ScreenRect::new(left, top, right - left, bottom - top)))
    })
}

// ---- The backdrop ----------------------------------------------------------------------------

/// The wallpaper of `display` as it is and blurred darker, opaque (`0xFFRRGGBB`), its size.
pub(super) fn wallpaper_backdrops(display: MonitorMetrics) -> Backdrops {
    let r = display.screen_rect;
    let (w, h) = (r.width.max(1) as usize, r.height.max(1) as usize);
    let mut wallpaper = Win32WallpaperBackdrop::new();
    let mut xrgb = vec![0u32; w * h];
    if wallpaper.refresh(display).is_ok() {
        wallpaper.sample_rect(r, &mut xrgb);
    }
    let frosted = frosted(&xrgb, w, h);
    xrgb.iter_mut().for_each(|px| *px |= 0xFF00_0000);
    Backdrops { sharp: Arc::new(xrgb), frosted: Arc::new(frosted) }
}

/// `xrgb` (`w` x `h`) blurred and darker, opaque.
pub(super) fn frosted(xrgb: &[u32], w: usize, h: usize) -> Vec<u32> {
    let (sw, sh) = (w.div_ceil(BLUR_STEP).max(1), h.div_ceil(BLUR_STEP).max(1));
    // A quarter of the size: each small pixel the mean of its block.
    let mut small = vec![[0.0f32; 3]; sw * sh];
    let mut counts = vec![0u32; sw * sh];
    for y in 0..h {
        let row = &xrgb[y * w..(y + 1) * w];
        let sy = y / BLUR_STEP;
        for (x, &px) in row.iter().enumerate() {
            let at = sy * sw + x / BLUR_STEP;
            small[at][0] += ((px >> 16) & 0xFF) as f32;
            small[at][1] += ((px >> 8) & 0xFF) as f32;
            small[at][2] += (px & 0xFF) as f32;
            counts[at] += 1;
        }
    }
    for (px, count) in small.iter_mut().zip(&counts) {
        let n = (*count).max(1) as f32;
        px.iter_mut().for_each(|c| *c /= n);
    }
    for _ in 0..3 {
        box_pass(&mut small, sw, sh, BLUR_RADIUS, true);
        box_pass(&mut small, sw, sh, BLUR_RADIUS, false);
    }
    // Back to full size, smoothly.
    let mut out = vec![0u32; w * h];
    for y in 0..h {
        let fy = ((y as f32 + 0.5) / BLUR_STEP as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..w {
            let fx = ((x as f32 + 0.5) / BLUR_STEP as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            let mut rgb = [0u32; 3];
            for (c, out_c) in rgb.iter_mut().enumerate() {
                let top = small[y0 * sw + x0][c] * (1.0 - tx) + small[y0 * sw + x1][c] * tx;
                let bottom = small[y1 * sw + x0][c] * (1.0 - tx) + small[y1 * sw + x1][c] * tx;
                let v = (top * (1.0 - ty) + bottom * ty) * BACKDROP_SHADE;
                *out_c = v.round().clamp(0.0, 255.0) as u32;
            }
            out[y * w + x] = 0xFF00_0000 | (rgb[0] << 16) | (rgb[1] << 8) | rgb[2];
        }
    }
    out
}

/// One box blur pass of `radius`, along rows or columns, clamped at the edges.
fn box_pass(px: &mut [[f32; 3]], w: usize, h: usize, radius: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    let mut line_buf = vec![[0.0f32; 3]; len];
    let span = (2 * radius + 1) as f32;
    for line in 0..lines {
        for (i, slot) in line_buf.iter_mut().enumerate() {
            *slot = px[at(line, i)];
        }
        let get = |i: isize| line_buf[i.clamp(0, len as isize - 1) as usize];
        let mut sum = [0.0f32; 3];
        for k in -(radius as isize)..=(radius as isize) {
            let v = get(k);
            (0..3).for_each(|c| sum[c] += v[c]);
        }
        for i in 0..len {
            let target = &mut px[at(line, i)];
            (0..3).for_each(|c| target[c] = sum[c] / span);
            let add = get(i as isize + radius as isize + 1);
            let sub = get(i as isize - radius as isize);
            (0..3).for_each(|c| sum[c] += add[c] - sub[c]);
        }
    }
}

// ---- Drawing ---------------------------------------------------------------------------------

/// `0xRRGGBB` made opaque premultiplied.
const fn opaque(rgb: u32) -> u32 {
    0xFF00_0000 | (rgb & 0x00FF_FFFF)
}

/// `rgb` at `alpha`, premultiplied.
fn premul(rgb: u32, alpha: f32) -> u32 {
    let a = alpha.clamp(0.0, 1.0);
    let c = |shift: u32| (((rgb >> shift) & 0xFF) as f32 * a).round() as u32;
    (((a * 255.0).round() as u32) << 24) | (c(16) << 16) | (c(8) << 8) | c(0)
}

/// Premultiplied `src` at `coverage` over `dst`.
fn blend(dst: &mut u32, src: u32, coverage: f32) {
    let cov = coverage.clamp(0.0, 1.0);
    if cov <= 0.0 {
        return;
    }
    let sa = ((src >> 24) & 0xFF) as f32 / 255.0 * cov;
    let mix = |shift: u32| {
        let s = ((src >> shift) & 0xFF) as f32 * cov;
        let d = ((*dst >> shift) & 0xFF) as f32;
        (s + d * (1.0 - sa)).round().clamp(0.0, 255.0) as u32
    };
    *dst = (mix(24) << 24) | (mix(16) << 16) | (mix(8) << 8) | mix(0);
}

/// The pixels of `rect` (grown by a pixel for the antialiasing), cut to the buffer.
fn pixel_span(rect: ExposeRect, (w, h): (usize, usize)) -> (usize, usize, usize, usize) {
    let x0 = (rect.x - 1.0).floor().max(0.0) as usize;
    let y0 = (rect.y - 1.0).floor().max(0.0) as usize;
    let x1 = ((rect.right() + 1.0).ceil().max(0.0) as usize).min(w);
    let y1 = ((rect.bottom() + 1.0).ceil().max(0.0) as usize).min(h);
    (x0, y0, x1, y1)
}

fn fill_rounded(px: &mut [u32], size: (usize, usize), rect: ExposeRect, radius: f32, color: u32) {
    let (x0, y0, x1, y1) = pixel_span(rect, size);
    let (cx, cy) = rect.center();
    let (hw, hh) = (rect.w * 0.5, rect.h * 0.5);
    let r = radius.min(hw).min(hh);
    for y in y0..y1 {
        for x in x0..x1 {
            let d = sd_rounded_box(x as f32 + 0.5 - cx, y as f32 + 0.5 - cy, hw, hh, r);
            blend(&mut px[y * size.0 + x], color, 0.5 - d);
        }
    }
}

fn stroke_rounded(px: &mut [u32], size: (usize, usize), rect: ExposeRect, radius: f32, width: f32, color: u32) {
    let (x0, y0, x1, y1) = pixel_span(rect.grown(width), size);
    let (cx, cy) = rect.center();
    let (hw, hh) = (rect.w * 0.5, rect.h * 0.5);
    let r = radius.min(hw).min(hh);
    for y in y0..y1 {
        for x in x0..x1 {
            let d = sd_rounded_box(x as f32 + 0.5 - cx, y as f32 + 0.5 - cy, hw, hh, r);
            blend(&mut px[y * size.0 + x], color, width * 0.5 + 0.5 - d.abs());
        }
    }
}

/// The capsule with `title` in it, under `window` (pixels of this display), kept on the display.
/// Where it is drawn.
fn paint_caption(
    px: &mut [u32],
    size: (usize, usize),
    window: ExposeRect,
    title: &str,
    dark: bool,
    s: f32,
) -> Option<ExposeRect> {
    if title.is_empty() {
        return None;
    }
    let style = TextStyle::new(true, CAPTION_TEXT_DIP, s);
    let pad = CAPTION_PAD_DIP * s;
    let most = (window.w + 120.0 * s).min(size.0 as f32 - 2.0 * pad);
    let text_w = (ui_text::measure(title, style).ceil() + 1.0).min(most - 2.0 * pad).max(1.0);
    let pill_h = CAPTION_HEIGHT_DIP * s;
    let pill_w = text_w + 2.0 * pad;
    let (cx, _) = window.center();
    let x = (cx - pill_w * 0.5).clamp(0.0, (size.0 as f32 - pill_w).max(0.0));
    let y = (window.bottom() + CAPTION_GAP_DIP * s).min(size.1 as f32 - pill_h);
    let pill = ExposeRect::new(x, y, pill_w, pill_h);
    let (fill, ink) = if dark {
        (premul(0x1E1E20, 0.82), ui_text::argb((255, 255, 255), 1.0))
    } else {
        (premul(0xF7F7F9, 0.90), ui_text::argb((24, 24, 26), 1.0))
    };
    fill_rounded(px, size, pill, pill_h * 0.5, fill);
    let line = RectF::new(x + pad, y, text_w, pill_h);
    ui_text::draw_line(px, size, title, line, style, Align::Center, ink);
    Some(pill)
}

/// A minimized window in App Exposé: a card with its app's icon, its title under it.
fn paint_card(px: &mut [u32], size: (usize, usize), rect: ExposeRect, card: &Card, decor: &Decor, s: f32) {
    let fill = match (decor.dark, card.lit) {
        (true, false) => premul(0x2A2A2E, 0.72),
        (true, true) => premul(0x3A3A40, 0.86),
        (false, false) => premul(0xF4F4F6, 0.62),
        (false, true) => premul(0xFFFFFF, 0.86),
    };
    fill_rounded(px, size, rect, CARD_RADIUS_DIP * s, fill);
    if card.lit {
        let ring = rect.grown((RING_GAP_DIP + RING_WIDTH_DIP * 0.5) * s);
        stroke_rounded(px, size, ring, (CARD_RADIUS_DIP + RING_GAP_DIP) * s, RING_WIDTH_DIP * s, opaque(decor.accent));
    }
    let side = (CARD_ICON_DIP * s).round();
    if let Some(icon) = &card.icon {
        let fitted = crate::icons::downscale_area_premul((**icon).clone(), side as u32);
        let ix = (rect.x + (rect.w - fitted.width as f32) * 0.5).round() as i64;
        let iy = (rect.y + 14.0 * s).round() as i64;
        for row in 0..fitted.height as i64 {
            for col in 0..fitted.width as i64 {
                let (x, y) = (ix + col, iy + row);
                if x < 0 || y < 0 || x as usize >= size.0 || y as usize >= size.1 {
                    continue;
                }
                let src = fitted.bgra_premul[(row * fitted.width as i64 + col) as usize];
                blend(&mut px[y as usize * size.0 + x as usize], src, 1.0);
            }
        }
    }
    let style = TextStyle::new(false, 11.0, s);
    let ink = if decor.dark {
        ui_text::argb((255, 255, 255), 0.92)
    } else {
        ui_text::argb((28, 28, 30), 0.92)
    };
    let line = RectF::new(rect.x + 8.0 * s, rect.y + 14.0 * s + side + 6.0 * s, rect.w - 16.0 * s, 16.0 * s);
    ui_text::draw_line(px, size, &card.title, line, style, Align::Center, ink);
}

/// The distance from `(x, y)` to the segment `a`-`b`.
fn segment_distance((x, y): (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).max(1e-6);
    let t = (((x - a.0) * dx + (y - a.1) * dy) / len).clamp(0.0, 1.0);
    let (px, py) = (a.0 + dx * t, a.1 + dy * t);
    ((x - px).powi(2) + (y - py).powi(2)).sqrt()
}

/// Straight strokes `width` wide, round at the ends, over `bounds`.
/// A straight line, from one end to the other.
type Line = ((f32, f32), (f32, f32));

fn stroke_lines(px: &mut [u32], size: (usize, usize), bounds: ExposeRect, lines: &[Line], width: f32, color: u32) {
    let (x0, y0, x1, y1) = pixel_span(bounds, size);
    for y in y0..y1 {
        for x in x0..x1 {
            let at = (x as f32 + 0.5, y as f32 + 0.5);
            let d = lines.iter().map(|(a, b)| segment_distance(at, *a, *b)).fold(f32::MAX, f32::min);
            blend(&mut px[y * size.0 + x], color, width * 0.5 + 0.5 - d);
        }
    }
}

/// A desktop's picture in `tile` (pixels of the strip), its corners round.
fn paint_picture(px: &mut [u32], size: (usize, usize), tile: ExposeRect, radius: f32, picture: Option<&super::spaces::Picture>) {
    let (x0, y0, x1, y1) = pixel_span(tile, size);
    let (cx, cy) = tile.center();
    let (hw, hh) = (tile.w * 0.5, tile.h * 0.5);
    let r = radius.min(hw).min(hh);
    for y in y0..y1 {
        for x in x0..x1 {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let cover = 0.5 - sd_rounded_box(fx - cx, fy - cy, hw, hh, r);
            if cover <= 0.0 {
                continue;
            }
            let color = picture.map_or(0xFF30_3034, |picture| {
                let (pw, ph) = (picture.size.0 as f32, picture.size.1 as f32);
                let sx = (((fx - tile.x) / tile.w.max(1.0)) * pw).clamp(0.0, pw - 1.0) as usize;
                let sy = (((fy - tile.y) / tile.h.max(1.0)) * ph).clamp(0.0, ph - 1.0) as usize;
                picture.pixels.get(sy * picture.size.0 as usize + sx).copied().unwrap_or(0xFF30_3034)
            });
            blend(&mut px[y * size.0 + x], color, cover);
        }
    }
}

/// The Spaces strip into `px` (the strip layer, whose corner is `origin` on the screen).
/// The `×` in its own small layer (`side` square).
fn paint_cross(px: &mut [u32], size: (usize, usize), s: f32) {
    let r = shell_core::spaces::REMOVE_RADIUS_DIP * s;
    let (cx, cy) = (size.0 as f32 * 0.5, size.1 as f32 * 0.5);
    let circle = ExposeRect::new(cx - r, cy - r, r * 2.0, r * 2.0);
    fill_rounded(px, size, circle, r, premul(0x1C1C1E, 0.9));
    stroke_rounded(px, size, circle, r, 1.0, premul(0xFFFFFF, 0.25));
    let arm = r * 0.36;
    stroke_lines(
        px,
        size,
        circle,
        &[((cx - arm, cy - arm), (cx + arm, cy + arm)), ((cx - arm, cy + arm), (cx + arm, cy - arm))],
        1.6 * s,
        premul(0xFFFFFF, 0.95),
    );
}

/// The Spaces strip into `px` (the strip layer, whose corner is `origin` on the screen). Windows
/// whose live picture could not be made (`missing`, by desktop) are drawn as plain dark windows.
fn paint_strip(
    px: &mut [u32],
    size: (usize, usize),
    origin: (f32, f32),
    paint: &StripPaint,
    missing: &[Vec<ExposeRect>],
    s: f32,
) {
    let local = |r: ExposeRect| ExposeRect::new(r.x - origin.0, r.y - origin.1, r.w, r.h);
    for (i, (tile, label)) in paint.layout.tiles.iter().zip(&paint.layout.labels).enumerate() {
        let tile = local(*tile);
        let current = i == paint.current;
        let hovered = paint.hovered == Some(i);
        if tile.h > 2.0 {
            let picture = paint.pictures.get(i).and_then(Option::as_deref);
            paint_picture(px, size, tile, 7.0 * s, picture);
            for place in missing.get(i).into_iter().flatten() {
                let place = local(*place);
                fill_rounded(px, size, place, 2.0 * s, premul(0x2C2C30, 0.96));
                stroke_rounded(px, size, place, 2.0 * s, 1.0, premul(0xFFFFFF, 0.18));
            }
            if current {
                stroke_rounded(px, size, tile.grown(2.5 * s), 9.5 * s, 3.0 * s, opaque(paint.accent));
            } else if hovered {
                stroke_rounded(px, size, tile.grown(1.5 * s), 8.5 * s, 1.5 * s, premul(0xFFFFFF, 0.70));
            }
        }
        let name = paint.names.get(i).map_or("", String::as_str);
        let style = TextStyle::new(current, 12.0, s);
        let ink = ui_text::argb((255, 255, 255), if current || hovered { 1.0 } else { 0.72 });
        let label = local(*label);
        let line = RectF::new(label.x, label.y, label.w, label.h);
        ui_text::draw_line(px, size, name, line, style, Align::Center, ink);
    }
    if let Some(add) = paint.layout.add {
        let add = local(add);
        let (ax, ay) = add.center();
        fill_rounded(px, size, add, 10.0 * s, premul(0xFFFFFF, 0.16));
        stroke_rounded(px, size, add, 10.0 * s, 1.0, premul(0xFFFFFF, 0.35));
        let arm = add.w * 0.2;
        stroke_lines(
            px,
            size,
            add,
            &[((ax - arm, ay), (ax + arm, ay)), ((ax, ay - arm), (ax, ay + arm))],
            2.0 * s,
            premul(0xFFFFFF, 0.92),
        );
    }
}

/// The raw handle in a window's user data (the display's index, plus one).
pub(super) fn display_index(hwnd: HWND) -> Option<usize> {
    // SAFETY: Plain read of our own window's user data.
    let raw = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    (raw > 0).then(|| raw as usize - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backdrop_is_blurred_darker_and_opaque() {
        let (w, h) = (256usize, 64usize);
        // Half white, half black.
        let src: Vec<u32> = (0..w * h).map(|i| if i % w < w / 2 { 0x00FF_FFFF } else { 0 }).collect();
        let out = frosted(&src, w, h);
        assert_eq!(out.len(), w * h);
        assert!(out.iter().all(|px| px >> 24 == 0xFF), "opaque");
        let at = |x: usize| out[(h / 2) * w + x] & 0xFF;
        // Darker than white far from the edge, and soft across it.
        assert!(at(2) < 255 && at(2) as f32 > 255.0 * BACKDROP_SHADE * 0.9);
        assert!(at(w / 2 - 1) > at(w - 3) && at(w / 2 - 1) < at(2));
        assert!(at(w / 2) > 0, "the edge is soft");
    }

    #[test]
    fn the_ring_and_the_capsule_are_drawn_in_place_and_nothing_else_changes() {
        let (w, h) = (400usize, 300usize);
        let mut px = vec![0xFF10_1010u32; w * h];
        let window = ExposeRect::new(100.0, 80.0, 200.0, 120.0);
        let ring = window.grown((RING_GAP_DIP + RING_WIDTH_DIP * 0.5) * 1.0);
        stroke_rounded(&mut px, (w, h), ring, RING_RADIUS_DIP, RING_WIDTH_DIP, opaque(0x0A84FF));
        // On the ring's line, at the middle of its top edge.
        let top = ring.y.round() as usize;
        assert_eq!(px[top * w + 200] & 0x00FF_FFFF, 0x0A84FF);
        // Inside the window and far outside, untouched.
        assert_eq!(px[140 * w + 200], 0xFF10_1010);
        assert_eq!(px[10 * w + 10], 0xFF10_1010);
        fill_rounded(&mut px, (w, h), ExposeRect::new(150.0, 220.0, 100.0, 26.0), 13.0, premul(0xFFFFFF, 0.9));
        let lit = px[233 * w + 200];
        assert!(lit >> 24 == 0xFF && (lit & 0xFF) > 0xD0, "the capsule over it, still opaque");
    }
}
