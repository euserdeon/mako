use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use shell_core::{DockTheme, ScreenRect};
use tidal_glass::math::ColorRgb;
use tidal_glass::tidal_glass::GlassShape;
use windows::Win32::Foundation::{E_FAIL, HANDLE, HWND, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BOX, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE,
    D3D11_FILL_SOLID, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_RASTERIZER_DESC,
    D3D11_SDK_VERSION, D3D11_VIEWPORT, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11ShaderResourceView,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, WaitForSingleObject,
};
use windows::core::{BOOL, Error, Result, s};

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::{
    CROP_SLOTS, CaptureFrame, CapturePace, CaptureSource, CropLock, DockCapture,
    watched_around,
};
use crate::dock_glass::{
    Program, RenderCrop, Texture, compile, compile_source, dock_tint, glass_reach,
};
use crate::glass_blur::{Backdrop, GlassBlur};
use crate::glass_ink::{Behind, GlassInk, InkMeter, MENU, SHEET, TILES};
use crate::gpu::Gpu;
use crate::menu_styler::{MenuPalette, SELECTION_OPACITY};

#[repr(C, align(16))]
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct MenuMaterial {
    body: [f32; 4],
    stem: [f32; 4],
    geometry: [f32; 4],
    hover: [f32; 4],
    lighting: [f32; 4],
    tint: [f32; 4],
    selection: [f32; 4],
    crop: [f32; 4],
    sampling: [f32; 4],
    morph_fx: [f32; 4],
    bead: [f32; 4],
    material: [f32; 4],
    tiles_info: [f32; 4],
    tiles: [[f32; 4]; MAX_GLASS_TILES],
    tile_fx: [[f32; 4]; MAX_GLASS_TILES],
    dock_pill: [f32; 4],
    dock_optics: [f32; 4],
    dock_tint: [f32; 4],
    dock_light: [f32; 4],
    dock_edge: [f32; 4],
    /// The Dock's own lens and blur, and whether it is drawn with them (`with_dock_pill`).
    dock_own: [f32; 4],
    drop_lead: [f32; 4],
    drop_tail: [f32; 4],
    drop_neck: [f32; 4],
    drop_optics: [f32; 4],
    fuse_pill: [f32; 4],
    fuse_neck: [f32; 4],
    fuse_fx: [f32; 4],
    fuse_content: [f32; 4],
    fuse_lens: [f32; 4],
    fuse_lens_fx: [f32; 4],
    frost: [f32; 4],
    glow: [f32; 4],
    page: [f32; 4],
    page_fx: [f32; 4],
    views: [f32; 4],
    going: [f32; 4],
    tip: [f32; 4],
    aside: [f32; 4],
    turn_fx: [f32; 4],
    cards: [[f32; 4]; MAX_GLASS_CARDS],
    card_fx: [[f32; 4]; MAX_GLASS_CARDS],
    split_room: [f32; 4],
    split_fx: [f32; 4],
    split: [[f32; 4]; MAX_SPLIT_PIECES],
    split_dye: [[f32; 4]; MAX_SPLIT_PIECES],
}

/// The most cards of raised glass one surface has on it (`menu_glass.hlsl`'s `cards`).
pub(crate) const MAX_GLASS_CARDS: usize = 32;

/// How a raised card goes with the page it is on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum CardPlace {
    /// It is on none: it stays where it is.
    #[default]
    Still,
    /// It turns with the page.
    OnPage,
    /// It is scrolled too, and cut where the page's view ends.
    Scrolled,
    /// It goes with the page turned away from.
    Going,
    /// And was scrolled there.
    GoingScrolled,
    /// It stays where it is, and gives way to what splits there (`GlassSplit::others`).
    Yielding,
}

/// The most pieces of one `GlassSplit` (`menu_glass.hlsl`'s `split`).
pub(crate) const MAX_SPLIT_PIECES: usize = 6;

/// One round piece of a `GlassSplit`, in the surface's pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SplitPiece {
    pub(crate) center: [f32; 2],
    pub(crate) radius: f32,
    /// What it is coloured with, and how much of that it has (`0`: clear glass as the others).
    pub(crate) colour: [f32; 3],
    pub(crate) dyed: f32,
    /// How far it rises to the eye (`0..=1`).
    pub(crate) lift: f32,
}

/// Raised glass that splits into drops and is one again: round pieces that run into each other
/// where they come near, their colours with them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GlassSplit {
    pub(crate) pieces: [SplitPiece; MAX_SPLIT_PIECES],
    pub(crate) count: usize,
    /// How readily they flow into each other, in pixels: two do from about one and a half times that
    /// apart.
    pub(crate) blend: f32,
    /// How much is there of the cards that give way to it (`CardPlace::Yielding`).
    pub(crate) others: f32,
}

impl GlassSplit {
    pub(crate) fn lay(&mut self, piece: SplitPiece) {
        if self.count < MAX_SPLIT_PIECES {
            self.pieces[self.count] = piece;
            self.count += 1;
        }
    }

    /// The box all of it is in, with its shadow: left, top, right, bottom.
    fn room(&self, scale: f32) -> [f32; 4] {
        let around = 2.0 * self.blend + 14.0 * scale;
        let pieces = self.pieces[..self.count].iter();
        pieces.fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |[l, t, r, b], piece| {
            let ([x, y], far) = (piece.center, piece.radius + around);
            [l.min(x - far), t.min(y - far), r.max(x + far), b.max(y + far)]
        })
    }
}

/// What lies on the glass of a `GlassFuse` surface and moves there on the GPU alone, in the
/// surface's pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GlassFace {
    /// How frosted the glass is (`0`: as clear as the Dock's, `1`: all of it blurred).
    pub(crate) frost: f32,
    /// How far that blur reaches: its deviation, in pixels.
    pub(crate) blur: f32,
    /// How much of the display around the surface is blurred too, as far as its window goes.
    pub(crate) around: f32,
    /// How far it is macOS's Spotlight's glass, as measured there (`0`: not at all).
    pub(crate) calm: f32,
    /// The light under the pointer: its centre, its radius and how much of it is there.
    pub(crate) glow: [f32; 4],
    /// The part of the foreground that turns as a page (left, top, right, bottom), how far right
    /// of its place it is drawn and how opaque.
    pub(crate) page: [f32; 4],
    pub(crate) slid: f32,
    pub(crate) shown: f32,
    /// The top and the bottom of the part of the page that scrolls, and how far into it, from
    /// each, what is scrolled fades out.
    pub(crate) view: [f32; 2],
    pub(crate) fades: [f32; 2],
    /// The page turned away from (`MenuShader::set_going`): how far right of its place it is, and
    /// its opacity (`0`: it is gone); what scrolled there.
    pub(crate) going: [f32; 2],
    pub(crate) going_view: [f32; 2],
    pub(crate) going_fades: [f32; 2],
    /// How far pages fade out at the sides of their place as they slide past them.
    pub(crate) edge: f32,
    /// The colour some of the cards have, and how much of it there is.
    pub(crate) dye: [f32; 4],
    /// The drop of glass under the chosen tab.
    pub(crate) drop: GlassDrop,
    /// A name shown over the page, which stays when that turns: left, top, right, bottom.
    pub(crate) tip: [f32; 4],
    /// The raised cards, each over those before it, and how they go with the page.
    pub(crate) cards: [GlassTile; MAX_GLASS_CARDS],
    pub(crate) count: usize,
    pub(crate) places: [CardPlace; MAX_GLASS_CARDS],
    /// How much of `dye` each has.
    pub(crate) dyed: [f32; MAX_GLASS_CARDS],
    /// What splits into drops on it, over the cards.
    pub(crate) split: GlassSplit,
}

impl GlassFace {
    /// Lays a card on the glass; past the most there are, it goes without.
    pub(crate) fn lay(&mut self, card: GlassTile, place: CardPlace, dyed: f32) {
        if self.count < MAX_GLASS_CARDS {
            self.cards[self.count] = card;
            self.places[self.count] = place;
            self.dyed[self.count] = dyed;
            self.count += 1;
        }
    }

    /// The same, for a surface whose origin is at `-by` of the one it was given in.
    pub(crate) fn moved(mut self, by: [f32; 2]) -> Self {
        for card in &mut self.cards[..self.count] {
            card.center[0] += by[0];
            card.center[1] += by[1];
        }
        for piece in &mut self.split.pieces[..self.split.count] {
            piece.center[0] += by[0];
            piece.center[1] += by[1];
        }
        for place in [&mut self.drop.lead, &mut self.drop.tail, &mut self.glow] {
            place[0] += by[0];
            place[1] += by[1];
        }
        for (i, side) in self.page.iter_mut().chain(&mut self.tip).enumerate() {
            *side += by[i % 2];
        }
        for end in self.view.iter_mut().chain(&mut self.going_view) {
            *end += by[1];
        }
        self
    }
}

/// The arrow of a card that points at what it is about, in the surface's pixels: a corner of a
/// square standing on it, one glass with the card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlassArrow {
    /// The square's, within the card.
    pub(crate) center: [f32; 2],
    pub(crate) half: f32,
    /// How round its tip is.
    pub(crate) radius: f32,
    /// From how far its sides curve into the card's edge.
    pub(crate) blend: f32,
}

/// The Dock a surface has grown out of (the launcher), in the surface's pixels: the body, the
/// neck and the Dock's edge around it are one liquid.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GlassFuse {
    /// The Dock's pill, and the neck joining it to the body.
    pub(crate) dock: GlassTile,
    pub(crate) neck: GlassTile,
    /// How far apart two of them still flow into each other.
    pub(crate) blend: f32,
    /// Its text is light, for what is dark behind it (`glass_ink`).
    pub(crate) light_text: bool,
    /// The foreground while it moves with the body: the point of it drawn at the body's centre,
    /// its zoom and its opacity. `None`: as it is.
    pub(crate) content: Option<[f32; 4]>,
    /// The raised drop of glass under the selection, as much of it as its `lift` says.
    pub(crate) lens: GlassTile,
}

impl GlassFuse {
    /// The same, for a surface whose origin is at `-by` of the one it was given in.
    pub(crate) fn moved(mut self, by: [f32; 2]) -> Self {
        for tile in [&mut self.dock, &mut self.neck, &mut self.lens] {
            tile.center[0] += by[0];
            tile.center[1] += by[1];
        }
        if let Some(content) = &mut self.content {
            content[0] += by[0];
            content[1] += by[1];
        }
        self
    }
}

/// A drop of glass lying on the surface (the switcher's selection), in the surface's pixels: one
/// piece of liquid from its back to its front (each end's centre and half size), pinched to a
/// waist half way between them. At rest both ends are the same rounded square.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GlassDrop {
    pub(crate) lead: [f32; 4],
    pub(crate) tail: [f32; 4],
    pub(crate) lead_radius: f32,
    pub(crate) tail_radius: f32,
    /// Half the height of its waist, half way between the ends (as tall as they are: none).
    pub(crate) waist: f32,
    /// `0..=1`: how much of it is there.
    pub(crate) alpha: f32,
}

/// `pixel` of an icon or photo, so marked that the glass takes it for no letter however dark it is
/// (`menu_glass.hlsl`'s `text_ink`): its red and blue odd and its green even, a step of 255 off at
/// the most. Letters are grey, their red and green the same, and never look like it.
pub(crate) fn as_picture(pixel: u32) -> u32 {
    if pixel >> 24 == 0 {
        return pixel;
    }
    // Down, or it would be more than its alpha has room for.
    let odd = |part: u32| {
        if part == 0 {
            1
        } else {
            part - (1 - (part & 1))
        }
    };
    let (r, g, b) = ((pixel >> 16) & 0xFF, (pixel >> 8) & 0xFF, pixel & 0xFF);
    (pixel & 0xFF00_0000) | (odd(r) << 16) | ((g & !1) << 8) | odd(b)
}

/// The most separate glass pieces one surface draws (`menu_glass.hlsl`'s `tiles`).
pub(crate) const MAX_GLASS_TILES: usize = 12;

/// How the text on a surface is drawn, and how much there is to see behind it (`0..=1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlassText {
    pub(crate) light: bool,
    /// How light it is, `0..=1`, on its way from the one to the other.
    pub(crate) shade: f32,
    pub(crate) busy: f32,
    /// Still on its way to what is behind now: to be asked for again with the next frame.
    pub(crate) moving: bool,
}

/// `GlassText::busy` on its way from one backdrop's to the next's, so the blur never jumps.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Easing(Option<(f32, Instant)>);

impl Easing {
    /// Where it is at `now` on its way to `target`, and whether it is on its way still. The first
    /// there is it takes at once.
    pub(crate) fn toward(&mut self, target: f32, now: Instant) -> (f32, bool) {
        let value = match self.0 {
            Some((from, at)) => {
                let past = now.duration_since(at).as_secs_f32().min(0.05);
                target + (from - target) * (-past / 0.09).exp()
            }
            None => target,
        };
        let moving = (value - target).abs() > 0.01;
        let value = if moving { value } else { target };
        self.0 = Some((value, now));
        (value, moving)
    }
}

impl GlassText {
    /// Before anything behind is known.
    pub(crate) fn of_theme(theme: &DockTheme) -> Self {
        Self {
            light: theme.mode.is_dark(),
            shade: f32::from(u8::from(theme.mode.is_dark())),
            busy: 0.0,
            moving: false,
        }
    }
}

/// One separate piece of glass, in the surface's pixels: a rounded rectangle that refracts,
/// shades and casts its shadow on its own. `lift` (`0..=1`) brightens it, as when hovered.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GlassTile {
    pub(crate) center: [f32; 2],
    pub(crate) half_size: [f32; 2],
    pub(crate) radius: f32,
    pub(crate) lift: f32,
}

/// How separate glass pieces flow together (`MenuMaterial::with_tile_flow`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TileFlow {
    /// Pieces within this many pixels of each other melt into one liquid (a smooth union),
    /// bridging the gaps between them.
    pub(crate) blend: f32,
    /// How far (`0..=1`) the pieces have become one sheet: a rounded rectangle over all of
    /// them, shaped and lit as one piece of glass.
    pub(crate) sheet: f32,
    /// The sheet's corner radius in pixels (as round as it can be: a droplet, a capsule).
    pub(crate) sheet_radius: f32,
}

impl MenuMaterial {
    /// The glass as `tiles`, separate pieces, in place of the single body; at most
    /// `MAX_GLASS_TILES`, and an empty list keeps the body.
    pub(crate) fn with_tiles(mut self, tiles: &[GlassTile]) -> Self {
        let count = tiles.len().min(MAX_GLASS_TILES);
        self.tiles_info = [count as f32, 0.0, 0.0, 0.0];
        if count > 0 {
            // Thicker glass than the Dock's: a wider bevel, which bends further.
            self.dock_pill[1] *= 1.9;
            self.dock_optics[2] *= 4.0;
        }
        for (i, tile) in tiles.iter().take(count).enumerate() {
            self.tiles[i] = [
                tile.center[0],
                tile.center[1],
                tile.half_size[0],
                tile.half_size[1],
            ];
            let radius = tile.radius.min(tile.half_size[0]).min(tile.half_size[1]);
            self.tile_fx[i] = [radius, tile.lift.clamp(0.0, 1.0), 0.0, 0.0];
        }
        self
    }

    /// How the pieces flow together as they pour out of a droplet or gather back into it; the
    /// default, at rest, keeps them apart.
    pub(crate) fn with_tile_flow(mut self, flow: TileFlow) -> Self {
        self.tiles_info[1] = flow.blend.max(0.0);
        self.tiles_info[2] = flow.sheet.clamp(0.0, 1.0);
        self.tiles_info[3] = flow.sheet_radius.max(0.0);
        self
    }

    /// Piece `index` (or the whole surface, `0`, when it is one) is glass of the colour `dye`, as
    /// far as its fourth value has it. After `with_tiles`.
    pub(crate) fn with_dye(mut self, index: usize, [r, g, b, much]: [f32; 4]) -> Self {
        self.aside = [self.aside[0], r, g, b];
        self.tile_fx[index][2] = much.clamp(0.0, 1.0);
        self
    }

    /// The colour of tile `index` is a plain coat, as far as `even` (`0..=1`) has it: the same all
    /// over, as macOS 27's widgets have it, and not lit as a cover's is. After `with_dye`.
    pub(crate) fn with_even_dye(mut self, index: usize, even: f32) -> Self {
        self.tile_fx[index][3] = even.clamp(0.0, 1.0);
        self
    }

    /// Drawn just as the Dock is (outline, blur and shadow too), with no more frost behind text:
    /// for a surface of icons.
    pub(crate) fn with_dock_pill(self, theme: &DockTheme, scale: f32) -> Self {
        let mut pill = self.with_dock_glass(theme, scale);
        pill.dock_pill[0] = 1.0;
        let [wide, bend] = theme.dock_lens();
        pill.dock_own = [wide, bend * scale, theme.dock_blur_dips() * scale, 1.0];
        pill
    }

    /// Blurs what is behind it all over as the Dock does. After `with_dock_pill`.
    pub(crate) fn with_dock_blur(mut self, theme: &DockTheme, scale: f32) -> Self {
        self.material[2] = theme.dock_frost();
        self.page_fx[3] = theme.dock_blur_dips() * scale;
        self
    }

    /// The lens, tint and rim light the Dock draws with `theme` (`dock_glass.hlsl`), at `scale`:
    /// every surface's glass, so the glass settings look the same on all of them.
    fn with_dock_glass(mut self, theme: &DockTheme, scale: f32) -> Self {
        let glass = theme.glass;
        self.dock_pill = [
            0.0,
            theme.dock_bend() * scale,
            theme.soft_dips() * scale,
            theme.tint_level,
        ];
        self.dock_optics = [
            glass.ior,
            glass.chromatic_dispersion,
            theme.dock_bevel(),
            glass.saturation_boost,
        ];
        self.dock_tint = dock_tint(theme);
        self.dock_light = [
            theme.pill_specular_intensity * 2.75,
            theme.dock_shadow(),
            theme.flat_glass_opacity(),
            1.0,
        ];
        self.dock_edge = theme.edge_light();
        self
    }

    /// It carries text, as what is behind asks for it (`MenuShader::text_over`): the glass is as
    /// clear as the tone of `theme` has it, and blurs the more the more there is to see behind. A
    /// menu is thicker than the pieces of `with_tiles` (which come first): even the little there is
    /// in an open sky, stars and all, is only a glow in it.
    pub(crate) fn with_text(mut self, text: GlassText, theme: &DockTheme) -> Self {
        self.material[3] = text.shade;
        let in_pieces = self.tiles_info[0] > 0.0;
        let (reach, least) = if in_pieces {
            (TILES, 0.0)
        } else {
            (MENU, 0.55)
        };
        self.dock_light[3] = reach.kept(theme);
        if in_pieces {
            // macOS 27's pieces blur what is behind by about 3.75 pt (a deviation, measured), a
            // little more over something busy, and all of it from the wide blur, read once.
            let blur = Self::PIECE_BLUR + Self::PIECE_BUSY_BLUR * text.busy.clamp(0.0, 1.0);
            self.material[2] = 1.0;
            self.page_fx[3] = self.page_fx[3].max(blur * self.geometry[0]);
            return self;
        }
        // macOS 27's menus blur what is behind by 12 pt (a deviation, measured over a desktop this
        // reads as 0.83 busy), less over what is calm.
        let own = theme.frost_dips();
        let busy = least + (1.0 - least) * text.busy;
        let blur = own + (own.max(Self::MENU_BUSY_BLUR) - own) * busy;
        self.material[2] = self.material[2].max(DockTheme::frost_of(blur));
        self.page_fx[3] = self.page_fx[3].max(blur * self.geometry[0]);
        self
    }

    /// The blur of Control Center's pieces in DIPs (a Gaussian's deviation), and how much more
    /// over something busy.
    pub(crate) const PIECE_BLUR: f32 = 3.75;
    /// A menu's over the busiest, in DIPs.
    pub(crate) const MENU_BUSY_BLUR: f32 = 13.0;
    pub(crate) const PIECE_BUSY_BLUR: f32 = 2.25;

    /// Its text is this light, `0..=1`: between the two of `with_text` and `with_fuse` while the
    /// one turns into the other. Goes after them.
    pub(crate) fn with_shade(mut self, shade: f32) -> Self {
        self.material[3] = shade;
        self.fuse_fx[3] = shade;
        self
    }

    /// It casts so much of its shadow: a small piece floats lower than a menu does.
    pub(crate) fn with_cast(mut self, cast: f32) -> Self {
        self.material[0] *= cast;
        self
    }

    /// How far around this glass what is behind it is read.
    pub(crate) fn reads_around(&self, scale: f32) -> f32 {
        glass_reach(scale, self.wants_blur().unwrap_or(0.0))
    }

    /// The foreground from `y` down is drawn without any glass under it (the name below the
    /// switcher's panel); above it, only on the glass.
    pub(crate) fn with_bare_foreground_below(mut self, y: f32) -> Self {
        self.drop_neck[1] = y;
        self
    }

    /// `drop` lying on the Dock glass (`with_dock_pill`): raised glass that bends what is
    /// behind it at its edge, lit along its top and casting a soft shadow, at `scale`.
    pub(crate) fn with_drop(mut self, drop: GlassDrop, scale: f32, theme: &DockTheme) -> Self {
        self.drop_lead = drop.lead;
        self.drop_tail = drop.tail;
        self.drop_neck = [
            drop.waist.max(0.0),
            self.drop_neck[1],
            drop.lead_radius,
            drop.alpha.clamp(0.0, 1.0),
        ];
        self.drop_optics = [
            16.0 * scale * theme.glass.refraction_strength,
            8.0,
            drop.tail_radius,
            0.0,
        ];
        self
    }

    /// How bright it is behind the surface, which the dynamic styles of the Dock's glass follow.
    pub(crate) fn with_ambient(mut self, ambient: f32) -> Self {
        self.dock_light[3] = ambient.clamp(0.0, 1.0);
        self
    }

    /// Pointing at what it is about.
    pub(crate) const fn with_arrow(mut self, arrow: GlassArrow) -> Self {
        self.bead = [arrow.center[0], arrow.center[1], arrow.half, 2.0];
        self.stem = [arrow.radius, 0.0, 0.0, arrow.blend];
        self
    }

    /// Denser than a menu, as macOS' popovers are: goes with `with_text`.
    pub(crate) const fn as_popover(mut self) -> Self {
        self.turn_fx[1] = 1.0;
        self
    }

    /// The foreground `zoom` times its size, with its point `at` in the middle of the body.
    pub(crate) const fn with_zoom(mut self, at: [f32; 2], zoom: f32) -> Self {
        self.fuse_content = [at[0], at[1], zoom, 1.0];
        self
    }

    /// The foreground shows past the glass within `part` (left, top, right, bottom).
    pub(crate) const fn with_loose(mut self, part: [f32; 4]) -> Self {
        self.tip = part;
        self
    }

    /// Grown out of the Dock and still one glass with it: goes with `with_dock_pill`.
    pub(crate) fn with_fuse(mut self, fuse: GlassFuse) -> Self {
        let shape = |t: GlassTile| [t.center[0], t.center[1], t.half_size[0], t.half_size[1]];
        self.fuse_pill = shape(fuse.dock);
        self.fuse_neck = shape(fuse.neck);
        self.fuse_fx = [
            fuse.dock.radius,
            fuse.blend,
            fuse.neck.radius,
            f32::from(u8::from(fuse.light_text)),
        ];
        self.fuse_content = fuse.content.unwrap_or_default();
        self.fuse_lens = shape(fuse.lens);
        // The lens bends as much as the glass it lies on does.
        let travel = self.dock_pill[1] * 1.5;
        self.fuse_lens_fx = [
            fuse.lens.radius,
            fuse.lens.lift.clamp(0.0, 1.0),
            travel,
            0.0,
        ];
        // No page turning.
        self.page_fx[1] = 1.0;
        self
    }

    /// What lies on the glass: goes with `with_fuse`, at `scale`.
    pub(crate) fn with_face(mut self, face: &GlassFace, scale: f32, theme: &DockTheme) -> Self {
        self = self.with_drop(face.drop, scale, theme);
        [self.fuse_lens_fx[3], self.drop_optics[3]] = face.fades;
        self.frost = [
            face.frost.clamp(0.0, 1.0),
            face.around.clamp(0.0, 1.0),
            0.0,
            0.0,
        ];
        let [r, g, b, _] = face.dye;
        // Glass set clearer than the theme has it has less of that too, down to none: eased, as the
        // little there is of it near the slider's start would still tell.
        let kept = theme.tone_kept();
        let calm = face.calm.clamp(0.0, 1.0) * kept * kept * (3.0 - 2.0 * kept);
        self.aside = [calm, r, g, b];
        self.views = [
            face.view[0],
            face.view[1],
            face.going_view[0],
            face.going_view[1],
        ];
        self.going = [
            face.going[0],
            face.going[1],
            face.going_fades[0],
            face.going_fades[1],
        ];
        self.turn_fx = [face.edge, 0.0, SHEET.kept(theme), 0.0];
        self.glow = face.glow;
        self.page = face.page;
        self.tip = face.tip;
        // The glass is never clearer than the Blur setting has all of Mako's.
        let blur = face.blur.max(self.page_fx[3]);
        self.page_fx = [
            face.slid,
            face.shown.clamp(0.0, 1.0),
            face.count as f32,
            blur,
        ];
        for (i, card) in face.cards.iter().take(face.count).enumerate() {
            let half = card.half_size;
            self.cards[i] = [card.center[0], card.center[1], half[0], half[1]];
            let turns = match face.places[i] {
                CardPlace::Still => 0.0,
                CardPlace::OnPage => 1.0,
                CardPlace::Scrolled => 2.0,
                CardPlace::Going => 3.0,
                CardPlace::GoingScrolled => 4.0,
                CardPlace::Yielding => 5.0,
            };
            let radius = card.radius.min(half[0]).min(half[1]);
            // Below none it is let into the glass instead of lying on it.
            self.card_fx[i] = [radius, card.lift.clamp(-1.0, 1.0), turns, face.dyed[i].clamp(0.0, 1.0)];
        }
        let split = &face.split;
        self.split_fx = [split.count as f32, split.blend.max(0.0), split.others.clamp(0.0, 1.0), 0.0];
        if split.count > 0 {
            self.split_room = split.room(scale);
        }
        for (i, piece) in split.pieces.iter().take(split.count).enumerate() {
            let [x, y] = piece.center;
            let [r, g, b] = piece.colour;
            self.split[i] = [x, y, piece.radius.max(0.5), piece.lift.clamp(0.0, 1.0)];
            self.split_dye[i] = [r, g, b, piece.dyed.clamp(0.0, 1.0)];
        }
        self
    }

    /// The island (`IslandGeometry`), in pixels: its body, the curves at the top edge and the drop
    /// beside it. `black`: no glass at all but black, lit by nothing.
    pub(crate) fn island(
        body: GlassShape,
        shoulder: f32,
        drop: [f32; 3],
        scale: f32,
        theme: &DockTheme,
        shade: f32,
        black: bool,
    ) -> Self {
        let palette = MenuPalette::for_dock_theme(theme);
        // The drop is one liquid with it until it has come well out of its end.
        let out = (drop[0] - body.center.x - body.half_size.x) / drop[2].max(1.0);
        let neck = 12.0 * scale * (1.15 - out).clamp(0.0, 1.0);
        let none = [0.0; 4];
        let mut island = Self::new(
            body,
            [body.center.x, -1.0, shoulder, neck],
            [1.0, 1.0, 0.0, 0.0],
            [drop[0], drop[1], drop[2], 0.0],
            none,
            [0.0; 2],
            scale,
            theme,
            &palette,
        );
        if black {
            island.tint = [0.0, 0.0, 0.0, 1.0];
            island.geometry[3] = 1.0;
            island.dock_light = [0.0; 4];
            island.material = [1.0, 0.0, 0.0, 1.0];
        }
        island.material[0] = shade;
        island
    }

    /// What of a surface of `size` pixels `island` draws on, its shadow too: the rest stays clear.
    pub(crate) fn island_is_on(
        body: &GlassShape,
        shoulder: f32,
        drop: [f32; 3],
        scale: f32,
        size: (i32, i32),
    ) -> ScreenRect {
        Self::island_within(body, shoulder, drop, ISLAND_SHADOW * scale, size)
    }

    /// What of what is behind the same surface this glass of the island's reads.
    pub(crate) fn island_reads(
        &self,
        body: &GlassShape,
        shoulder: f32,
        drop: [f32; 3],
        scale: f32,
        size: (i32, i32),
    ) -> ScreenRect {
        let reach = glass_reach(scale, self.wants_blur().unwrap_or(0.0));
        Self::island_within(body, shoulder, drop, reach, size)
    }

    /// The island and what lies up to `around` pixels from it.
    fn island_within(
        body: &GlassShape,
        shoulder: f32,
        drop: [f32; 3],
        around: f32,
        size: (i32, i32),
    ) -> ScreenRect {
        let side = body.half_size.x + shoulder.max(0.0);
        let left = body.center.x - side.max(body.center.x - drop[0] + drop[2]) - around;
        let right = (body.center.x + side).max(drop[0] + drop[2]) + around;
        let bottom = (body.center.y + body.half_size.y).max(drop[1] + drop[2]) + around;
        let (left, right) = (left.floor().max(0.0) as i32, (right.ceil() as i32).min(size.0));
        let bottom = (bottom.ceil() as i32).min(size.1);
        ScreenRect::new(left, 0, (right - left).max(0), bottom.max(0))
    }

    /// Glass of this tone (`0..=1`) that blurs `blur` times as far, drawn `shown` (`0..=1`) over
    /// something as light as `ambient`: a sheet of its own, not the Dock's. After `with_dock_pill`.
    fn with_tone(mut self, tone: f32, blur: f32, shown: f32, ambient: f32) -> Self {
        self.dock_own[3] = 0.0;
        self.dock_pill[2] *= blur;
        self.dock_pill[3] = tone;
        self.morph_fx = [shown, 1.0, 0.0, 0.0];
        self.with_ambient(ambient)
    }

    /// How far what is behind is to be blurred, when it is to be at all.
    fn wants_blur(&self) -> Option<f32> {
        let any = self.frost[0] > 0.0 || self.frost[1] > 0.0 || self.material[2] > 0.0;
        any.then_some(self.page_fx[3])
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        body: GlassShape,
        meniscus: [f32; 4],
        morph_fx: [f32; 4],
        bead: [f32; 4],
        hover: [f32; 4],
        highlight: [f32; 2],
        scale: f32,
        theme: &DockTheme,
        palette: &MenuPalette,
    ) -> Self {
        let shape = |s: GlassShape| [s.center.x, s.center.y, s.half_size.x, s.half_size.y];
        let accent = ColorRgb::from_xrgb(palette.accent);
        let profile = theme.glass;
        let default_blur = if theme.mode.is_dark() { 0.78 } else { 1.20 };
        let blur_scale = theme.gpu_blur_dips() / default_blur;
        Self {
            body: shape(body),
            stem: meniscus,
            geometry: [
                scale,
                body.corner_radius,
                blur_scale,
                u8::from(theme.mode.is_dark()).into(),
            ],
            hover,
            lighting: [-0.707_106_77, -0.707_106_77, highlight[0], highlight[1]],
            tint: palette.tint,
            selection: [accent.r, accent.g, accent.b, SELECTION_OPACITY],
            morph_fx,
            bead,
            material: [
                profile.shadow_strength,
                u8::from(theme.mode.is_dynamic()).into(),
                theme.frost(),
                u8::from(theme.mode.is_dark()).into(),
            ],
            page_fx: [0.0, 0.0, 0.0, theme.frost_dips() * scale],
            ..Self::default()
        }
        .with_dock_glass(theme, scale)
    }
}

/// What a pane of the Dock's glass looks like ([`GlassPane`]).
#[derive(Clone, Copy)]
pub(crate) struct PaneLook<'a> {
    pub(crate) shape: GlassShape,
    pub(crate) theme: &'a DockTheme,
    pub(crate) scale: f32,
    pub(crate) tone: f32,
    /// How many times as far as the Dock's it blurs.
    pub(crate) blur: f32,
    pub(crate) shown: f32,
    pub(crate) ambient: f32,
}

impl PaneLook<'_> {
    /// How far it blurs: a deviation, in DIPs.
    pub(crate) fn blur_dips(&self) -> f32 {
        self.theme.soft_dips() * self.blur
    }
}

/// What is behind a pane, and where that is in its window (`menu_glass.hlsl`'s `crop` and
/// `sampling`).
pub(crate) struct PaneDesktop<'a> {
    pub(crate) view: &'a ID3D11ShaderResourceView,
    pub(crate) crop: [f32; 4],
    pub(crate) sampling: [f32; 4],
    /// The same blurred as far as the pane blurs (`GlassBlur`), and its scale.
    pub(crate) wide: Option<(&'a ID3D11ShaderResourceView, [f32; 2])>,
}

/// A pane of the Dock's glass drawn under something that draws the rest of its window itself
/// (the menu bar), with the desktop it has.
pub(crate) struct GlassPane {
    program: Program,
    uploaded: Option<MenuMaterial>,
}

impl GlassPane {
    pub(crate) fn new(device: &ID3D11Device) -> Result<Self> {
        let (vs, ps) = menu_shaders()?;
        let program = Program::from_shaders(device, vs, ps, size_of::<MenuMaterial>() as u32)?;
        Ok(Self { program, uploaded: None })
    }

    /// Draws it over all of `target`, whose viewport is set.
    pub(crate) fn draw(
        &mut self,
        context: &ID3D11DeviceContext,
        target: &ID3D11RenderTargetView,
        look: PaneLook<'_>,
        desktop: Option<PaneDesktop<'_>>,
    ) {
        let palette = MenuPalette::for_dock_theme(look.theme);
        let none = [0.0; 4];
        let mut material = MenuMaterial::new(
            look.shape, none, none, none, none, [0.0; 2], look.scale, look.theme, &palette,
        )
        .with_dock_pill(look.theme, look.scale)
        .with_tone(look.tone, look.blur, look.shown, look.ambient);
        material.material[2] = 0.0;
        if let Some(desktop) = &desktop {
            material.crop = desktop.crop;
            material.sampling = desktop.sampling;
            if let Some((_, [x, y])) = desktop.wide {
                // Its own few taps are enough for a slight blur alone.
                material.material[2] = DockTheme::frost_of(look.blur_dips());
                material.page_fx[3] = look.blur_dips() * look.scale;
                material.frost = [0.0, 0.0, x, y];
            }
        }
        // SAFETY: The immediate context and these resources are used on the bar's thread alone.
        unsafe {
            if self.uploaded != Some(material) {
                let constants = (&raw const material).cast();
                context.UpdateSubresource(&self.program.constants, 0, None, constants, 0, 0);
                self.uploaded = Some(material);
            }
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.program.vertex, None);
            context.PSSetShader(&self.program.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
            let seen = desktop.as_ref().map(|desktop| desktop.view.clone());
            let wide = desktop.as_ref().and_then(|desktop| desktop.wide).map(|(view, _)| view.clone());
            context.PSSetShaderResources(0, Some(&[seen, None, wide, None]));
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None, None, None]));
        }
    }
}

impl MenuMaterial {
    /// What is behind it is the first `used` pixels of a picture of `size`.
    pub(crate) fn over(&mut self, size: (u32, u32), used: (u32, u32)) {
        self.crop = [0.0, 0.0, used.0 as f32, used.1 as f32];
        self.sampling = [1.0 / size.0 as f32, 1.0 / size.1 as f32, 0.0, 1.0];
    }

    /// How far what is behind is to be blurred for it, when it is to be at all: a deviation in
    /// pixels.
    pub(crate) fn blur_wanted(&self) -> Option<f32> {
        self.wants_blur()
    }

    /// How far the light of what is behind spreads through it, as a deviation in pixels, for glass that
    /// is macOS's Spotlight's (`GlassFace::calm`): 120 points, as measured there.
    fn wants_far_blur(&self) -> Option<f32> {
        (self.aside[0] > 0.0).then_some(120.0 * self.geometry[0])
    }

    /// The blurred picture is of this scale (`GlassBlur::scale`).
    pub(crate) fn blurred(&mut self, [across, down]: [f32; 2]) {
        [self.frost[2], self.frost[3]] = [across, down];
    }

    /// Glass `depth` times as thick (its edge bends that much more, over that much more of it),
    /// blurred by `blur` DIPs (a deviation) where it says so. Goes last.
    pub(crate) fn deepen(&mut self, depth: f32, blur: Option<f32>) {
        self.dock_pill[1] *= depth.max(0.0).sqrt();
        self.dock_optics[2] *= depth.max(0.0).sqrt();
        if let Some(blur) = blur {
            self.page_fx[3] = blur.max(0.0) * self.geometry[0];
        }
    }
}

/// The program every menu's and panel's glass is drawn with, for `device`.
pub(crate) fn menu_program(device: &ID3D11Device) -> Result<Program> {
    let (vs, ps) = menu_shaders()?;
    Program::from_shaders(device, vs, ps, size_of::<MenuMaterial>() as u32)
}

static SHADERS: OnceLock<Result<(ID3DBlob, ID3DBlob)>> = OnceLock::new();

fn menu_shaders() -> Result<&'static (ID3DBlob, ID3DBlob)> {
    SHADERS
        .get_or_init(|| {
            let vertex = compile(s!("dock_vertex"), s!("vs_4_0"))?;
            let pixel = compile_source(
                include_str!("menu_glass.hlsl"),
                s!("menu_glass.hlsl"),
                s!("menu_pixel"),
                s!("ps_4_0"),
            )?;
            Ok((vertex, pixel))
        })
        .as_ref()
        .map_err(|error| Error::new(error.code(), error.message()))
}

/// Whether the driver has what it makes of the glass (`prewarm`), or will not get it ahead.
static WARM: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Waits until the driver has what it makes of the glass. Were it to make it as a panel is first
/// drawn, the Dock and all else that shares the device would stand still for that second or more.
fn wait_until_warm() {
    let _ = warm_within(Duration::from_secs(12));
}

/// Whether the driver has what it makes of the glass, waiting up to `most` for it. The first time
/// after Mako is installed it takes seconds, for each of its programs.
pub(super) fn warm_within(most: Duration) -> bool {
    prewarm();
    let (warm, told) = &WARM;
    let warm = warm.lock().unwrap_or_else(PoisonError::into_inner);
    let (warm, _) = told
        .wait_timeout_while(warm, most, |warm| !*warm)
        .unwrap_or_else(PoisonError::into_inner);
    *warm
}

pub(super) fn prewarm() {
    static START: Once = Once::new();
    START.call_once(|| {
        let set = || {
            let (warm, told) = &WARM;
            *warm.lock().unwrap_or_else(PoisonError::into_inner) = true;
            told.notify_all();
        };
        let started = std::thread::Builder::new()
            .name("mako-menu-shader".into())
            .spawn(move || {
                // SAFETY: This thread's own priority: it gives way to whatever the user does.
                let _ =
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                // The one the menus and the panels draw with is there already: what the driver makes
                // for another comes too late for it.
                let gpu = Gpu::shared(None);
                if let (Some(gpu), Ok((vertex, pixel))) = (&gpu, menu_shaders())
                    && let Ok(program) =
                        Program::from_shaders(gpu.device(), vertex, pixel, size_of::<MenuMaterial>() as u32)
                {
                    gpu.keep(program);
                }
                crate::glass_ink::prewarm(gpu.as_ref());
                crate::glass_blur::prewarm(gpu.as_ref());
                let started = Instant::now();
                let drawn = warm_driver();
                set();
                crate::probe_dwm_visual::capture_log(&format!(
                    "glass: ready for the first menu after {:.0} ms ({})",
                    started.elapsed().as_secs_f32() * 1000.0,
                    if drawn.is_ok() {
                        "drawn once"
                    } else {
                        "not drawn"
                    },
                ));
            });
        if started.is_err() {
            set();
        }
    });
}

/// Draws the glass once, a few pixels of it that no one sees. The display's driver turns a shader
/// into its own code as that is first drawn with, and keeps it: with a new build of Mako that takes
/// more than a second, which the first menu, launcher or switcher would stand still for.
pub(crate) fn warm_driver() -> Result<()> {
    const SIDE: u32 = 16;
    let (mut device, mut context) = (None, None);
    // SAFETY: A device of this thread's own, with no window, and owned out-pointers.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let device: ID3D11Device = device.ok_or(E_FAIL)?;
    let context: ID3D11DeviceContext = context.ok_or(E_FAIL)?;
    let (vertex, pixel) = menu_shaders()?;
    let program = Program::from_shaders(&device, vertex, pixel, size_of::<MenuMaterial>() as u32)?;
    let picture = Texture::new(&device, (SIDE, SIDE))?;
    let bind = D3D11_BIND_RENDER_TARGET.0;
    let shown = Texture::with_format(&device, (SIDE, SIDE), DXGI_FORMAT_B8G8R8A8_UNORM, bind)?;
    let half = SIDE as f32 * 0.5;
    let material = MenuMaterial {
        body: [half, half, half, half],
        geometry: [1.0, 2.0, 1.0, 0.0],
        crop: [0.0, 0.0, SIDE as f32, SIDE as f32],
        sampling: [1.0 / SIDE as f32, 1.0 / SIDE as f32, 0.0, 1.0],
        ..MenuMaterial::default()
    };
    let desc = D3D11_QUERY_DESC {
        Query: D3D11_QUERY_EVENT,
        MiscFlags: 0,
    };
    let (mut target, mut query) = (None, None);
    // SAFETY: Live resources of this device, on its immediate context, on this thread.
    unsafe {
        device.CreateRenderTargetView(&shown.texture, None, Some(&mut target))?;
        device.CreateQuery(&desc, Some(&mut query))?;
        let query = query.ok_or(E_FAIL)?;
        context.UpdateSubresource(
            &program.constants,
            0,
            None,
            (&raw const material).cast(),
            0,
            0,
        );
        context.RSSetViewports(Some(&[D3D11_VIEWPORT {
            Width: SIDE as f32,
            Height: SIDE as f32,
            MaxDepth: 1.0,
            ..Default::default()
        }]));
        context.OMSetRenderTargets(Some(&[target]), None);
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.VSSetShader(&program.vertex, None);
        context.PSSetShader(&program.pixel, None);
        context.PSSetConstantBuffers(0, Some(&[Some(program.constants.clone())]));
        context.PSSetSamplers(0, Some(&[Some(program.sampler.clone())]));
        let view = Some(picture.view.clone());
        context.PSSetShaderResources(0, Some(&[view.clone(), view.clone(), view.clone(), view]));
        context.Draw(3, 0);
        context.End(&query);
        context.Flush();
        // Until it is through, so that what is logged is how long it took; some seconds at the most.
        let started = Instant::now();
        let mut done = BOOL(0);
        while !done.as_bool() && started.elapsed() < Duration::from_secs(10) {
            // It leaves `done` as it is for as long as the drawing is not through.
            context.GetData(
                &query,
                Some((&raw mut done).cast()),
                size_of::<BOOL>() as u32,
                0,
            )?;
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    Ok(())
}

struct MenuCrop {
    texture: Texture,
    size: (u32, u32),
    region: ScreenRect,
    rotation: u32,
}

/// Popup-sized presentation surface using the same GPU-only DXGI crops as the Dock.
pub(crate) struct MenuShader {
    capture: Option<DockCapture>,
    device: ID3D11Device,
    gpu: Gpu,
    target: ID3D11RenderTargetView,
    surface: DCompWindowSurface,
    program: Program,
    overlay: Texture,
    /// The page turned away from, where it was, as large as `overlay`.
    going: Option<Texture>,
    crops: [Option<RenderCrop>; CROP_SLOTS],
    backdrop: Option<MenuCrop>,
    retry_crop: bool,
    rect: ScreenRect,
    material: MenuMaterial,
    uploaded: Option<MenuMaterial>,
    pub(super) backdrop_presents: u32,
    pub(super) live: bool,
    /// Reads what is behind, for surfaces whose text follows it.
    ink: Option<InkMeter>,
    /// The text as `light_text` had it last.
    text: Option<GlassInk>,
    busy: Easing,
    shade: Easing,
    /// Blurs what is behind, for surfaces more frosted than the Dock.
    blur: Option<GlassBlur>,
    /// Goes up with each backdrop that comes.
    backdrops: u32,
    /// The only part of the surface there is anything on (`draw_only_on`), and what keeps to it.
    only_on: Option<ScreenRect>,
    keeps_to: Option<ID3D11RasterizerState>,
}

/// How far around the island its shadow goes, in DIPs.
const ISLAND_SHADOW: f32 = 40.0;

/// Clamps a local-pixel dirty rectangle into a non-empty `D3D11_BOX` within `surface`.
fn dirty_rect_to_d3d_box(dirty: ScreenRect, surface: (u32, u32)) -> Option<D3D11_BOX> {
    let (sw, sh) = (surface.0 as i32, surface.1 as i32);
    if sw <= 0 || sh <= 0 || dirty.width <= 0 || dirty.height <= 0 {
        return None;
    }
    let left = dirty.x.clamp(0, sw);
    let top = dirty.y.clamp(0, sh);
    let right = dirty.right().clamp(0, sw);
    let bottom = dirty.bottom().clamp(0, sh);
    if right <= left || bottom <= top {
        return None;
    }
    Some(D3D11_BOX {
        left: left as u32,
        top: top as u32,
        front: 0,
        right: right as u32,
        bottom: bottom as u32,
        back: 1,
    })
}

impl MenuShader {
    /// One that nothing is seen through, and that therefore follows no desktop.
    pub(crate) fn opaque(ctx: &DCompContext, hwnd: HWND, rect: ScreenRect) -> Result<Self> {
        Self::with_capture(ctx, hwnd, rect, None)
    }

    pub(crate) fn new(
        ctx: &DCompContext,
        hwnd: HWND,
        rect: ScreenRect,
        capture_source: Option<&CaptureSource>,
    ) -> Result<Self> {
        let capture = if let Some(source) = capture_source {
            source.subscribe(hwnd).ok_or(E_FAIL)?
        } else {
            // SAFETY: A standalone menu uses the adapter that owns its presentation surface.
            let adapter = unsafe { ctx.dxgi_device()?.GetAdapter()? };
            DockCapture::start(hwnd, adapter)
                .map_err(|error| Error::new(E_FAIL, error.to_string()))?
        };
        Self::with_capture(ctx, hwnd, rect, Some(capture))
    }

    fn with_capture(
        ctx: &DCompContext,
        hwnd: HWND,
        rect: ScreenRect,
        capture: Option<DockCapture>,
    ) -> Result<Self> {
        let size = (rect.width as u32, rect.height as u32);
        let device = ctx.device();
        wait_until_warm();
        let (vs, ps) = menu_shaders()?;
        let program = Program::from_shaders(device, vs, ps, size_of::<MenuMaterial>() as u32)?;
        let overlay = Texture::new(device, size)?;
        let surface = ctx
            .create_surface(hwnd, size.0, size.1, true)
            .ok_or(E_FAIL)?;
        let mut target = None;
        // SAFETY: All resources use the same presentation device and premultiplied format.
        unsafe { device.CreateRenderTargetView(&surface.backbuffer()?, None, Some(&mut target))? };
        let target = target.ok_or(E_FAIL)?;
        // Start while the capture-excluded popup is still hidden so the first morph can use it.
        if let Some(capture) = &capture {
            capture.request(rect, size);
        }
        Ok(Self {
            capture,
            device: device.clone(),
            gpu: ctx.gpu().clone(),
            target,
            surface,
            program,
            overlay,
            going: None,
            crops: std::array::from_fn(|_| None),
            backdrop: None,
            retry_crop: false,
            rect,
            material: MenuMaterial::default(),
            uploaded: None,
            backdrop_presents: 0,
            live: false,
            ink: None,
            text: None,
            busy: Easing::default(),
            shade: Easing::default(),
            blur: None,
            backdrops: 0,
            only_on: None,
            keeps_to: None,
        })
    }

    pub(crate) fn waitable_handle(&self) -> Option<HANDLE> {
        self.surface.waitable_handle()
    }

    /// From now on only `part` of the surface is drawn, the rest being clear: the island's is made
    /// for it open, and it is small nearly all the time.
    pub(crate) fn draw_only_on(&mut self, part: ScreenRect) {
        if self.keeps_to.is_none() {
            let within = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ScissorEnable: true.into(),
                ..Default::default()
            };
            // SAFETY: A state of this device, described in full.
            let _ = unsafe {
                self.device.CreateRasterizerState(&within, Some(&mut self.keeps_to))
            };
        }
        self.only_on = Some(part);
    }

    /// From now on only what changes behind `part` of the surface is drawn anew, as its glass reads
    /// no more than that.
    pub(crate) fn watch_only(&self, part: ScreenRect) {
        if let Some(capture) = &self.capture {
            let (x, y) = (self.rect.x + part.x, self.rect.y + part.y);
            let part = ScreenRect::new(x, y, part.width, part.height);
            capture.watch(Some(watched_around(part)));
        }
    }

    /// Whether its window is on the screen. One that is kept for the next time, hidden, needs none
    /// of what changes behind it: the capture follows the desktop for whoever does. Nor does it
    /// keep what was behind it: shown again over something else (a game come to the front), that
    /// would be another app's picture. The capture hands it the newest at once
    /// (`State::take_woken`), and it is best not drawn before (`has_backdrop`): glass with no
    /// picture is of another tone, and turning into the real one it blinks.
    pub(crate) fn set_seen(&mut self, seen: bool) {
        if !seen && let Some(crop) = &mut self.backdrop {
            crop.region = ScreenRect::default();
        }
        if let Some(capture) = &self.capture {
            if seen {
                // A picture handed over while it was going away is from before too.
                let _ = capture.with_frame(true, |_| ());
                capture.show_again();
            } else {
                capture.set_pace(CapturePace::Asleep);
            }
        }
    }

    pub(super) fn capture_source(&self) -> Option<CaptureSource> {
        self.capture.as_ref().map(DockCapture::source)
    }

    /// The window moved its top-left to (`x`, `y`) on screen, at the same size: the glass
    /// refracts what is under it there, from the next crop on (the last one is drawn where it
    /// was meanwhile).
    pub(crate) fn move_to(&mut self, x: i32, y: i32) {
        if (self.rect.x, self.rect.y) == (x, y) {
            return;
        }
        self.rect.x = x;
        self.rect.y = y;
        if let Some(capture) = &self.capture {
            capture.request(self.rect, (self.rect.width as u32, self.rect.height as u32));
        }
    }

    /// Takes the picture of a page turned away from, at `at` (left, top, width, height) of the
    /// surface, for `GlassFace::going`.
    pub(crate) fn set_going(&mut self, at: [usize; 4], pixels: &[u32]) -> Result<()> {
        let [x, y, w, h] = at;
        let size = (
            self.rect.width.max(0) as usize,
            self.rect.height.max(0) as usize,
        );
        if w == 0 || h == 0 || x + w > size.0 || y + h > size.1 || pixels.len() < w * h {
            return Ok(());
        }
        if self.going.is_none() {
            self.going = Some(Texture::new(&self.device, (size.0 as u32, size.1 as u32))?);
        }
        let going = self.going.as_ref().ok_or(E_FAIL)?;
        let place = D3D11_BOX {
            left: x as u32,
            top: y as u32,
            front: 0,
            right: (x + w) as u32,
            bottom: (y + h) as u32,
            back: 1,
        };
        // SAFETY: `place` is within the texture and `pixels` holds that many rows of it.
        unsafe {
            self.gpu.turn().UpdateSubresource(
                &going.texture,
                0,
                Some(&place),
                pixels.as_ptr().cast(),
                w as u32 * 4,
                0,
            );
        }
        Ok(())
    }

    pub(crate) fn present(
        &mut self,
        pixels: Option<&[u32]>,
        material: MenuMaterial,
        vsync: bool,
    ) -> Result<bool> {
        self.present_region(pixels.map(|p| (p, None)), material, vsync)
    }

    /// Gives the surface these parts of the foreground buffer, to be presented with the next.
    pub(crate) fn upload_parts(&mut self, pixels: &[u32], parts: &[ScreenRect]) {
        let size = (self.rect.width.max(0) as u32, self.rect.height.max(0) as u32);
        if pixels.len() < size.0 as usize * size.1 as usize {
            return;
        }
        let turn = self.gpu.turn();
        for part in parts {
            let Some(place) = dirty_rect_to_d3d_box(*part, size) else {
                continue;
            };
            let from = place.top as usize * size.0 as usize + place.left as usize;
            // SAFETY: `place` is clamped to the surface, and `pixels` holds all of it.
            unsafe {
                turn.UpdateSubresource(
                    &self.overlay.texture,
                    0,
                    Some(&place),
                    pixels.as_ptr().add(from).cast(),
                    size.0 * 4,
                    0,
                );
            }
        }
    }

    /// Presents the glass surface, optionally uploading either the entire foreground buffer
    /// (`dirty == None`) or only a clamped sub-rectangle (`dirty == Some(rect)`) via `D3D11_BOX`.
    pub(crate) fn present_region(
        &mut self,
        pixels: Option<(&[u32], Option<ScreenRect>)>,
        material: MenuMaterial,
        vsync: bool,
    ) -> Result<bool> {
        self.update_backdrop()?;
        self.material = material;
        // All of the frame is one turn, its present too.
        let gpu = self.gpu.clone();
        let turn = gpu.turn();
        if let Some((pixels, dirty)) = pixels {
            let surface_w = self.rect.width.max(0) as u32;
            let surface_h = self.rect.height.max(0) as u32;
            let row_pitch = surface_w * 4;
            match dirty {
                Some(rect) => {
                    if let Some(box_) = dirty_rect_to_d3d_box(rect, (surface_w, surface_h)) {
                        let offset =
                            (box_.top as usize) * (surface_w as usize) + box_.left as usize;
                        // SAFETY: `dirty_rect_to_d3d_box` clamps `box_` within `surface_w x surface_h`,
                        // and `pixels` holds the full popup surface (`surface_w * surface_h`).
                        unsafe {
                            turn.UpdateSubresource(
                                &self.overlay.texture,
                                0,
                                Some(&box_),
                                pixels.as_ptr().add(offset).cast(),
                                row_pitch,
                                0,
                            );
                        }
                    }
                }
                None => {
                    // SAFETY: The renderer owns a full popup-sized premultiplied BGRA buffer.
                    unsafe {
                        turn.UpdateSubresource(
                            &self.overlay.texture,
                            0,
                            None,
                            pixels.as_ptr().cast(),
                            row_pitch,
                            0,
                        );
                    }
                }
            }
        }
        self.draw(&turn);
        if vsync {
            self.surface.present_gpu_vsync()?;
        } else {
            self.surface.present_gpu()?;
        }
        Ok(!self.retry_crop)
    }

    /// The text over `area` (as `read_behind` takes it): light or dark as `theme` has it, or on
    /// glass set clearer than that as what is behind asks. Asked with each frame, it changes some
    /// milliseconds after that does.
    pub(crate) fn text_over(&mut self, area: [f32; 4], theme: &DockTheme) -> GlassText {
        let ink = match self.text {
            Some(ink) if theme.tone_kept() < 1.0 => ink,
            _ => GlassInk::of_theme(theme),
        };
        let (behind, more) = self.read_behind(area);
        let (busy, moving) = behind.map_or((0.0, false), |behind| {
            self.busy.toward(behind.busy(), Instant::now())
        });
        let ink = behind.map_or(ink, |behind| ink.following(&behind, theme, MENU));
        self.text = Some(ink);
        let (shade, turning) = self
            .shade
            .toward(f32::from(u8::from(ink.light_text)), Instant::now());
        GlassText {
            light: ink.light_text,
            shade,
            busy,
            moving: moving || more || turning,
        }
    }

    /// What was read last of the colours behind `area` (centre and half size, in the surface's
    /// pixels), and whether there is more to read. It never waits for the GPU: what is asked for
    /// now is there some milliseconds later.
    pub(crate) fn read_behind(&mut self, area: [f32; 4]) -> (Option<Behind>, bool) {
        let Some(crop) = self
            .backdrop
            .as_ref()
            .filter(|crop| !crop.region.is_empty())
        else {
            return (None, false);
        };
        if self.ink.is_none() {
            self.ink = InkMeter::new(&self.device).ok();
        }
        let Some(meter) = &mut self.ink else {
            return (None, false);
        };
        let region = crop.region;
        let place = [
            (region.x - self.rect.x) as f32,
            (region.y - self.rect.y) as f32,
            region.width as f32,
            region.height as f32,
        ];
        let sampling = [
            1.0 / crop.size.0 as f32,
            1.0 / crop.size.1 as f32,
            crop.rotation as f32,
            1.0,
        ];
        meter.read(&self.gpu.turn(), &crop.texture.view, area, place, sampling, self.backdrops)
    }

    /// Leaves nothing drawn, for a window about to be hidden until the next time: it comes up with
    /// the last frame it had, for as long as the GPU, busy with a game, has not got to the new one.
    pub(crate) fn present_nothing(&self) -> Result<()> {
        if let Some(handle) = self.waitable_handle() {
            // SAFETY: The live swap chain's own event: this frame takes its turn as any other.
            unsafe { WaitForSingleObject(handle, 0) };
        }
        let turn = self.gpu.turn();
        // SAFETY: The surface's own target, on the device it was made with.
        unsafe { turn.ClearRenderTargetView(&self.target, &[0.0; 4]) };
        self.surface.present_gpu()
    }

    /// Whether there is a picture of what is behind to draw, taking the one that came if any did.
    pub(crate) fn has_backdrop(&mut self) -> bool {
        let _ = self.update_backdrop();
        self.backdrop.as_ref().is_some_and(|crop| !crop.region.is_empty())
    }

    /// Has what is behind before the first frame is drawn, waiting up to `most` for it: for a
    /// capture that starts with this surface.
    pub(crate) fn wait_for_backdrop(&mut self, most: Duration) {
        let start = Instant::now();
        while !matches!(self.update_backdrop(), Ok(true) | Err(_)) && start.elapsed() < most {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The colour (`0xAARRGGBB`) the glass has of what is behind (`x`, `y`) on the screen, as the
    /// last crop it took had it.
    #[cfg(test)]
    pub(crate) fn backdrop_at(&self, x: i32, y: i32) -> Option<u32> {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
            D3D11_USAGE_STAGING,
        };
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
        let crop = self.backdrop.as_ref().filter(|crop| !crop.region.is_empty())?;
        let (lx, ly) = (x - crop.region.x, y - crop.region.y);
        if crop.rotation != 0 || lx < 0 || ly < 0 || lx >= crop.region.width || ly >= crop.region.height {
            return None;
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        // SAFETY: A 1x1 staging texture of this device, read once below.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut staging)) }.ok()?;
        let staging = staging?;
        let turn = self.gpu.turn();
        let texel = D3D11_BOX {
            left: lx as u32,
            top: ly as u32,
            front: 0,
            right: lx as u32 + 1,
            bottom: ly as u32 + 1,
            back: 1,
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: Copies one texel within the crop, then maps it for reading on this same turn.
        unsafe {
            turn.CopySubresourceRegion(&staging, 0, 0, 0, 0, &crop.texture.texture, 0, Some(&texel));
            turn.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
            let px = *mapped.pData.cast::<u32>();
            turn.Unmap(&staging, 0);
            Some(px)
        }
    }

    pub(crate) fn present_backdrop(&mut self) -> Result<bool> {
        if self.update_backdrop()? {
            // SAFETY: The live swap chain owns the frame-latency event.
            if let Some(handle) = self.waitable_handle()
                && unsafe { WaitForSingleObject(handle, 0) } != WAIT_OBJECT_0
            {
                return Ok(false);
            }
            let gpu = self.gpu.clone();
            let turn = gpu.turn();
            self.draw(&turn);
            self.surface.present_gpu()?;
            self.backdrop_presents += 1;
        }
        Ok(!self.retry_crop)
    }

    fn update_backdrop(&mut self) -> Result<bool> {
        let capture = self.capture.take();
        let copied = capture
            .as_ref()
            .and_then(|capture| {
                capture.with_frame(!self.retry_crop, |frame| {
                    frame.map(|frame| self.copy_crop(frame))
                })
            })
            .flatten();
        self.capture = capture;
        let Some(copied) = copied else {
            return Ok(false);
        };
        let copied = copied?;
        self.retry_crop = !copied;
        Ok(copied)
    }

    fn copy_crop(&mut self, frame: &CaptureFrame) -> Result<bool> {
        let slot = &mut self.crops[frame.slot];
        if slot
            .as_ref()
            .is_none_or(|crop| !Arc::ptr_eq(&crop.shared, &frame.crop))
        {
            *slot = Some(RenderCrop::open(&self.device, &frame.crop)?);
        }
        let source = slot.as_ref().ok_or(E_FAIL)?;
        let size = frame.crop.size;
        if self.backdrop.as_ref().is_none_or(|crop| crop.size != size) {
            self.backdrop = Some(MenuCrop {
                texture: Texture::new(&self.device, size)?,
                size,
                region: ScreenRect::default(),
                rotation: 0,
            });
        }
        let backdrop = self.backdrop.as_mut().ok_or(E_FAIL)?;
        let Some(_lock) = CropLock::acquire(&source.mutex)? else {
            return Ok(false);
        };
        let (width, height) = (frame.region.width as u32, frame.region.height as u32);
        let (width, height) = if frame.rotation % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        };
        let region = D3D11_BOX {
            right: width,
            bottom: height,
            back: 1,
            ..Default::default()
        };
        // SAFETY: Both textures use the same device and format. Submit the cropped copy
        // under its keyed lock; the animation samples the local copy without waiting.
        unsafe {
            let src = source.view.GetResource()?;
            let turn = self.gpu.turn();
            turn.CopySubresourceRegion(
                &backdrop.texture.texture,
                0,
                0,
                0,
                0,
                &src,
                0,
                Some(&region),
            );
            turn.Flush();
        }
        backdrop.region = frame.region;
        backdrop.rotation = frame.rotation;
        self.live = true;
        self.backdrops = self.backdrops.wrapping_add(1);
        Ok(true)
    }

    fn draw(&mut self, context: &ID3D11DeviceContext) {
        let mut material = self.material;
        let cached = self
            .backdrop
            .as_ref()
            .filter(|crop| !crop.region.is_empty());
        if let Some(crop) = cached {
            let region = crop.region;
            material.crop = [
                (region.x - self.rect.x) as f32,
                (region.y - self.rect.y) as f32,
                region.width as f32,
                region.height as f32,
            ];
            material.sampling = [
                1.0 / crop.size.0 as f32,
                1.0 / crop.size.1 as f32,
                crop.rotation as f32,
                1.0,
            ];
        }
        let mut far = None;
        let blurred = cached
            .zip(material.wants_blur())
            .and_then(|(crop, deviation)| {
                if self.blur.as_ref().is_none_or(|blur| !blur.fits(crop.size)) {
                    self.blur = GlassBlur::new(&self.device, crop.size).ok();
                }
                let blur = self.blur.as_mut()?;
                let used = (crop.region.width as u32, crop.region.height as u32);
                let backdrop = Backdrop {
                    view: &crop.texture.view,
                    size: crop.size,
                    used: if crop.rotation % 2 == 1 {
                        (used.1, used.0)
                    } else {
                        used
                    },
                    turn: self.backdrops,
                };
                [material.frost[2], material.frost[3]] = blur.scale();
                let seen = blur.of(context, &backdrop, deviation);
                if let Some(deviation) = material.wants_far_blur() {
                    far = blur.far((&self.device, context), &backdrop, &seen, deviation);
                }
                Some(seen)
            });
        if blurred.is_none() {
            material.frost = [0.0; 4];
            material.material[2] = 0.0;
        }
        if far.is_none() {
            material.aside[0] = 0.0;
        }
        if self.going.is_none() {
            material.going[1] = 0.0;
        }

        // SAFETY: The context is this thread's for the frame, and the textures are the popup's own.
        unsafe {
            if self.uploaded != Some(material) {
                context.UpdateSubresource(
                    &self.program.constants,
                    0,
                    None,
                    (&raw const material).cast(),
                    0,
                    0,
                );
                self.uploaded = Some(material);
            }
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.rect.width as f32,
                Height: self.rect.height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            context.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.program.vertex, None);
            context.PSSetShader(&self.program.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
            context.PSSetShaderResources(
                0,
                Some(&[
                    cached.map(|crop| crop.texture.view.clone()),
                    Some(self.overlay.view.clone()),
                    blurred,
                    self.going.as_ref().map(|going| going.view.clone()),
                    far,
                ]),
            );
            let part = self.only_on.zip(self.keeps_to.as_ref());
            if let Some((on, keeps_to)) = part {
                // What the buffer had is not known.
                context.ClearRenderTargetView(&self.target, &[0.0; 4]);
                context.RSSetScissorRects(Some(&[RECT {
                    left: on.x,
                    top: on.y,
                    right: on.right(),
                    bottom: on.bottom(),
                }]));
                context.RSSetState(keeps_to);
            }
            context.Draw(3, 0);
            if part.is_some() {
                // What else this thread draws in the same turn is to be whole.
                context.RSSetState(None);
            }
            context.PSSetShaderResources(0, Some(&[None, None, None, None, None]));
        }
    }
}

#[cfg(test)]
#[path = "menu_glass_bench.rs"]
mod bench;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::menu_styler::MenuPalette;
    use shell_core::{AccentColor, Appearance, DockThemeMode, GlassParameter};
    use tidal_glass::math::{Vec2, sdf_continuous_rect_with_grad};
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
        ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    #[test]
    fn nothing_of_the_island_is_drawn_off_the_part_it_is_drawn_on() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        for scale in [1.0f32, 1.5, 2.0] {
            let size = ((640.0 * scale) as u32, (400.0 * scale) as u32);
            let middle = size.0 as f32 * 0.5;
            let desktop = vec![0xFF_C0_80_40u32; (size.0 * size.1) as usize];
            let nothing = vec![0u32; desktop.len()];
            // Small, playing music, with a drop beside it, and open; each at the edge or below it.
            for (wide, tall, shoulder, drop) in [
                (96.0, 26.0, 6.0, [0.0; 3]),
                (182.0, 33.0, 8.0, [0.0; 3]),
                (182.0, 33.0, 8.0, [120.0, 17.0, 15.0]),
                (500.0, 248.0, 14.0, [0.0; 3]),
            ] {
                for (top, theme, black) in [
                    (0.0, DockTheme::dark(), true),
                    (0.0, DockTheme::light(), false),
                    (8.0, DockTheme::dark(), false),
                ] {
                    let past = if top > 0.0 { 0.0 } else { 80.0 };
                    let half = Vec2::new(wide * 0.5 * scale, (tall + past) * 0.5 * scale);
                    let center = Vec2::new(middle, (top + tall) * scale - half.y);
                    let body = GlassShape::rounded(center, half, 16.0 * scale, 4.0);
                    let drop: [f32; 3] = if drop[2] > 0.0 {
                        [middle + drop[0] * scale, drop[1] * scale, drop[2] * scale]
                    } else {
                        [middle, 0.0, 0.0]
                    };
                    let shoulder = shoulder * scale;
                    let material =
                        MenuMaterial::island(body, shoulder, drop, scale, &theme, 1.0, black);
                    let drawn = gpu.render(size, &desktop, &nothing, material).expect("drawn");
                    let within = (size.0 as i32, size.1 as i32);
                    let on = MenuMaterial::island_is_on(&body, shoulder, drop, scale, within);
                    let past = drawn.iter().enumerate().filter(|(i, px)| {
                        let (x, y) = (*i as i32 % within.0, *i as i32 / within.0);
                        let inside = x >= on.x && x < on.right() && y >= on.y && y < on.bottom();
                        **px != 0 && !inside
                    });
                    let what = format!("{wide}x{tall} at {top}, {scale}x, black {black}: {on:?}");
                    assert_eq!(past.count(), 0, "{what}");
                    assert!(drawn.iter().any(|px| *px != 0), "{what}");
                    if wide < 200.0 {
                        let part = on.width * on.height;
                        assert!(part * 5 < within.0 * within.1, "{what}: most of it is left out");
                    }
                }
            }
        }
    }

    /// What the menu bar's glass and the island take the GPU, as large as they are on a display of
    /// 1920 pixels.
    #[test]
    #[ignore = "prints what the glass costs the GPU"]
    fn what_the_bar_and_the_island_cost() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        gpu.timing.set(true);
        let theme = DockTheme::dark();
        let picture = |size: (u32, u32)| -> Vec<u32> {
            (0..size.0 * size.1).map(|i| 0xFF00_0000 | (i.wrapping_mul(2_654_435_761) >> 8)).collect()
        };
        let show = |name: &str, size: (u32, u32), material: MenuMaterial| {
            let desktop = picture(size);
            let _ = gpu.render(size, &desktop, &vec![0; desktop.len()], material).expect("drawn");
            let (blur, draw) = gpu.took.get();
            println!("COST {name:<28} {:>4}x{:<4} blur {blur:6.1} us, draw {draw:6.1} us", size.0, size.1);
        };
        let bar = |frost: f32| {
            let size = (1920u32, 28u32);
            let half = Vec2::new(1000.0, 60.0);
            let body = GlassShape::rounded(Vec2::new(960.0, 28.0 - half.y), half, 0.0, 2.0);
            let none = [0.0; 4];
            let palette = MenuPalette::for_dock_theme(&theme);
            let mut material =
                MenuMaterial::new(body, none, none, none, none, [0.0; 2], 1.0, &theme, &palette)
                    .with_dock_pill(&theme, 1.0)
                    .with_tone(1.0, 4.0, 1.0, 0.0);
            material.material[2] = frost;
            material.page_fx[3] = 10.0;
            (size, material)
        };
        for (name, frost) in [("menu bar, slight blur", 0.0), ("menu bar, wide blur", 1.0)] {
            let (size, material) = bar(frost);
            show(name, size, material);
        }
        let half = Vec2::new(82.0, 55.0);
        let body = GlassShape::rounded(Vec2::new(288.0, 30.0 - half.y), half, 15.0, 4.0);
        for (name, black) in [("island, glass", false), ("island, black", true)] {
            let words = GlassText { light: true, shade: 1.0, busy: 1.0, moving: false };
            let mut material =
                MenuMaterial::island(body, 6.0, [288.0, 0.0, 0.0], 1.0, &theme, 1.0, black);
            if !black {
                material = material.with_text(words, &theme);
            }
            show(name, (576, 360), material);
        }
    }

    /// `desktop` with stripes over all of it but `part`.
    pub(crate) fn striped_but_for(desktop: &[u32], width: u32, part: ScreenRect) -> Vec<u32> {
        let place = |i: usize| (i as i32 % width as i32, i as i32 / width as i32);
        desktop
            .iter()
            .enumerate()
            .map(|(i, px)| match place(i) {
                (x, y) if part.contains(x, y) => *px,
                (x, y) if (x / 8 + y / 8) % 2 == 0 => 0xFF_FFFFFF,
                _ => 0xFF_000000,
            })
            .collect()
    }

    /// The most any channel of two pictures differs by.
    pub(crate) fn furthest_apart(one: &[u32], other: &[u32]) -> u32 {
        let channels = |px: u32| [px >> 24, (px >> 16) & 255, (px >> 8) & 255, px & 255];
        one.iter()
            .zip(other)
            .flat_map(|(a, b)| channels(*a).into_iter().zip(channels(*b)))
            .map(|(a, b)| a.abs_diff(b))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn what_changes_beside_what_the_island_reads_shows_nowhere_on_it() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        for scale in [1.0f32, 1.5] {
            let size = ((640.0 * scale) as u32, (400.0 * scale) as u32);
            let middle = size.0 as f32 * 0.5;
            let desktop = vec![0xFF_C0_80_40u32; (size.0 * size.1) as usize];
            let nothing = vec![0u32; desktop.len()];
            for (wide, tall, radius, drop) in [
                (164.0, 30.0, 15.0, [0.0; 3]),
                (182.0, 33.0, 16.0, [120.0, 17.0, 15.0]),
                (500.0, 248.0, 24.0, [0.0; 3]),
            ] {
                let mut blurry = DockTheme::dark();
                blurry.glass.blur_radius = Some(30.0);
                for theme in [DockTheme::dark(), DockTheme::light(), blurry] {
                    let half = Vec2::new(wide * 0.5 * scale, (tall + 80.0) * 0.5 * scale);
                    let center = Vec2::new(middle, tall * scale - half.y);
                    let body = GlassShape::rounded(center, half, radius * scale, 4.0);
                    let drop: [f32; 3] = if drop[2] > 0.0 {
                        [middle + drop[0] * scale, drop[1] * scale, drop[2] * scale]
                    } else {
                        [middle, 0.0, 0.0]
                    };
                    let shoulder = 8.0 * scale;
                    let words = GlassText { light: true, shade: 1.0, busy: 1.0, moving: false };
                    let material =
                        MenuMaterial::island(body, shoulder, drop, scale, &theme, 1.0, false)
                            .with_text(words, &theme);
                    let within = (size.0 as i32, size.1 as i32);
                    let part = material.island_reads(&body, shoulder, drop, scale, within);
                    let other = striped_but_for(&desktop, size.0, part);
                    let [one, other] = [&desktop, &other]
                        .map(|behind| gpu.render(size, behind, &nothing, material).expect("drawn"));
                    let apart = furthest_apart(&one, &other);
                    assert!(apart <= 2, "{wide}x{tall}, {scale}x: {apart} with {part:?}");
                    if wide < 200.0 && material.wants_blur().is_none_or(|blur| blur <= 10.0) {
                        let much = part.width * part.height;
                        assert!(much * 2 < within.0 * within.1, "{part:?} is most of it");
                    }
                }
            }
        }
    }

    pub(crate) struct HeadlessMenuGpu {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        program: Program,
        /// What the last picture took the GPU while `timing`, in microseconds: its blur, and the
        /// rest.
        pub(crate) took: std::cell::Cell<(f64, f64)>,
        pub(crate) timing: std::cell::Cell<bool>,
    }

    impl HeadlessMenuGpu {
        pub(crate) fn device(&self) -> &ID3D11Device {
            &self.device
        }

        pub(crate) fn context(&self) -> &ID3D11DeviceContext {
            &self.context
        }

        pub(crate) fn new() -> Result<Self> {
            let mut device = None;
            let mut context = None;
            // SAFETY: Headless D3D11 device creation without any HWND or swap chain.
            let created = unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            if created.is_err() {
                unsafe {
                    D3D11CreateDevice(
                        None,
                        D3D_DRIVER_TYPE_WARP,
                        Default::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )?;
                }
            }
            let device = device.ok_or(E_FAIL)?;
            let context = context.ok_or(E_FAIL)?;
            let (vs, ps) = menu_shaders()?;
            let program = Program::from_shaders(&device, vs, ps, size_of::<MenuMaterial>() as u32)?;
            Ok(Self {
                device,
                context,
                program,
                took: Default::default(),
                timing: Default::default(),
            })
        }

        /// What `draw` takes the GPU, in microseconds: the median of some runs of a hundred each.
        pub(crate) fn time(&self, draw: impl Fn(u32)) -> f64 {
            use windows::core::Interface;
            use windows::Win32::Graphics::Direct3D11::{
                D3D11_QUERY_DATA_TIMESTAMP_DISJOINT, D3D11_QUERY_DESC, D3D11_QUERY_TIMESTAMP,
                D3D11_QUERY_TIMESTAMP_DISJOINT, ID3D11Query,
            };
            const DRAWS: u32 = 100;
            let query = |kind| {
                let mut made: Option<ID3D11Query> = None;
                // SAFETY: A query of this device, described in full.
                unsafe {
                    let desc = D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 };
                    self.device.CreateQuery(&desc, Some(&mut made)).expect("a query");
                }
                made.expect("a query")
            };
            let run = |round: u32| {
                let whole = query(D3D11_QUERY_TIMESTAMP_DISJOINT);
                let (from, to) = (query(D3D11_QUERY_TIMESTAMP), query(D3D11_QUERY_TIMESTAMP));
                // SAFETY: The test's own context; each answer is as large as its query's.
                unsafe {
                    self.context.Begin(&whole);
                    self.context.End(&from);
                    (0..DRAWS).for_each(|at| draw(round * DRAWS + at));
                    self.context.End(&to);
                    self.context.End(&whole);
                    let answer = |of: &ID3D11Query, into: *mut std::ffi::c_void, size: usize| {
                        let get = self.context.vtable().GetData;
                        while get(self.context.as_raw(), of.as_raw(), into, size as u32, 0).0 != 0 {
                            std::thread::yield_now();
                        }
                    };
                    let mut clock = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
                    let (mut a, mut b) = (0u64, 0u64);
                    answer(&whole, (&raw mut clock).cast(), size_of_val(&clock));
                    answer(&from, (&raw mut a).cast(), 8);
                    answer(&to, (&raw mut b).cast(), 8);
                    (b - a) as f64 / clock.Frequency as f64 * 1e6 / f64::from(DRAWS)
                }
            };
            let mut runs: Vec<f64> = (0..12).map(run).collect();
            // The first ones have the GPU come out of its rest.
            runs.drain(..3);
            runs.sort_by(f64::total_cmp);
            runs[runs.len() / 2]
        }

        pub(crate) fn render(
            &self,
            size: (u32, u32),
            backdrop_bgra: &[u32],
            foreground_bgra: &[u32],
            material: MenuMaterial,
        ) -> Result<Vec<u32>> {
            self.render_turning(size, backdrop_bgra, foreground_bgra, None, material)
        }

        /// The same with the picture of a page turned away from, as large as the rest.
        pub(crate) fn render_turning(
            &self,
            size: (u32, u32),
            backdrop_bgra: &[u32],
            foreground_bgra: &[u32],
            going: Option<&[u32]>,
            mut material: MenuMaterial,
        ) -> Result<Vec<u32>> {
            let (w, h) = size;
            material.crop = [0.0, 0.0, w as f32, h as f32];
            material.sampling = [1.0 / w as f32, 1.0 / h as f32, 0.0, 1.0];
            let wanted = (material.wants_blur(), material.wants_far_blur());
            let pictures = (foreground_bgra, going);
            self.render_pictures(
                &self.program,
                size,
                backdrop_bgra,
                pictures,
                wanted,
                |scale| {
                    if let Some([across, down]) = scale {
                        [material.frost[2], material.frost[3]] = [across, down];
                    }
                    material
                },
            )
        }

        /// `program` over `size` pixels, its constants made once what is behind has been blurred
        /// by `blur` (a deviation in pixels). That blur is at `t2`, and at `t3` for the Dock.
        pub(crate) fn render_with<C: Copy>(
            &self,
            program: &Program,
            size: (u32, u32),
            backdrop_bgra: &[u32],
            foreground_bgra: &[u32],
            blur: Option<f32>,
            constants: impl FnOnce(Option<[f32; 2]>) -> C,
        ) -> Result<Vec<u32>> {
            let pictures = (foreground_bgra, None);
            self.render_pictures(program, size, backdrop_bgra, pictures, (blur, None), constants)
        }

        fn render_pictures<C: Copy>(
            &self,
            program: &Program,
            size: (u32, u32),
            backdrop_bgra: &[u32],
            (foreground_bgra, going): (&[u32], Option<&[u32]>),
            (blur, farther): (Option<f32>, Option<f32>),
            constants: impl FnOnce(Option<[f32; 2]>) -> C,
        ) -> Result<Vec<u32>> {
            let (w, h) = size;

            let make_srv_tex = |pixels: &[u32]| -> Result<
                windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView,
            > {
                let mut tex = None;
                let mut srv = None;
                let init = D3D11_SUBRESOURCE_DATA {
                    pSysMem: pixels.as_ptr().cast(),
                    SysMemPitch: w * 4,
                    SysMemSlicePitch: 0,
                };
                // SAFETY: `pixels` holds `w * h` BGRA u32 pixels for this synchronous call.
                unsafe {
                    self.device.CreateTexture2D(
                        &D3D11_TEXTURE2D_DESC {
                            Width: w,
                            Height: h,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_DEFAULT,
                            BindFlags:
                                windows::Win32::Graphics::Direct3D11::D3D11_BIND_SHADER_RESOURCE.0
                                    as u32,
                            ..Default::default()
                        },
                        Some(&init),
                        Some(&mut tex),
                    )?;
                    let tex = tex.ok_or(E_FAIL)?;
                    self.device
                        .CreateShaderResourceView(&tex, None, Some(&mut srv))?;
                    srv.ok_or_else(|| E_FAIL.into())
                }
            };

            let desktop_srv = make_srv_tex(backdrop_bgra)?;
            let fg_srv = make_srv_tex(foreground_bgra)?;
            let going = going.map(make_srv_tex).transpose()?;
            let mut blurred = None;
            let mut far = None;
            let mut blur_scale = None;
            if let Some(deviation) = blur {
                let mut blur = GlassBlur::new(&self.device, size)?;
                let backdrop = Backdrop {
                    view: &desktop_srv,
                    size,
                    used: size,
                    turn: 1,
                };
                let seen = blur.of(&self.context, &backdrop, deviation);
                blur_scale = Some(blur.scale());
                if let Some(deviation) = farther {
                    far = blur.far((&self.device, &self.context), &backdrop, &seen, deviation);
                }
                blurred = Some(seen);
                if self.timing.get() {
                    let blur = std::cell::RefCell::new(blur);
                    let took = self.time(|turn| {
                        blur.borrow_mut().of(&self.context, &Backdrop { turn: turn + 2, ..backdrop }, deviation);
                    });
                    self.took.set((took, 0.0));
                }
            }
            let constants = constants(blur_scale);

            let mut rt_tex: Option<ID3D11Texture2D> = None;
            let mut rtv: Option<ID3D11RenderTargetView> = None;
            let mut staging: Option<ID3D11Texture2D> = None;
            let mut out = vec![0u32; (w * h) as usize];
            // SAFETY: Offscreen render target + test-only staging readback (never used at runtime).
            unsafe {
                self.device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut rt_tex),
                )?;
                let rt_tex = rt_tex.ok_or(E_FAIL)?;
                self.device
                    .CreateRenderTargetView(&rt_tex, None, Some(&mut rtv))?;
                let rtv = rtv.ok_or(E_FAIL)?;

                self.device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut staging),
                )?;
                let staging = staging.ok_or(E_FAIL)?;

                self.context.UpdateSubresource(
                    &program.constants,
                    0,
                    None,
                    (&raw const constants).cast(),
                    0,
                    0,
                );
                self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    Width: w as f32,
                    Height: h as f32,
                    MaxDepth: 1.0,
                    ..Default::default()
                }]));
                self.context.OMSetRenderTargets(Some(&[Some(rtv)]), None);
                self.context
                    .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                self.context.VSSetShader(&program.vertex, None);
                self.context.PSSetShader(&program.pixel, None);
                self.context
                    .PSSetConstantBuffers(0, Some(&[Some(program.constants.clone())]));
                self.context
                    .PSSetSamplers(0, Some(&[Some(program.sampler.clone())]));
                self.context.PSSetShaderResources(
                    0,
                    Some(&[
                        Some(desktop_srv),
                        Some(fg_srv),
                        blurred.clone(),
                        going.or(blurred),
                        far,
                    ]),
                );
                self.context.Draw(3, 0);
                if self.timing.get() {
                    let took = self.time(|_| self.context.Draw(3, 0));
                    self.took.set((if blur.is_some() { self.took.get().0 } else { 0.0 }, took));
                }
                self.context
                    .PSSetShaderResources(0, Some(&[None, None, None, None, None]));
                self.context.OMSetRenderTargets(None, None);

                self.context.CopyResource(&staging, &rt_tex);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
                for y in 0..h as usize {
                    let src_row = std::slice::from_raw_parts(
                        mapped
                            .pData
                            .cast::<u8>()
                            .add(y * mapped.RowPitch as usize)
                            .cast::<u32>(),
                        w as usize,
                    );
                    out[y * w as usize..(y + 1) * w as usize].copy_from_slice(src_row);
                }
                self.context.Unmap(&staging, 0);
            }
            Ok(out)
        }
    }

    fn unpack(px: u32) -> (u8, u8, u8, u8) {
        (
            ((px >> 16) & 0xFF) as u8,
            ((px >> 8) & 0xFF) as u8,
            (px & 0xFF) as u8,
            ((px >> 24) & 0xFF) as u8,
        )
    }

    fn relative_luma(r: u8, g: u8, b: u8) -> f32 {
        let lin = |c: u8| {
            let v = c as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    fn contrast_ratio(bg: (u8, u8, u8), fg: (u8, u8, u8)) -> f32 {
        let a = relative_luma(bg.0, bg.1, bg.2);
        let b = relative_luma(fg.0, fg.1, fg.2);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn write_bmp(path: &std::path::Path, w: u32, h: u32, bgra: &[u32]) {
        let row_bytes = w * 3;
        let pad = (4 - (row_bytes % 4)) % 4;
        let stride = row_bytes + pad;
        let img_size = stride * h;
        let file_size = 54 + img_size;
        let mut buf = Vec::with_capacity(file_size as usize);
        buf.extend_from_slice(b"BM");
        buf.extend_from_slice(&file_size.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&54u32.to_le_bytes());
        buf.extend_from_slice(&40u32.to_le_bytes());
        buf.extend_from_slice(&(w as i32).to_le_bytes());
        buf.extend_from_slice(&(-(h as i32)).to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&24u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&img_size.to_le_bytes());
        buf.extend_from_slice(&2835u32.to_le_bytes());
        buf.extend_from_slice(&2835u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        for y in 0..h as usize {
            for x in 0..w as usize {
                let (r, g, b, _) = unpack(bgra[y * w as usize + x]);
                buf.push(b);
                buf.push(g);
                buf.push(r);
            }
            buf.resize(buf.len() + pad as usize, 0);
        }
        let _ = std::fs::write(path, buf);
    }

    #[test]
    fn live_controls_change_the_same_offscreen_menu_scene() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let size = (128, 120);
        let body = GlassShape::rounded(Vec2::new(64.0, 60.0), Vec2::new(40.0, 36.0), 16.0, 4.0);
        let backdrop: Vec<_> = (0..size.1)
            .flat_map(|y| {
                (0..size.0).map(move |x| {
                    0xFF00_0000
                        | (((x * 23 + y * 5) % 165) << 16)
                        | (((x * 7 + y * 31) % 190) << 8)
                        | ((x * 13 + y * 7) % 225)
                })
            })
            .collect();
        let foreground = vec![0; backdrop.len()];
        let render = |appearance| {
            let theme = DockTheme::light().with_appearance(appearance, false);
            let palette = MenuPalette::for_dock_theme(&theme);
            let material = MenuMaterial::new(
                body,
                [0.0; 4],
                [1.0, 1.0, 0.0, 0.0],
                [0.0; 4],
                [64.0, 60.0, 30.0, 12.0],
                [8.0, 1.0],
                1.0,
                &theme,
                &palette,
            );
            gpu.render(size, &backdrop, &foreground, material).unwrap()
        };
        let base = render(Appearance::default());
        for parameter in GlassParameter::ALL {
            let mut appearance = Appearance::default();
            parameter.set_fraction(&mut appearance.glass, 0.0);
            assert_ne!(
                base,
                render(appearance),
                "{parameter:?} did not change the menu"
            );
        }
        let mut appearance = Appearance::default();
        appearance.glass.tint_color = AccentColor::Purple;
        assert_ne!(base, render(appearance));
        assert_ne!(
            base,
            render(Appearance {
                accent: AccentColor::Green,
                ..Appearance::default()
            })
        );
    }

    /// The blur of any menu is the launcher's: the more there is to see behind, the further, until
    /// nothing is left of it to get in the way of the labels; and it never jumps from one to the next.
    #[test]
    fn a_menu_blurs_more_over_more_there_is_to_see() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let size = (260u32, 220u32);
        let body = GlassShape::rounded(Vec2::new(130.0, 110.0), Vec2::new(100.0, 80.0), 12.0, 4.0);
        let page: Vec<u32> = (0..size.0 * size.1)
            .map(|i| {
                if i / size.0 % 22 < 9 {
                    0xFF_181A1E
                } else {
                    0xFF_FFFFFF
                }
            })
            .collect();
        let empty = vec![0u32; page.len()];
        for theme in [DockTheme::light(), DockTheme::dark()] {
            let theme = theme.clone().with_tint_level(Some(0.01));
            let seen = [0.0, 0.35, 1.0].map(|busy| {
                let text = GlassText {
                    busy,
                    ..GlassText::of_theme(&theme)
                };
                let menu = MenuMaterial::new(
                    body,
                    [0.0; 4],
                    [1.0, 1.0, 0.0, 1.0],
                    [0.0; 4],
                    [0.0; 4],
                    [8.0, 0.0],
                    1.0,
                    &theme,
                    &MenuPalette::for_dock_theme(&theme),
                )
                .with_text(text, &theme);
                let out = gpu.render(size, &page, &empty, menu).unwrap();
                let column = (80..140).map(|y| (out[(y * size.0 + 130) as usize] >> 8) & 0xFF);
                column.clone().max().unwrap() - column.min().unwrap()
            });
            assert!(
                seen[0] > seen[1] && seen[1] > seen[2],
                "{:?}: {seen:?}",
                theme.mode
            );
            assert!(
                seen[2] < 24,
                "{:?}: the lines still show: {seen:?}",
                theme.mode
            );
        }

        let start = Instant::now();
        let mut easing = Easing::default();
        assert_eq!(
            easing.toward(0.2, start),
            (0.2, false),
            "the first is taken at once"
        );
        let frames: Vec<(f32, bool)> = (1..90)
            .map(|i| easing.toward(1.0, start + Duration::from_millis(i * 8)))
            .collect();
        assert!(frames[0].0 < 0.35 && frames[0].1);
        assert_eq!(frames.last(), Some(&(1.0, false)), "it settles");
    }

    /// A menu is the Dock's glass at any glass setting, of the same tint and colour, with more light
    /// of its own. Over what is dark a dark one is lighter by as much in every colour, as macOS 27's
    /// is (`night_glass`); a light one is thicker, a little whiter, and never darker.
    #[test]
    fn a_menu_is_the_docks_own_glass_with_every_setting() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let size = (240u32, 200u32);
        let body = GlassShape::rounded(Vec2::new(120.0, 100.0), Vec2::new(88.0, 68.0), 20.0, 4.0);
        let empty = vec![0u32; (size.0 * size.1) as usize];
        let strong = shell_core::GlassProfile {
            tint_level: Some(0.35),
            tint_color: AccentColor::Blue,
            refraction_strength: 1.6,
            saturation_boost: 1.4,
            rim_light_intensity: 1.59,
            bevel_width: 8.0,
            ..shell_core::GlassProfile::default()
        };
        for glass in [shell_core::GlassProfile::default(), strong] {
            for (dark, backdrop) in [(false, 0xFF_F4F0EC), (true, 0xFF_161A20)] {
                let mode = if dark {
                    DockThemeMode::Dark
                } else {
                    DockThemeMode::Light
                };
                let theme = DockTheme::from_mode(mode).with_appearance(
                    Appearance {
                        glass: shell_core::GlassProfile {
                            style: shell_core::GlassMode::fixed(mode),
                            ..glass
                        },
                        ..Appearance::default()
                    },
                    dark,
                );
                let menu = MenuMaterial::new(
                    body,
                    [0.0; 4],
                    [1.0, 1.0, 0.0, 1.0],
                    [0.0; 4],
                    [0.0; 4],
                    [8.0, 0.0],
                    1.0,
                    &theme,
                    &MenuPalette::for_dock_theme(&theme),
                );
                let desktop = vec![backdrop; empty.len()];
                let menu_px = gpu.render(size, &desktop, &empty, menu).unwrap();
                let dock = menu.with_dock_pill(&theme, 1.0);
                let dock_px = gpu.render(size, &desktop, &empty, dock).unwrap();
                // Well inside: its edge is a thicker one than the Dock's (`thick_edge`).
                for (x, y) in [(120, 100), (120, 60), (60, 100), (180, 130)] {
                    let at = (y * size.0 + x) as usize;
                    let (a, b) = (unpack(menu_px[at]), unpack(dock_px[at]));
                    let parts = [(a.0, b.0), (a.1, b.1), (a.2, b.2)];
                    // A light menu is whiter than the Dock, which lets more through.
                    let over = parts.map(|(menu, dock)| i32::from(menu) - i32::from(dock));
                    let (least, most) = (over.iter().min().unwrap(), over.iter().max().unwrap());
                    // With a colour of one's own the two still lean the same way, though the
                    // Dock's glass is macOS Tahoe's and a menu's macOS 27's.
                    let (dimmer, apart) = if glass == strong { (-8, 30) } else { (10, 12) };
                    let near =
                        !dark || (*least >= dimmer && *most <= 45 && most - least <= apart);
                    let whiter = dark
                        || parts
                            .iter()
                            .all(|&(menu, dock)| menu.saturating_add(3) >= dock);
                    assert!(
                        near && whiter,
                        "{mode:?} at {x},{y}: menu {a:?}, Dock {b:?}"
                    );
                }
            }
        }
    }

    /// How light the launcher's clear glass is beside a square of its text's colour (a `picture`,
    /// marked as one, or a letter; or with nothing there), in each of some rows over `desktop`.
    fn beside_a_square(
        gpu: &HeadlessMenuGpu,
        desktop: &[u32],
        light: bool,
        square: Option<bool>,
    ) -> Vec<i32> {
        let size = (240u32, 200u32);
        let body = GlassShape::rounded(Vec2::new(120.0, 100.0), Vec2::new(100.0, 80.0), 20.0, 4.0);
        let theme = DockTheme::light().with_tint_level(Some(0.0));
        let palette = MenuPalette::for_dock_theme(&theme);
        let tile = |center, half_size| GlassTile {
            center,
            half_size,
            radius: 8.0,
            lift: 0.0,
        };
        let fuse = GlassFuse {
            dock: tile([120.0, 600.0], [80.0, 30.0]),
            neck: tile([120.0, 600.0], [0.0, 0.0]),
            blend: 0.1,
            light_text: light,
            ..GlassFuse::default()
        };
        let material = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 2],
            1.0,
            &theme,
            &palette,
        )
        .with_dock_pill(&theme, 1.0)
        .with_fuse(fuse)
        .with_face(&GlassFace::default(), 1.0, &theme);
        let mut content = vec![0u32; desktop.len()];
        if let Some(picture) = square {
            let letter = if light { 0xFFEF_EFEF } else { 0xFF11_1111 };
            for y in 80..120 {
                content[y * size.0 as usize + 100..][..40].fill(if picture {
                    as_picture(letter)
                } else {
                    letter
                });
            }
        }
        let out = gpu.render(size, desktop, &content, material).unwrap();
        (90..110)
            .map(|y| i32::from(unpack(out[y * size.0 as usize + 97]).1))
            .collect()
    }

    /// Around letters on clear glass the lines of what is behind are smoothed out, and over something
    /// even nothing is changed. Around icons, however black or white, nothing ever is: it looked like
    /// a blur around them.
    #[test]
    fn only_around_letters_is_what_is_behind_smoothed_out() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        for light in [false, true] {
            for shade in [0xFF00_0000u32, 0xFF80_8080, 0xFFFF_FFFF] {
                let even = vec![shade; 240 * 200];
                let bare = beside_a_square(&gpu, &even, light, None);
                for picture in [false, true] {
                    let beside = beside_a_square(&gpu, &even, light, Some(picture));
                    let most = bare
                        .iter()
                        .zip(&beside)
                        .map(|(a, b)| (a - b).abs())
                        .max()
                        .unwrap();
                    assert!(
                        most <= 2,
                        "over {shade:08X}, light {light}, picture {picture}: {most}"
                    );
                }
            }
            let lines: Vec<u32> = (0..240 * 200)
                .map(|i| {
                    if i / 240 % 12 < 6 {
                        0xFF20_2020
                    } else {
                        0xFFC0_C0C0
                    }
                })
                .collect();
            let rough = |square| {
                let rows = beside_a_square(&gpu, &lines, light, square);
                rows.iter().max().unwrap() - rows.iter().min().unwrap()
            };
            let (bare, letter, picture) = (rough(None), rough(Some(false)), rough(Some(true)));
            assert!(
                letter * 10 < bare * 8,
                "light {light}: {letter} beside a letter, {bare} without"
            );
            assert!(
                (picture - bare).abs() <= 2,
                "light {light}: {picture} beside an icon, {bare} without"
            );
        }
    }

    /// As its text turns from dark to light the glass goes with it, a little with each frame.
    #[test]
    fn the_glass_turns_with_its_text_and_never_jumps() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let size = (240u32, 200u32);
        let body = GlassShape::rounded(Vec2::new(120.0, 100.0), Vec2::new(100.0, 80.0), 20.0, 4.0);
        let empty = vec![0u32; (size.0 * size.1) as usize];
        let theme = DockTheme::light();
        let theme = theme.with_tint_level(Some(0.0));
        for shade in [0xFF40_4040u32, 0xFF80_8080, 0xFFE0_E0E0] {
            let desktop = vec![shade; empty.len()];
            let steps: Vec<i32> = (0..=10)
                .map(|step| {
                    let material = MenuMaterial::new(
                        body,
                        [0.0; 4],
                        [1.0, 1.0, 0.0, 0.0],
                        [0.0; 4],
                        [0.0; 4],
                        [0.0; 2],
                        1.0,
                        &theme,
                        &MenuPalette::for_dock_theme(&theme),
                    )
                    .with_text(GlassText::of_theme(&theme), &theme)
                    .with_shade(step as f32 / 10.0);
                    let out = gpu.render(size, &desktop, &empty, material).unwrap();
                    i32::from(unpack(out[(100 * size.0 + 120) as usize]).1)
                })
                .collect();
            let whole = steps[0] - steps[10];
            assert!(whole > 5, "{shade:08X}: {steps:?}");
            let even = steps
                .windows(2)
                .all(|two| (two[0] - two[1] - whole / 10).abs() <= 2);
            assert!(even, "{shade:08X}: {steps:?}");
        }
    }

    /// The rim of a menu, as on macOS 27's: a fine line of what is seen through it, lighter. On light
    /// glass brightest along its foot, less along its top and faint at its sides; on dark glass as
    /// bright all round. Never further in, and never plain white over the dark: that is an outline,
    /// not glass.
    #[test]
    fn a_menus_edge_glints_above_and_below_and_is_no_outline() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let size = (240u32, 200u32);
        let body = GlassShape::rounded(Vec2::new(120.0, 100.0), Vec2::new(88.0, 68.0), 20.0, 4.0);
        let empty = vec![0u32; (size.0 * size.1) as usize];
        for theme in [DockTheme::light(), DockTheme::dark()] {
            let menu = MenuMaterial::new(
                body,
                [0.0; 4],
                [1.0, 1.0, 0.0, 1.0],
                [0.0; 4],
                [0.0; 4],
                [8.0, 0.0],
                1.0,
                &theme,
                &MenuPalette::for_dock_theme(&theme),
            );
            for backdrop in [0xFF10_1216, 0xFF60_6468, 0xFFF4_F4F4] {
                let out = gpu
                    .render(size, &vec![backdrop; empty.len()], &empty, menu)
                    .unwrap();
                let at = |x: u32, y: u32| i32::from(unpack(out[(y * size.0 + x) as usize]).1);
                let pane = at(120, 100);
                // The side's last pixel is only partly covered: as light as it is where it is.
                let (_, green, _, alpha) = unpack(out[(100 * size.0 + 207) as usize]);
                let side = i32::from(green) * 255 / i32::from(alpha).max(1);
                let (above, below, inside) = (at(120, 32), at(120, 167), at(120, 42));
                let told = format!(
                    "{:?} {backdrop:08X}: {above} {below} {side} {inside} {pane}",
                    theme.mode
                );
                // There is no lighter than nearly white.
                assert!(above > pane + 4 || pane > 235, "{told}");
                if theme.mode.is_dark() {
                    assert!((above - below).abs() <= 4 && (side - above).abs() <= 12, "{told}");
                } else {
                    assert!(below >= above && above >= pane - 1, "{told}");
                    assert!(side - pane <= (above - pane) / 2 + 2, "an outline: {told}");
                }
                assert!((inside - pane).abs() <= 6, "a frame inside it: {told}");
                assert!(
                    theme.mode.is_dark() == (pane < 128) && above < pane + 110,
                    "{told}"
                );
            }
        }
    }

    /// Round a corner the two fine lines of a menu's edge go on as they do along its sides. Each is
    /// about a pixel wide, and seen only at the middles of the pixels it crosses it was there in one
    /// and not in the next: a row of dashes, as if the edge had come off the glass.
    #[test]
    fn a_menus_lines_go_on_evenly_round_its_corners() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let mut told = Vec::new();
        for theme in [DockTheme::dark(), DockTheme::light()] {
            for scale in [1.0f32, 1.25, 1.5, 2.0] {
                let side = (120.0 * scale) as usize;
                let half = Vec2::new((40.0 * scale).round(), (40.0 * scale).round());
                let middle = side as f32 / 2.0;
                let (radius, ..) = crate::glass_menu::concentric_menu_radii(scale);
                let menu = MenuMaterial::new(
                    GlassShape::rounded(Vec2::new(middle, middle), half, radius, 4.0),
                    [0.0; 4],
                    [1.0, 1.0, 0.0, 0.0],
                    [0.0; 4],
                    [0.0; 4],
                    [8.0, 0.0],
                    scale,
                    &theme,
                    &MenuPalette::for_dock_theme(&theme),
                )
                .with_text(GlassText::of_theme(&theme), &theme);
                for behind in [0xFFFF_FFFFu32, 0xFF1E_1E1E, 0xFF5F_5F5F] {
                    // Light glass over the dark is uneven for its silhouette alone. The dashes came
                    // to as much as 3.8 on dark glass at 1x and 6.2 at 2x, and to 1.9 on light.
                    let most = match (theme.mode.is_dark(), behind) {
                        (true, _) if scale < 2.0 => 2.0,
                        (true, _) => 3.0,
                        (false, 0xFFFF_FFFF) => 1.15,
                        (false, _) => 3.7,
                    };
                    let drawn = gpu
                        .render(
                            (side as u32, side as u32),
                            &vec![behind; side * side],
                            &vec![0; side * side],
                            menu,
                        )
                        .unwrap();
                    let seen: Vec<f32> = drawn
                        .iter()
                        .map(|&px| {
                            let (_, green, _, alpha) = unpack(px);
                            f32::from(green)
                                + f32::from(unpack(behind).1) * (1.0 - f32::from(alpha) / 255.0)
                        })
                        .collect();
                    // As an eye sees it from where a screen is: a little of each pixel in the next.
                    let soft = |x: i32, y: i32| {
                        let mut sum = 0.0;
                        for (dy, down) in [(-1, 1.0), (0, 2.0), (1, 1.0)] {
                            for (dx, across) in [(-1, 1.0), (0, 2.0), (1, 1.0)] {
                                sum += seen[(y + dy) as usize * side + (x + dx) as usize] * down * across;
                            }
                        }
                        sum / 16.0
                    };
                    let mut worst = 0.0f32;
                    for beside in [-0.6 * scale, -0.2 * scale, 0.2 * scale] {
                        const STEPS: usize = 120;
                        const AROUND: usize = 15;
                        let along: Vec<f32> = (0..STEPS)
                            .map(|step| {
                                // Out from inside the corner until `beside` pixels from its edge.
                                let turn = step as f32 / (STEPS - 1) as f32 * std::f32::consts::FRAC_PI_2;
                                let way = Vec2::new(turn.cos(), turn.sin());
                                let from = Vec2::new(half.x - radius * 1.35, half.y - radius * 1.35);
                                let (mut near, mut far) = (0.0f32, 3.0 * radius);
                                for _ in 0..24 {
                                    let at = (near + far) / 2.0;
                                    let p = Vec2::new(from.x + way.x * at, from.y + way.y * at);
                                    let (d, _) = sdf_continuous_rect_with_grad(p, half, radius);
                                    if d < beside { near = at } else { far = at }
                                }
                                let x = middle + from.x + way.x * near - 0.5;
                                let y = middle + from.y + way.y * near - 0.5;
                                let (left, top) = (x.floor(), y.floor());
                                let (fx, fy) = (x - left, y - top);
                                let (left, top) = (left as i32, top as i32);
                                (soft(left, top) * (1.0 - fx) + soft(left + 1, top) * fx) * (1.0 - fy)
                                    + (soft(left, top + 1) * (1.0 - fx) + soft(left + 1, top + 1) * fx) * fy
                            })
                            .collect();
                        // What changes slowly is the light, which is not the same all round.
                        let off: Vec<f32> = (AROUND..STEPS - AROUND)
                            .map(|i| {
                                let round = &along[i - AROUND..=i + AROUND];
                                along[i] - round.iter().sum::<f32>() / round.len() as f32
                            })
                            .collect();
                        let ripple = (off.iter().map(|v| v * v).sum::<f32>() / off.len() as f32).sqrt();
                        worst = worst.max(ripple);
                    }
                    told.push((worst > most, format!(
                        "{:?} at {scale} over {behind:08X}: {worst:.2} of {most}",
                        theme.mode
                    )));
                }
            }
        }
        let all: Vec<&str> = told.iter().map(|(_, line)| line.as_str()).collect();
        println!("{}", all.join("\n"));
        assert!(told.iter().all(|(uneven, _)| !uneven), "{all:#?}");
    }

    /// The fine dark line around a menu is macOS 27's: the same on all four sides, half a DIP wide,
    /// and much fainter on light glass than on dark (with its shadow, 0.7 of what is behind is left
    /// on the light one, measured over a known desktop).
    #[test]
    fn a_menus_dark_line_is_as_even_and_as_strong_as_the_macs() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        for (theme, strong) in [(DockTheme::dark(), 0.80), (DockTheme::light(), 0.17)] {
            for scale in [1.0f32, 2.0] {
                let side = (240.0 * scale) as u32;
                let middle = side / 2;
                let half = 80.0 * scale;
                let menu = MenuMaterial::new(
                    GlassShape::rounded(
                        Vec2::new(middle as f32, middle as f32),
                        Vec2::new(half, half),
                        12.0 * scale,
                        4.0,
                    ),
                    [0.0; 4],
                    [1.0, 1.0, 0.0, 1.0],
                    [0.0; 4],
                    [0.0; 4],
                    [8.0, 0.0],
                    scale,
                    &theme,
                    &MenuPalette::for_dock_theme(&theme),
                )
                .with_text(GlassText::of_theme(&theme), &theme);
                let pixels = (side * side) as usize;
                let out = gpu
                    .render((side, side), &vec![0xFF80_8080; pixels], &vec![0; pixels], menu)
                    .unwrap();
                let half = half as i32;
                for (x, y) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    // How much of the light what lies `out_by` pixels outside lets through.
                    let clear = |out_by: i32| {
                        let reach = |way: i32| match way {
                            -1 => middle as i32 - half - 1 - out_by,
                            1 => middle as i32 + half + out_by,
                            _ => middle as i32,
                        };
                        let at = reach(y) as u32 * side + reach(x) as u32;
                        1.0 - f32::from(unpack(out[at as usize]).3) / 255.0
                    };
                    // The shadow alone would go on as it comes from further out.
                    let line = 1.0 - clear(0) / (2.0 * clear(1) - clear(2));
                    let asked = strong * 0.5 * scale;
                    assert!(
                        (line - asked).abs() < 0.05,
                        "{:?} at {scale}, side {x},{y}: {line}, not {asked}",
                        theme.mode
                    );
                }
            }
        }
    }

    /// A dark menu over backdrops of a macOS 27 capture, seen beside the menu and through it: a
    /// near-black window, a dark widget and a wallpaper. White text still reads over white.
    #[test]
    fn a_dark_menu_is_as_light_as_the_macs() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let theme = DockTheme::dark();
        let side = 240u32;
        let menu = MenuMaterial::new(
            GlassShape::rounded(Vec2::new(120.0, 120.0), Vec2::new(80.0, 80.0), 12.0, 4.0),
            [0.0; 4],
            [1.0, 1.0, 0.0, 1.0],
            [0.0; 4],
            [0.0; 4],
            [8.0, 0.0],
            1.0,
            &theme,
            &MenuPalette::for_dock_theme(&theme),
        )
        .with_text(GlassText::of_theme(&theme), &theme);
        let luma = |r: f32, g: f32, b: f32| 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let seen = |backdrop: u32| {
            let pixels = (side * side) as usize;
            let out = gpu
                .render((side, side), &vec![backdrop; pixels], &vec![0; pixels], menu)
                .unwrap();
            let (r, g, b, _) = unpack(out[(120 * side + 120) as usize]);
            luma(f32::from(r), f32::from(g), f32::from(b))
        };
        for (backdrop, mac) in [
            (0xFF32_302F, luma(76.0, 75.0, 75.0)),
            (0xFF34_1801, luma(95.0, 64.0, 37.0)),
            (0xFF72_5B42, luma(123.0, 98.0, 71.0)),
        ] {
            let ours = seen(backdrop);
            assert!((ours - mac).abs() < 8.0, "{backdrop:#x}: {ours}, not {mac}");
        }
        assert!(seen(0xFFFF_FFFF) < 119.0);
    }

    /// A light menu over grey backdrops, as macOS 27's is over a desktop seen without it and through
    /// it (its Go menu): a little under half of how light what is behind is, on a light of its own.
    #[test]
    fn a_light_menu_is_as_light_as_the_macs() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let theme = DockTheme::light();
        let side = 240u32;
        let menu = MenuMaterial::new(
            GlassShape::rounded(Vec2::new(120.0, 120.0), Vec2::new(80.0, 80.0), 12.0, 4.0),
            [0.0; 4],
            [1.0, 1.0, 0.0, 1.0],
            [0.0; 4],
            [0.0; 4],
            [8.0, 0.0],
            1.0,
            &theme,
            &MenuPalette::for_dock_theme(&theme),
        )
        .with_text(GlassText::of_theme(&theme), &theme);
        let luma = |r: f32, g: f32, b: f32| 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // As light behind as it was there, blurred.
        for grey in [0x30u32, 0x60, 0x90, 0xC0] {
            let pixels = (side * side) as usize;
            let backdrop = 0xFF00_0000 | (grey * 0x01_0101);
            let out = gpu
                .render((side, side), &vec![backdrop; pixels], &vec![0; pixels], menu)
                .unwrap();
            let (r, g, b, _) = unpack(out[(120 * side + 120) as usize]);
            let ours = luma(f32::from(r), f32::from(g), f32::from(b));
            let mac = (0.45 * grey as f32 + 145.0).min(255.0);
            assert!((ours - mac).abs() < 6.0, "{grey:#x}: {ours}, not {mac}");
        }
    }

    #[test]
    fn offscreen_light_menu_shader_avoids_flat_gray_and_renders_glass_optics() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let (w, h) = (264u32, 224u32);
        let pad = 32.0f32;
        let cap_w = w as f32 - pad * 2.0;
        let cap_h = h as f32 - pad * 2.0;
        let body = GlassShape::rounded(
            Vec2::new(w as f32 * 0.5, h as f32 * 0.5),
            Vec2::new(cap_w * 0.5, cap_h * 0.5),
            20.0,
            4.0,
        );
        let light = MenuPalette::for_theme(DockThemeMode::Light);
        let dark = MenuPalette::for_theme(DockThemeMode::Dark);
        let light_theme = DockTheme::light();
        let dark_theme = DockTheme::dark();
        let empty_fg = vec![0u32; (w * h) as usize];

        let light_mat = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [0.0; 4],
            [w as f32 * 0.5, pad + 6.0 + 14.0, cap_w * 0.5 - 6.0, 14.0],
            [14.0, 0.0],
            1.0,
            &light_theme,
            &light,
        );

        // 1. Uniform dark-gray sweep (#00, #20, #40, #60, #FF): no flat #7C-#82 card,
        //    strong monotonic translucency slope, and >= 4.5 WCAG contrast for #0A0C10 text.
        let mut centers = Vec::new();
        for shade in [0x00u8, 0x20, 0x40, 0x60, 0xFF] {
            let bg = 0xFF00_0000 | ((shade as u32) << 16) | ((shade as u32) << 8) | (shade as u32);
            let pixels = gpu
                .render((w, h), &vec![bg; (w * h) as usize], &empty_fg, light_mat)
                .expect("offscreen render");
            let (r, g, b, a) = unpack(pixels[(h as usize / 2) * w as usize + (w as usize / 2)]);
            assert_eq!(a, 255);
            let cr = contrast_ratio((r, g, b), (0x0A, 0x0C, 0x10));
            assert!(
                cr >= 4.5,
                "light menu over #{shade:02X}{shade:02X}{shade:02X} landed at #{r:02X}{g:02X}{b:02X} (CR={cr:.2} < 4.5)"
            );
            centers.push((shade, (r, g, b)));

            // Verify specular rim light peaks cleanly on the outer edge and opposite corners,
            // and never creates a dark inner pillow on uniform backdrops.
            if shade == 0x40 {
                let unpremul_r = |px: u32| -> u8 {
                    let (pr, _, _, pa) = unpack(px);
                    if pa == 0 {
                        0
                    } else {
                        ((pr as u32 * 255) / pa as u32).min(255) as u8
                    }
                };
                let top_rim = (0..4usize)
                    .map(|k| unpremul_r(pixels[(pad as usize + k) * w as usize + (w as usize / 2)]))
                    .max()
                    .unwrap();
                let top_left_corner = (0..8usize)
                    .map(|k| {
                        unpremul_r(pixels[(pad as usize + k) * w as usize + (pad as usize + k)])
                    })
                    .max()
                    .unwrap();
                let bottom_right_corner = (0..8usize)
                    .map(|k| {
                        let y = h as usize - 1 - pad as usize - k;
                        let x = w as usize - 1 - pad as usize - k;
                        unpremul_r(pixels[y * w as usize + x])
                    })
                    .max()
                    .unwrap();
                let inner_bevel =
                    unpack(pixels[(pad as usize + 12) * w as usize + (w as usize / 2)]);
                // Light from above catches the edge there. How much it
                // can gleam is what is left up to white, which is little on a menu so light.
                let part_of = |from: u8, part: f32| (f32::from(255 - from) * part) as u8;
                assert!(
                    top_rim > r + part_of(r, 0.25),
                    "outer rim ({top_rim}) should gleam brighter than interior ({r})"
                );
                // It dies away around the corners toward the sides, where it is faint; at the foot it
                // is brighter than at the top (macOS 27's light menus).
                let foot_rim = (0..4usize)
                    .map(|k| {
                        let y = h as usize - 1 - pad as usize - k;
                        unpremul_r(pixels[y * w as usize + (w as usize / 2)])
                    })
                    .max()
                    .unwrap();
                assert!(
                    top_left_corner > r && top_left_corner <= top_rim,
                    "top-left corner ({top_left_corner}) between the interior ({r}) and the top ({top_rim})"
                );
                assert!(
                    bottom_right_corner > r && bottom_right_corner <= foot_rim,
                    "bottom-right corner ({bottom_right_corner}) between the interior ({r}) and the foot ({foot_rim})"
                );
                assert!(
                    inner_bevel.0 >= r,
                    "bevel ({}) must never darken below interior ({r}) (no dark inner pillow)",
                    inner_bevel.0
                );

                // A faint shadow below it, as macOS 27's (a seventh of what is behind is taken 2..4
                // DIPs below it, measured), feathering out to exactly nothing at the window's border.
                let under_shadow =
                    unpack(pixels[(h as usize - pad as usize + 4) * w as usize + (w as usize / 2)]);
                let far_shadow = unpack(
                    pixels[(h as usize - pad as usize + 14) * w as usize + (w as usize / 2)],
                );
                let border_px = unpack(pixels[(h as usize - 1) * w as usize + (w as usize / 2)]);
                assert!(
                    (25..=50).contains(&under_shadow.3),
                    "shadow under menu should be faint, yet there (alpha={})",
                    under_shadow.3
                );
                assert!(
                    far_shadow.3 > 4 && far_shadow.3 < under_shadow.3,
                    "shadow should feather softly outward (near={}, far={})",
                    under_shadow.3,
                    far_shadow.3
                );
                assert_eq!(
                    border_px.3, 0,
                    "shadow must reach exact 0 before window edge"
                );
            }
        }
        let c20 = centers[1].1;
        let c40 = centers[2].1;
        let c60 = centers[3].1;
        assert!(
            c20.0 >= 0x90,
            "#202020 must lift cleanly above muddy #7C-#82 cement gray (got #{:02X}{:02X}{:02X})",
            c20.0,
            c20.1,
            c20.2
        );
        // Light enough for black labels over dark content, and still glass: it follows what is
        // behind it, as macOS 27's (0.45 of how light that is, on 145 of its own: #9F over #20).
        assert!(
            (0x9A..=0xA6).contains(&c20.0) && c60.0 >= c20.0 + 4 && c40.0 > c20.0 + 1,
            "light glass must stay light and still follow #20->#40->#60 (got #20->{:02X}, #40->{:02X}, #60->{:02X})",
            c20.0,
            c40.0,
            c60.0
        );

        // 2. Vibrancy preservation over rich dark blue #1A4A8A.
        let blue_bg = vec![0xFF_1A4A8A; (w * h) as usize];
        let blue_px = gpu
            .render((w, h), &blue_bg, &empty_fg, light_mat)
            .expect("blue render");
        let (br, _, bb, _) = unpack(blue_px[(h as usize / 2) * w as usize + (w as usize / 2)]);
        assert!(
            bb > br + 45,
            "rich blue backdrop should keep vivid tint through light glass (got #{br:02X}..{bb:02X})"
        );

        // 3. Refraction lens + RGB chromatic dispersion along high-contrast edge crossing the lip.
        let mut split_bg = vec![0xFF_181818; (w * h) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                // Sharp dark-to-bright boundary where the inward-refracted lip taps straddle the edge
                // (a menu's lens looks this far in at its rim with the default settings).
                if x >= pad as usize + 19 {
                    split_bg[y * w as usize + x] = 0xFF_F5F5F5;
                }
            }
        }
        let split_px = gpu
            .render((w, h), &split_bg, &empty_fg, light_mat)
            .expect("dispersion render");
        let mut max_rb_split = 0u8;
        let mid_y = h as usize / 2;
        for dx in 1..8usize {
            let (pr, _, pb, _) = unpack(split_px[mid_y * w as usize + pad as usize + dx]);
            max_rb_split = max_rb_split.max(pr.abs_diff(pb));
        }
        assert!(
            max_rb_split >= 6,
            "outer squircle lip should exhibit visible subtle RGB dispersion (max |R-B|={max_rb_split})"
        );

        // 4. Concentric vibrant macOS blue hover highlight + white glyph inversion.
        let hover_mat = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [0.0; 4],
            [w as f32 * 0.5, pad + 6.0 + 14.0, cap_w * 0.5 - 6.0, 14.0],
            [14.0, 1.0],
            1.0,
            &light_theme,
            &light,
        );
        let mut fg = vec![0u32; (w * h) as usize];
        let glyph_y = pad as usize + 20;
        let glyph_x = w as usize / 2;
        // Foreground text color is smoothly crossfaded per-row by `glass_menu::row_hover_blend`.
        fg[glyph_y * w as usize + glyph_x] = 0xFF_FFFFFF;
        let hover_px = gpu
            .render((w, h), &vec![0xFF_303030; (w * h) as usize], &fg, hover_mat)
            .expect("hover render");
        let (hr, hg, hb, _) = unpack(hover_px[glyph_y * w as usize + glyph_x + 12]);
        assert!(
            hb > 190 && hb > hr + 140 && hg > 90,
            "hovered row should show vibrant macOS blue (got #{hr:02X}{hg:02X}{hb:02X})"
        );
        let (tr, tg, tb, _) = unpack(hover_px[glyph_y * w as usize + glyph_x]);
        assert!(
            tr > 245 && tg > 245 && tb > 245,
            "hovered glyph should composite cleanly in crisp white (got #{tr:02X}{tg:02X}{tb:02X})"
        );

        // 5. Dark mode keeps white text readable over pure white backdrop.
        let dark_mat = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [0.0; 4],
            [0.0; 4],
            [14.0, 0.0],
            1.0,
            &dark_theme,
            &dark,
        );
        let dark_px = gpu
            .render(
                (w, h),
                &vec![0xFF_FFFFFF; (w * h) as usize],
                &empty_fg,
                dark_mat,
            )
            .expect("dark render");
        let (dr, dg, db, _) = unpack(dark_px[(h as usize / 2) * w as usize + (w as usize / 2)]);
        assert!(
            contrast_ratio((dr, dg, db), (255, 255, 255)) >= 4.5,
            "dark menu over white should keep white text readable (got #{dr:02X}{dg:02X}{db:02X})"
        );

        if let Ok(dir) = std::env::var("MAKO_DUMP_MENU_PREVIEW") {
            let out_dir = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(out_dir);
            let color_bg: Vec<u32> = (0..h as usize)
                .flat_map(|y| {
                    (0..w as usize).map(move |x| {
                        let fx = x as f32 / w as f32;
                        let fy = y as f32 / h as f32;
                        let r = (24.0 + 165.0 * fx * (1.0 - 0.4 * fy)) as u32;
                        let g = (48.0 + 120.0 * fy) as u32;
                        let b = (110.0 + 125.0 * (1.0 - fx)) as u32;
                        let stripe = ((x as i32 - y as i32).abs() < 8) || (y % 44 < 4);
                        if stripe {
                            0xFF_EAEFF6
                        } else {
                            0xFF00_0000 | (r << 16) | (g << 8) | b
                        }
                    })
                })
                .collect();
            let scenes = [
                vec![0xFF_202020; (w * h) as usize],
                vec![0xFF_404040; (w * h) as usize],
                vec![0xFF_606060; (w * h) as usize],
                split_bg,
                color_bg,
            ];
            let strip_w = w * scenes.len() as u32;
            let mut strip = vec![0xFF_000000u32; (strip_w * h) as usize];
            for (idx, bg) in scenes.iter().enumerate() {
                let rendered = gpu
                    .render((w, h), bg, &empty_fg, hover_mat)
                    .expect("preview");
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let (br, bgc, bb, _) = unpack(bg[y * w as usize + x]);
                        let (fr, fg_c, fb, fa) = unpack(rendered[y * w as usize + x]);
                        let inv = 255 - fa as u32;
                        let cr = (fr as u32 + (br as u32 * inv + 127) / 255).min(255);
                        let cg = (fg_c as u32 + (bgc as u32 * inv + 127) / 255).min(255);
                        let cb = (fb as u32 + (bb as u32 * inv + 127) / 255).min(255);
                        strip[y * strip_w as usize + idx * w as usize + x] =
                            0xFF00_0000 | (cr << 16) | (cg << 8) | cb;
                    }
                }
            }
            write_bmp(&out_dir.join("menu_preview.bmp"), strip_w, h, &strip);
        }
    }

    #[test]
    fn offscreen_unified_liquid_morph_open_and_close_across_backdrops() {
        use super::super::{
            CloseMorphInput, LiquidMorphInput, compute_close_morph_frame,
            compute_liquid_morph_frame,
        };
        use tidal_glass::math::{Spring1D, SpringParams};

        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let scale = 1.0f32;
        let cap_w = 200.0f32;
        let cap_h = 180.0f32;
        let shadow_pad = 32.0f32;
        let gap_above_pill = 14.0f32;
        let w = (cap_w + shadow_pad * 2.0) as u32;
        let h = (cap_h + shadow_pad * 2.0) as u32;
        let base_bottom = shadow_pad + cap_h;
        let dock_lip_y = base_bottom + gap_above_pill;
        let final_cx = shadow_pad + cap_w * 0.5;
        let corner_radius = 20.0f32;

        const MORPH_LIFT_PARAMS: SpringParams = SpringParams {
            stiffness: 420.0,
            damping: 36.0,
        };
        const MORPH_H_PARAMS: SpringParams = SpringParams {
            stiffness: 460.0,
            damping: 38.0,
        };
        const MORPH_W_PARAMS: SpringParams = SpringParams {
            stiffness: 355.0,
            damping: 33.5,
        };

        let mut morph_lift = Spring1D::new(0.0);
        morph_lift.velocity = 3.0;
        morph_lift.set_target(1.0);
        let mut morph_w = Spring1D::new(38.0 * scale);
        morph_w.velocity = 220.0 * scale;
        morph_w.set_target(cap_w);
        let mut morph_h = Spring1D::new(34.0 * scale);
        morph_h.velocity = 380.0 * scale;
        morph_h.set_target(cap_h);

        let dt = 1.0 / 120.0;
        let open_steps: [usize; 7] = [2, 5, 8, 12, 16, 22, 36];
        let mut open_frames = Vec::new();
        let mut all_open_frames = Vec::with_capacity(36);
        let mut elapsed = 0.0f32;

        for step in 1..=36usize {
            elapsed += dt;
            let settled = step == 36;
            if !settled {
                morph_lift.step(dt, MORPH_LIFT_PARAMS);
                morph_h.step(dt, MORPH_H_PARAMS);
                morph_w.step(dt, MORPH_W_PARAMS);
            }
            let f = compute_liquid_morph_frame(LiquidMorphInput {
                settled,
                elapsed,
                lift: if settled { 1.0 } else { morph_lift.value },
                morph_w: if settled { cap_w } else { morph_w.value },
                morph_h: if settled { cap_h } else { morph_h.value },
                final_cx,
                base_bottom,
                capsule_w: cap_w,
                capsule_h: cap_h,
                corner_radius,
                dock_origin_x: final_cx,
                dock_lip_y,
                scale,
            });
            if open_steps.contains(&step) {
                open_frames.push(compute_liquid_morph_frame(LiquidMorphInput {
                    settled,
                    elapsed,
                    lift: if settled { 1.0 } else { morph_lift.value },
                    morph_w: if settled { cap_w } else { morph_w.value },
                    morph_h: if settled { cap_h } else { morph_h.value },
                    final_cx,
                    base_bottom,
                    capsule_w: cap_w,
                    capsule_h: cap_h,
                    corner_radius,
                    dock_origin_x: final_cx,
                    dock_lip_y,
                    scale,
                }));
            }
            all_open_frames.push(f);
        }

        let close_ts: [f32; 6] = [0.0, 0.20, 0.40, 0.60, 0.80, 0.94];
        let close_frames: Vec<_> = close_ts
            .iter()
            .map(|&ct| {
                compute_close_morph_frame(CloseMorphInput {
                    close_t: ct,
                    start_w: cap_w,
                    start_h: cap_h,
                    start_cx: final_cx,
                    start_bottom: base_bottom,
                    start_radius: corner_radius,
                    scale,
                })
            })
            .collect();

        // Objective checks: smooth monotonic opening (zero mid-flight stall), restrained meniscus,
        // clean pinch-off, and discreet close with ZERO meniscus or bead returning to Dock.
        assert!(open_frames[0].meniscus[2] > 12.0 && open_frames[0].meniscus[2] <= 17.0);
        assert!(open_frames[3].meniscus[3] < 1.0 && open_frames[3].bead[2] > 1.5);
        assert_eq!(open_frames[6].meniscus, [0.0; 4]);
        assert_eq!(open_frames[6].bead, [0.0; 4]);
        for cf in &close_frames {
            assert_eq!(
                cf.meniscus, [0.0; 4],
                "close must never recreate Dock meniscus"
            );
            assert_eq!(
                cf.bead, [0.0; 4],
                "close must never spawn Dock droplet/pearl"
            );
        }
        // Verify smooth C-infinity acceleration (width increases monotonically until gentle settle).
        for win in all_open_frames[..16].windows(2) {
            assert!(
                win[1].body.half_size.x >= win[0].body.half_size.x,
                "width should grow monotonically during opening (no mid-flight deceleration stall)"
            );
        }

        let light = MenuPalette::for_theme(DockThemeMode::Light);
        let empty_fg = vec![0u32; (w * h) as usize];

        let make_bg = |kind: usize| -> Vec<u32> {
            (0..h as usize)
                .flat_map(|y| {
                    (0..w as usize).map(move |x| {
                        let fx = x as f32 / w as f32;
                        let fy = y as f32 / h as f32;
                        let (mut r, mut g, mut b) = match kind {
                            // 0: Uniform dark #282828 (hardest color-cohesion stress test!)
                            0 => (40u32, 40u32, 42u32),
                            // 1: Rich blue-magenta gradient wallpaper
                            1 => (
                                (24.0 + 125.0 * fx) as u32,
                                (38.0 + 88.0 * fy) as u32,
                                (84.0 + 135.0 * (1.0 - fx * 0.6)) as u32,
                            ),
                            // 2: Bright light desktop #E4E9F0 with diagonal accent line
                            _ => {
                                if (x as i32 - y as i32).abs() < 6 {
                                    (72, 130, 210)
                                } else {
                                    (228, 233, 240)
                                }
                            }
                        };
                        if (y as f32) >= dock_lip_y {
                            let dy = y as f32 - dock_lip_y;
                            let lift = if dy < 1.5 { 110 } else { 22 };
                            r = (r + lift).min(255);
                            g = (g + lift).min(255);
                            b = (b + lift + 8).min(255);
                        }
                        0xFF00_0000 | (r << 16) | (g << 8) | b
                    })
                })
                .collect()
        };

        let bgs = [make_bg(0), make_bg(1), make_bg(2)];

        let render_grid = |frames: &[super::super::LiquidMorphFrame]| -> (u32, u32, Vec<u32>) {
            let gw = w * frames.len() as u32;
            let gh = h * bgs.len() as u32;
            let mut grid = vec![0xFF_000000u32; (gw * gh) as usize];
            for (row, bg) in bgs.iter().enumerate() {
                for (col, frame) in frames.iter().enumerate() {
                    let mat = MenuMaterial::new(
                        frame.body,
                        frame.meniscus,
                        frame.morph_fx,
                        frame.bead,
                        [0.0; 4],
                        [14.0, 0.0],
                        scale,
                        &DockTheme::light(),
                        &light,
                    );
                    let rendered = gpu.render((w, h), bg, &empty_fg, mat).expect("morph frame");
                    // Regression guard: when the Dock capillary shelf participates in the SDF,
                    // pixels below `dock_lip_y + 3` must NEVER leak a rectangular glass band over the Dock.
                    if frame.meniscus[2] > 0.15 {
                        let check_y = (dock_lip_y as usize + 5).min(h as usize - 1);
                        let (_, _, _, below_a) =
                            unpack(rendered[check_y * w as usize + (w as usize / 2)]);
                        assert_eq!(
                            below_a, 0,
                            "no glass band may ever leak below dock_lip_y (col={col}, alpha={below_a})"
                        );
                    }
                    for y in 0..h as usize {
                        for x in 0..w as usize {
                            let (br, bgc, bb, _) = unpack(bg[y * w as usize + x]);
                            let (fr, fg_c, fb, fa) = unpack(rendered[y * w as usize + x]);
                            let inv = 255 - fa as u32;
                            let cr = (fr as u32 + (br as u32 * inv + 127) / 255).min(255);
                            let cg = (fg_c as u32 + (bgc as u32 * inv + 127) / 255).min(255);
                            let cb = (fb as u32 + (bb as u32 * inv + 127) / 255).min(255);
                            grid[(row * h as usize + y) * gw as usize + col * w as usize + x] =
                                0xFF00_0000 | (cr << 16) | (cg << 8) | cb;
                        }
                    }
                }
            }
            (gw, gh, grid)
        };

        let (ow, oh, open_grid) = render_grid(&open_frames);
        let (cw, ch, close_grid) = render_grid(&close_frames);

        if let Ok(dir) = std::env::var("MAKO_DUMP_DROPLET_STRIP") {
            let out_dir = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(out_dir);
            write_bmp(&out_dir.join("unified_open_grid.bmp"), ow, oh, &open_grid);
            write_bmp(&out_dir.join("unified_close_grid.bmp"), cw, ch, &close_grid);
        }
    }

    /// Renders a settled menu over a desktop-like backdrop (wallpaper, a dark editor and a white
    /// document) in every material, to compare them by eye:
    /// `MAKO_MENU_SNAPSHOT_DIR=<dir> cargo test -p platform-windows menu_material_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn menu_material_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_MENU_SNAPSHOT_DIR").map(std::path::PathBuf::from)
        else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let (w, h) = (560u32, 320u32);
        let backdrop: Vec<u32> = (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let line = y % 18 >= 6 && y % 18 < 12 && (x * 7 + y * 3) % 97 < 70;
                    let (r, g, b) = if y < 44 {
                        let t = x as f32 / w as f32;
                        (
                            (120.0 + 120.0 * t) as u32,
                            (80.0 + 40.0 * t) as u32,
                            (210.0 - 150.0 * t) as u32,
                        )
                    } else if x < w / 2 {
                        if line && (x / 40) % 3 == 0 {
                            (86, 156, 214)
                        } else if line {
                            (206, 210, 218)
                        } else {
                            (30, 31, 34)
                        }
                    } else if line {
                        (32, 32, 32)
                    } else {
                        (255, 255, 255)
                    };
                    0xFF00_0000 | (r << 16) | (g << 8) | b
                })
            })
            .collect();
        let foreground = vec![0; backdrop.len()];
        let body = GlassShape::rounded(Vec2::new(280.0, 172.0), Vec2::new(150.0, 118.0), 12.0, 4.0);
        // A glass set far from the defaults in Settings, which every surface has to follow.
        let strong = shell_core::GlassProfile {
            tint_level: Some(0.18),
            refraction_strength: 1.6,
            saturation_boost: 1.0,
            rim_light_intensity: 1.59,
            bevel_width: 8.0,
            ..shell_core::GlassProfile::default()
        };
        let strong = DockTheme::light().with_appearance(
            Appearance {
                glass: strong,
                ..Appearance::default()
            },
            false,
        );
        for (theme_name, theme) in [
            ("light", DockTheme::light()),
            ("dark", DockTheme::dark()),
            ("strong", strong),
        ] {
            let palette = MenuPalette::for_dock_theme(&theme);
            for (material_name, standard) in [("standard", 1.0), ("dock", 0.0), ("pill", 0.0)] {
                let material = MenuMaterial::new(
                    body,
                    [0.0; 4],
                    [1.0, 1.0, 0.0, standard],
                    [0.0; 4],
                    [280.0, 120.0, 140.0, 12.0],
                    [8.0, 0.0],
                    1.0,
                    &theme,
                    &palette,
                );
                // `pill`: the Dock itself, to compare the menus with.
                let material = if material_name == "pill" {
                    material.with_dock_pill(&theme, 1.0)
                } else {
                    material
                };
                let out = gpu
                    .render((w, h), &backdrop, &foreground, material)
                    .unwrap();
                let rgb: Vec<u8> = out
                    .iter()
                    .zip(&backdrop)
                    .flat_map(|(&px, &bg)| {
                        let a = (px >> 24) as f32 / 255.0;
                        [16u32, 8, 0].map(|shift| {
                            let fg = ((px >> shift) & 0xFF) as f32;
                            let under = ((bg >> shift) & 0xFF) as f32;
                            (fg + under * (1.0 - a)).round().clamp(0.0, 255.0) as u8
                        })
                    })
                    .collect();
                std::fs::write(
                    dir.join(format!("menu-{material_name}-{theme_name}.png")),
                    crate::test_png::encode_png(w, h, &rgb),
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn dirty_rect_to_d3d_box_clamps_and_rejects_empty_regions() {
        assert!(dirty_rect_to_d3d_box(ScreenRect::new(10, 10, 0, 20), (300, 400)).is_none());
        assert!(dirty_rect_to_d3d_box(ScreenRect::new(350, 10, 20, 20), (300, 400)).is_none());
        assert!(dirty_rect_to_d3d_box(ScreenRect::new(-50, -50, 20, 20), (300, 400)).is_none());

        let b = dirty_rect_to_d3d_box(ScreenRect::new(-10, 25, 100, 500), (300, 400)).unwrap();
        assert_eq!(
            (b.left, b.top, b.right, b.bottom, b.front, b.back),
            (0, 25, 90, 400, 0, 1)
        );
    }

    #[test]
    fn menu_body_corners_use_continuous_squircle_curve() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let (w, h) = (260u32, 220u32);
        let backdrop = vec![0xFF_263445; (w * h) as usize];
        let foreground = vec![0u32; (w * h) as usize];
        let radius = 20.0_f32;
        let body = GlassShape::rounded(Vec2::new(130.0, 110.0), Vec2::new(90.0, 70.0), radius, 4.0);
        let theme = DockTheme::from_mode(DockThemeMode::Dark);
        let palette = MenuPalette::for_dock_theme(&theme);
        let material = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 1.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 2],
            1.0,
            &theme,
            &palette,
        );
        let out = gpu
            .render((w, h), &backdrop, &foreground, material)
            .expect("rendered glass menu");
        // Point just outside a circular r=20 corner at 45° lies inside the continuous squircle.
        let circ_inset = radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        let x = (130.0 - 90.0 + circ_inset - 0.6).floor() as usize;
        let y = (110.0 - 70.0 + circ_inset - 0.6).floor() as usize;
        let alpha = out[y * w as usize + x] >> 24;
        assert!(
            alpha > 200,
            "expected continuous squircle menu corner coverage at ({x}, {y}), got alpha={alpha}"
        );
    }
}
