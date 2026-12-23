use super::*;

// ---------------------------------------------------------------------------
// Reusable Panel Drawing Primitives (engine text + SDF rounded cards/switches/sliders)
// ---------------------------------------------------------------------------

/// The panels' type sizes; glyphs come from the thread's shared text engine (`ui_text`).
pub(super) struct PanelFonts {
    pub(super) scale: f32,
}

impl PanelFonts {
    pub(super) fn new(scale: f32) -> Self {
        Self { scale }
    }

    pub(super) fn style(&self, role: FontRole) -> TextStyle {
        use mako_ui::tokens::Typography;
        let (semibold, dip) = match role {
            FontRole::Regular => (false, Typography::BODY),
            FontRole::Semibold => (true, Typography::BODY),
            FontRole::Title => (true, 15.0),
            FontRole::Small => (false, Typography::FOOTNOTE),
            FontRole::LargeNum => (true, 22.0),
        };
        TextStyle::new(semibold, dip, self.scale)
    }
}

#[derive(Clone, Copy)]
pub(super) enum FontRole {
    Regular,
    Semibold,
    Title,
    Small,
    LargeNum,
}

#[derive(Clone, Copy)]
pub(super) enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct UiRect {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl UiRect {
    pub(super) const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub(super) fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
    pub(super) fn cx(&self) -> f32 {
        self.x + self.w * 0.5
    }
    pub(super) fn cy(&self) -> f32 {
        self.y + self.h * 0.5
    }
    pub(super) fn right(&self) -> f32 {
        self.x + self.w
    }
    pub(super) fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub(super) fn inflate(&self, pad: f32) -> Self {
        Self::new(
            self.x - pad,
            self.y - pad,
            self.w + pad * 2.0,
            self.h + pad * 2.0,
        )
    }
    pub(super) fn union(&self, other: Self) -> Self {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }
    pub(super) fn intersects_clip(&self, ox: f32, oy: f32, clip: [f32; 4]) -> bool {
        ox + self.x < clip[2]
            && ox + self.right() > clip[0]
            && oy + self.y < clip[3]
            && oy + self.bottom() > clip[1]
    }
}

/// Which part of a panel's CPU-drawn foreground pixels changed during a frame step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ContentDirty {
    /// Pure GPU animation (e.g. `GlassTile` lift/scale or droplet morph while `ink == 0`):
    /// skip `draw_content()` and `UpdateSubresource` completely.
    None,
    /// Only content inside this card-local rectangle changed: clear, clip, redraw and upload
    /// only this sub-rectangle (`D3D11_BOX`).
    Rect(UiRect),
    /// Full panel content changed.
    All,
}

impl ContentDirty {
    pub(super) fn is_dirty(self) -> bool {
        !matches!(self, Self::None)
    }

    pub(super) fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::All, _) | (_, Self::All) => Self::All,
            (Self::None, x) | (x, Self::None) => x,
            (Self::Rect(a), Self::Rect(b)) => Self::Rect(a.union(b)),
        }
    }
}

/// Pre-scaled, corner-rounded album cover cached per `(bitmap, size, radius)` so 120 Hz redraws
/// never re-run area averaging + `sd_rounded_box` on a 160x160 cover every frame.
pub(super) struct CachedCoverArt {
    pub(super) key: (u32, u32, usize, u32, u32, u32),
    pub(super) w: usize,
    pub(super) h: usize,
    pub(super) pixels: Vec<u32>,
}

/// Downscales `bitmap` (area-averaged) into `dw x dh` premultiplied BGRA with rounded corners.
pub(super) fn prebake_rounded_bitmap(bitmap: &IconBitmap, dw: usize, dh: usize, radius: f32) -> Vec<u32> {
    let (bw, bh) = (bitmap.width as usize, bitmap.height as usize);
    let mut out_buf = vec![0u32; dw * dh];
    if bw == 0 || bh == 0 || dw == 0 || dh == 0 || bitmap.bgra_premul.len() < bw * bh {
        return out_buf;
    }
    let hw = dw as f32 * 0.5;
    let hh = dh as f32 * 0.5;
    for dy in 0..dh {
        let sy0 = dy * bh / dh;
        let sy1 = ((dy + 1) * bh / dh).max(sy0 + 1).min(bh);
        let ry = dy as f32 + 0.5 - hh;
        let row_off = dy * dw;
        for dx in 0..dw {
            let d = sd_rounded_box(dx as f32 + 0.5 - hw, ry, hw, hh, radius);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let sx0 = dx * bw / dw;
            let sx1 = ((dx + 1) * bw / dw).max(sx0 + 1).min(bw);
            let mut sum = [0u32; 4];
            for sy in sy0..sy1 {
                for &p in &bitmap.bgra_premul[sy * bw + sx0..sy * bw + sx1] {
                    sum[0] += p & 0xFF;
                    sum[1] += (p >> 8) & 0xFF;
                    sum[2] += (p >> 16) & 0xFF;
                    sum[3] += (p >> 24) & 0xFF;
                }
            }
            let inv_n = cov / ((sy1 - sy0) * (sx1 - sx0)) as f32;
            let b = (sum[0] as f32 * inv_n).round().clamp(0.0, 255.0) as u32;
            let g = (sum[1] as f32 * inv_n).round().clamp(0.0, 255.0) as u32;
            let r = (sum[2] as f32 * inv_n).round().clamp(0.0, 255.0) as u32;
            let a = (sum[3] as f32 * inv_n).round().clamp(0.0, 255.0) as u32;
            out_buf[row_off + dx] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    out_buf
}

pub(super) struct PanelCanvas<'a> {
    pub(super) buf: &'a mut [u32],
    pub(super) w: usize,
    pub(super) h: usize,
    pub(super) ox: f32,
    pub(super) oy: f32,
    pub(super) scale: f32,
    pub(super) dark: bool,
    pub(super) fonts: &'a mut PanelFonts,
    /// The accent colour from the user's settings (the menus' selection colour).
    pub(super) accent: (u8, u8, u8),
    /// How opaque everything drawn now is (`0..=1`): a module's content appearing with its glass.
    pub(super) ink: f32,
    /// Nothing is drawn outside these buffer pixels (left, top, right, bottom) when set: content
    /// inside glass still growing, or sliding out of its box.
    pub(super) clip: Option<[f32; 4]>,
    /// Every box this drawing asked about the pointer being over (`over`): what it shows of the
    /// pointer is how the pointer stands to these, and nothing else.
    pub(super) hot: Vec<UiRect>,
}

impl<'a> PanelCanvas<'a> {
    /// Whether the pointer `pt` is over `r`. A drawing asks here, not of the point itself, so
    /// that the panel knows which moves of the pointer change nothing it drew.
    pub(super) fn over(&mut self, pt: Option<(f32, f32)>, r: UiRect) -> bool {
        self.hot.push(r);
        pt.is_some_and(|(x, y)| r.contains(x, y))
    }

    /// One pixel of ink at `cov` coverage, `alpha` opaque times the canvas's `ink`.
    pub(super) fn plot(&mut self, px: i32, py: i32, cov: f32, rgb: (u8, u8, u8), alpha: f32) {
        if let Some([x0, y0, x1, y1]) = self.clip {
            let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
            if x < x0 || x >= x1 || y < y0 || y >= y1 {
                return;
            }
        }
        plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, alpha * self.ink);
    }

    /// Runs `draw` with nothing drawn outside `r` (in the canvas's coordinates, at its origin
    /// now), within any clip already set.
    pub(super) fn clipped(&mut self, r: UiRect, draw: impl FnOnce(&mut Self)) {
        let outer = self.clip;
        let mut clip = [
            self.ox + r.x,
            self.oy + r.y,
            self.ox + r.right(),
            self.oy + r.bottom(),
        ];
        if let Some([x0, y0, x1, y1]) = outer {
            clip = [
                clip[0].max(x0),
                clip[1].max(y0),
                clip[2].min(x1),
                clip[3].min(y1),
            ];
        }
        self.clip = Some(clip);
        draw(self);
        self.clip = outer;
    }

    pub(super) fn tokens(&self) -> ThemeTokens {
        let (r, g, b) = self.accent;
        let accent = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
        ThemeTokens::new(self.dark).with_accent(accent)
    }

    pub(super) fn text_rgb(&self) -> (u8, u8, u8) {
        xrgb_to_rgb(self.tokens().primary)
    }

    /// The quieter text: the theme's grey, brought half way to its text, or it is lost on glass
    /// that shows what is behind it.
    pub(super) fn muted_rgb(&self) -> (u8, u8, u8) {
        mix_rgb(xrgb_to_rgb(self.tokens().muted), self.text_rgb(), 0.5)
    }

    pub(super) fn card_rgb(&self) -> (u8, u8, u8) {
        (255, 255, 255)
    }

    pub(super) fn card_alpha(&self) -> f32 {
        if self.dark { 0.085 } else { 0.42 }
    }

    pub(super) fn hover_alpha(&self) -> f32 {
        if self.dark { 0.14 } else { 0.10 }
    }

    pub(super) fn hover_rgb(&self) -> (u8, u8, u8) {
        if self.dark {
            (255, 255, 255)
        } else {
            (16, 22, 34)
        }
    }

    pub(super) fn accent_rgb(&self) -> (u8, u8, u8) {
        xrgb_to_rgb(self.tokens().blue)
    }

    pub(super) fn destructive_rgb(&self) -> (u8, u8, u8) {
        xrgb_to_rgb(self.tokens().destructive)
    }

    /// Clamps an inclusive pixel bounding box `(min_x..=max_x, min_y..=max_y)` to the buffer
    /// and to `self.clip` (matching `plot`'s exact pixel-center `px + 0.5` semantics).
    #[inline]
    pub(super) fn clip_bounds(&self, min_x: i32, max_x: i32, min_y: i32, max_y: i32) -> (i32, i32, i32, i32) {
        let mut x0 = min_x.max(0);
        let mut x1 = max_x.min(self.w as i32 - 1);
        let mut y0 = min_y.max(0);
        let mut y1 = max_y.min(self.h as i32 - 1);
        if let Some([cx0, cy0, cx1, cy1]) = self.clip {
            x0 = x0.max((cx0 - 0.5).ceil() as i32);
            x1 = x1.min((cx1 - 0.5).ceil() as i32 - 1);
            y0 = y0.max((cy0 - 0.5).ceil() as i32);
            y1 = y1.min((cy1 - 0.5).ceil() as i32 - 1);
        }
        (x0, x1, y0, y1)
    }

    pub(super) fn fill_rounded_rect(&mut self, r: UiRect, radius: f32, rgb: (u8, u8, u8), alpha: f32) {
        let cx = self.ox + r.cx();
        let cy = self.oy + r.cy();
        let hw = r.w * 0.5;
        let hh = r.h * 0.5;
        let rad = radius.min(hw).min(hh);
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (cx - hw).floor() as i32 - 1,
            (cx + hw).ceil() as i32 + 1,
            (cy - hh).floor() as i32 - 1,
            (cy + hh).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let eff_alpha = alpha * self.ink;
        let solid_a = (eff_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        if solid_a == 0 {
            return;
        }
        let solid_px = premul_argb(rgb.0, rgb.1, rgb.2, solid_a);
        let span =
            tidal_glass::math::continuous_corner_span(tidal_glass::math::Vec2::new(hw, hh), rad);
        let inner_x = (hw - span).max(0.0);
        let inner_y = (hh - span).max(0.0);
        let full_x = (hw - 0.5).max(0.0);
        let full_y = (hh - 0.5).max(0.0);
        for py in min_y..=max_y {
            let dy = (py as f32 + 0.5 - cy).abs();
            let row_off = py as usize * self.w;
            let in_flat_y = dy <= inner_y;
            let in_full_y = dy <= full_y;
            for px in min_x..=max_x {
                let dx = (px as f32 + 0.5 - cx).abs();
                if (in_flat_y && dx <= full_x) || (in_full_y && dx <= inner_x) {
                    blend_over(&mut self.buf[row_off + px as usize], solid_px);
                    continue;
                }
                let d = sd_rounded_box(dx, dy, hw, hh, rad);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, eff_alpha);
                }
            }
        }
    }

    pub(super) fn stroke_rounded_rect(
        &mut self,
        r: UiRect,
        radius: f32,
        thickness: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let cx = self.ox + r.cx();
        let cy = self.oy + r.cy();
        let hw = r.w * 0.5;
        let hh = r.h * 0.5;
        let rad = radius.min(hw).min(hh);
        let min_x = ((cx - hw - thickness).floor() as i32 - 1).max(0);
        let max_x = ((cx + hw + thickness).ceil() as i32 + 1).min(self.w as i32 - 1);
        let min_y = ((cy - hh - thickness).floor() as i32 - 1).max(0);
        let max_y = ((cy + hh + thickness).ceil() as i32 + 1).min(self.h as i32 - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let d = sd_rounded_box(px as f32 + 0.5 - cx, py as f32 + 0.5 - cy, hw, hh, rad)
                    .abs()
                    - thickness * 0.5;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.004 {
                    self.plot(px, py, cov, rgb, alpha);
                }
            }
        }
    }

    pub(super) fn draw_card(&mut self, r: UiRect, radius: f32, hovered: bool) {
        let mut a = self.card_alpha();
        if hovered {
            a = (a + 0.08).min(0.62);
        }
        self.fill_rounded_rect(r, radius, self.card_rgb(), a);
        let border_a = if self.dark { 0.14 } else { 0.22 };
        let border_rgb = if self.dark {
            (255, 255, 255)
        } else {
            (140, 152, 174)
        };
        self.stroke_rounded_rect(r, radius, 1.0 * self.scale, border_rgb, border_a);
    }

    pub(super) fn ui_canvas(&mut self) -> mako_ui::Canvas<'_> {
        let mut canvas = mako_ui::Canvas::new(self.buf, self.w, self.h);
        if let Some([x0, y0, x1, y1]) = self.clip {
            canvas.clip = mako_ui::canvas::ClipRect {
                x0: x0.floor() as i32,
                y0: y0.floor() as i32,
                x1: x1.ceil() as i32,
                y1: y1.ceil() as i32,
            }
            .intersect(mako_ui::canvas::ClipRect::from_size(self.w, self.h));
        }
        canvas
    }

    /// Standard macOS outer accent focus ring around an interactive button or row.
    pub(super) fn draw_focus_ring(&mut self, r: UiRect, radius: f32) {
        let s = self.scale;
        let tokens = self.tokens();
        let rect = mako_ui::RectF::new(self.ox + r.x, self.oy + r.y, r.w, r.h);
        let color = mako_ui::color::with_alpha(tokens.blue, 0.90 * self.ink.clamp(0.0, 1.0));
        self.ui_canvas().focus_ring(rect, radius, color, s);
    }

    /// Thin macOS overlay scrollbar pill matching `mako_ui::widgets::scrollbar` thumb geometry.
    pub(super) fn draw_overlay_scrollbar(
        &mut self,
        viewport: UiRect,
        scroll: f32,
        max_scroll: f32,
        alpha: f32,
    ) {
        if alpha <= 0.01 {
            return;
        }
        let vp = mako_ui::RectF::new(viewport.x, viewport.y, viewport.w, viewport.h);
        if let Some(thumb) = mako_ui::widgets::scrollbar::overlay_scrollbar_thumb(
            vp,
            scroll,
            max_scroll,
            false,
            self.scale,
        ) {
            let r = UiRect::new(thumb.x, thumb.y, thumb.width, thumb.height);
            self.fill_rounded_rect(r, r.w * 0.5, self.muted_rgb(), 0.50 * alpha.clamp(0.0, 1.0));
        }
    }

    pub(super) fn draw_divider(&mut self, x0: f32, x1: f32, y: f32) {
        let py = (self.oy + y).round() as i32;
        if py < 0 || py >= self.h as i32 {
            return;
        }
        let ix0 = (self.ox + x0).round().max(0.0) as i32;
        let ix1 = (self.ox + x1).round().min(self.w as f32 - 1.0) as i32;
        let rgb = if self.dark {
            (255, 255, 255)
        } else {
            (20, 26, 38)
        };
        let alpha = if self.dark { 0.13 } else { 0.11 };
        for px in ix0..=ix1 {
            self.plot(px, py, 1.0, rgb, alpha);
        }
    }

    pub(super) fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, rgb: (u8, u8, u8), alpha: f32) {
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (gx - radius).floor() as i32 - 1,
            (gx + radius).ceil() as i32 + 1,
            (gy - radius).floor() as i32 - 1,
            (gy + radius).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let eff_alpha = alpha * self.ink;
        let solid_a = (eff_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        if solid_a == 0 {
            return;
        }
        let solid_px = premul_argb(rgb.0, rgb.1, rgb.2, solid_a);
        let outer = radius + 0.5;
        let outer2 = outer * outer;
        let inner = (radius - 0.5).max(0.0);
        let inner2 = inner * inner;
        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - gy;
            let dy2 = dy * dy;
            let row_off = py as usize * self.w;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - gx;
                let r2 = dx * dx + dy2;
                if r2 >= outer2 {
                    continue;
                }
                if r2 <= inner2 {
                    blend_over(&mut self.buf[row_off + px as usize], solid_px);
                    continue;
                }
                let cov = (outer - r2.sqrt()).clamp(0.0, 1.0);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, eff_alpha);
                }
            }
        }
    }

    pub(super) fn draw_toggle_switch(&mut self, r: UiRect, on: bool) {
        let s = self.scale;
        let tokens = self.tokens();
        let track = mako_ui::RectF::new(self.ox + r.x, self.oy + r.y, r.w, r.h);
        let look = mako_ui::widgets::switch::SwitchLook {
            position: if on { 1.0 } else { 0.0 },
            morph: 0.0,
            stretch: 0.0,
            hovered: false,
            focused: false,
            dimmed: false,
        };
        let mut canvas = self.ui_canvas();
        mako_ui::widgets::switch::draw_switch(
            &mut canvas,
            track,
            look,
            shell_core::GlassProfile::default(),
            &tokens,
            s,
        );
    }

    pub(super) fn draw_text(
        &mut self,
        text: &str,
        rect: UiRect,
        role: FontRole,
        align: TextAlign,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let align = match align {
            TextAlign::Left => Align::Left,
            TextAlign::Center => Align::Center,
            TextAlign::Right => Align::Right,
        };
        let rect = RectF::new(self.ox + rect.x, self.oy + rect.y, rect.w, rect.h);
        let clip = self
            .clip
            .map(|[x0, y0, x1, y1]| RectF::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)));
        ui_text::draw_line_clipped(
            self.buf,
            (self.w, self.h),
            text,
            rect,
            clip,
            self.fonts.style(role),
            align,
            ui_text::argb(rgb, alpha * self.ink),
        );
    }

    pub(super) fn measure_text_w(&self, text: &str, role: FontRole) -> f32 {
        ui_text::measure(text, self.fonts.style(role))
    }

    /// A title over a secondary line, centered as a pair in `r`. Light text's second line is the
    /// title's white a little fainter, as macOS 27's Control Center has it (near white over the
    /// glass, not grey).
    pub(super) fn draw_two_lines(&mut self, r: UiRect, title: &str, sub: &str) {
        let s = self.scale;
        let (sub_rgb, sub_alpha) = if self.dark {
            (self.text_rgb(), 0.92)
        } else {
            (self.muted_rgb(), 1.0)
        };
        let top = r.cy() - 17.0 * s;
        self.draw_text(
            title,
            UiRect::new(r.x, top, r.w, 18.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            self.text_rgb(),
            1.0,
        );
        self.draw_text(
            sub,
            UiRect::new(r.x, top + 18.0 * s, r.w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            sub_rgb,
            sub_alpha,
        );
    }

    /// A glyph (`panel_glyphs`) `size` pixels square, centered on `(cx, cy)`.
    pub(super) fn draw_glyph(
        &mut self,
        kind: PanelGlyph,
        cx: f32,
        cy: f32,
        size: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let side = size.round().max(6.0) as u32;
        self.draw_mask(&panel_glyphs::mask(kind, side), side, cx, cy, rgb, alpha);
    }

    /// A square of `side` pixels at `zoom` times its size, its middle at `at`: `of` gives each of its
    /// pixels, and `put` has each of the canvas's under it, sharp however large it is.
    fn zoomed<const N: usize>(
        &mut self,
        side: u32,
        (cx, cy): (f32, f32),
        zoom: f32,
        of: impl Fn(usize) -> [f32; N],
        put: impl Fn(&mut Self, i32, i32, [f32; N]),
    ) {
        /// As many columns as any of them has.
        const WIDEST: usize = 256;
        let half = side as f32 * 0.5 * zoom;
        if half < 0.5 {
            return;
        }
        let (gx, gy) = (self.ox + cx, self.oy + cy);
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (gx - half).floor() as i32 - 1,
            (gx + half).ceil() as i32 + 1,
            (gy - half).floor() as i32 - 1,
            (gy + half).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let side = side as i32;
        // The first of the four a pixel is made of, and how much there is of each (Catmull-Rom).
        let taps = |at: i32, middle: f32| {
            let from = (at as f32 + 0.5 - middle) / zoom + side as f32 * 0.5 - 0.5;
            let t = from - from.floor();
            let (t2, t3) = (t * t, t * t * t);
            let much = [
                -0.5 * t + t2 - 0.5 * t3,
                1.0 - 2.5 * t2 + 1.5 * t3,
                0.5 * t + 2.0 * t2 - 1.5 * t3,
                -0.5 * t2 + 0.5 * t3,
            ];
            (from.floor() as i32 - 1, much)
        };
        let mut across = [(0, [0.0f32; 4]); WIDEST];
        let wide = ((max_x - min_x + 1) as usize).min(WIDEST);
        for (tap, x) in across[..wide].iter_mut().zip(min_x..) {
            *tap = taps(x, gx);
        }
        for y in min_y..=max_y {
            let (top, down) = taps(y, gy);
            for (&(left, across), x) in across[..wide].iter().zip(min_x..) {
                let mut sum = [0.0; N];
                for (sy, down) in (top..).zip(down).filter(|(sy, _)| (0..side).contains(sy)) {
                    for (sx, across) in (left..).zip(across).filter(|(sx, _)| (0..side).contains(sx)) {
                        let much = down * across;
                        for (sum, part) in sum.iter_mut().zip(of((sy * side + sx) as usize)) {
                            *sum += part * much;
                        }
                    }
                }
                put(self, x, y, sum);
            }
        }
    }

    /// `blit_premul_rect` of a square, `zoom` times its size, with its middle at `at`.
    pub(super) fn blit_zoomed(&mut self, pixels: &[u32], side: u32, at: (f32, f32), zoom: f32) {
        if (zoom - 1.0).abs() < 1.0e-3 {
            let size = side as f32;
            let r = UiRect::new((at.0 - size * 0.5).round(), (at.1 - size * 0.5).round(), size, size);
            self.blit_premul_rect(pixels, side as usize, side as usize, r);
            return;
        }
        let ink = self.ink.clamp(0.0, 1.0);
        if ink <= 0.002 || pixels.len() < (side * side) as usize {
            return;
        }
        let of = |i: usize| pixels[i].to_le_bytes().map(f32::from);
        self.zoomed(side, at, zoom, of, |c, x, y, px| {
            let a = (px[3] * ink).clamp(0.0, 255.0);
            if a < 0.5 {
                return;
            }
            let part = |i: usize| (px[i] * ink).clamp(0.0, a).round() as u32;
            let over = (a.round() as u32) << 24 | part(2) << 16 | part(1) << 8 | part(0);
            let under = &mut c.buf[y as usize * c.w + x as usize];
            blend_over(under, over);
            *under = as_picture(*under);
        });
    }

    /// `draw_mask`, `zoom` times its size.
    pub(super) fn draw_mask_zoomed(
        &mut self,
        mask: &[u8],
        side: u32,
        at: (f32, f32),
        zoom: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        if (zoom - 1.0).abs() < 1.0e-3 {
            self.draw_mask(mask, side, at.0, at.1, rgb, alpha);
        } else if mask.len() >= (side * side) as usize {
            self.zoomed(side, at, zoom, |i| [f32::from(mask[i])], |c, x, y, [much]| {
                c.plot(x, y, (much / 255.0).clamp(0.0, 1.0), rgb, alpha);
            });
        }
    }

    /// `draw_ink`, `zoom` times its size.
    pub(super) fn draw_ink_zoomed(
        &mut self,
        pixels: &[u32],
        side: u32,
        at: (f32, f32),
        zoom: f32,
        rgb: (u8, u8, u8),
    ) {
        if (zoom - 1.0).abs() < 1.0e-3 {
            self.draw_ink(pixels, side, at, rgb, 1.0);
        } else if pixels.len() >= (side * side) as usize {
            self.zoomed(side, at, zoom, |i| [(pixels[i] >> 24) as f32], |c, x, y, [much]| {
                c.plot(x, y, (much / 255.0).clamp(0.0, 1.0), rgb, 1.0);
            });
        }
    }

    /// As much of `rgb` as there is of each of `pixels`, `side` pixels square, centered on `cx`, `cy`.
    pub(super) fn draw_ink(&mut self, pixels: &[u32], side: u32, (cx, cy): (f32, f32), rgb: (u8, u8, u8), alpha: f32) {
        let x0 = (self.ox + cx - side as f32 * 0.5).round() as i32;
        let y0 = (self.oy + cy - side as f32 * 0.5).round() as i32;
        for (i, pixel) in pixels.iter().enumerate().filter(|(_, pixel)| **pixel >> 24 > 0) {
            let (x, y) = ((i as u32 % side) as i32, (i as u32 / side) as i32);
            self.plot(x0 + x, y0 + y, (pixel >> 24) as f32 / 255.0, rgb, alpha);
        }
    }

    /// One of the Cupertino icons, `size` pixels square, centered on `(cx, cy)`.
    pub(super) fn draw_symbol(&mut self, icon: char, cx: f32, cy: f32, size: f32, rgb: (u8, u8, u8), alpha: f32) {
        let side = size.round().max(6.0) as u32;
        self.draw_mask(&panel_glyphs::symbol_mask(icon, side), side, cx, cy, rgb, alpha);
    }

    /// A glyph's alpha mask, `side` pixels square, centered on `cx`, `cy`.
    pub(super) fn draw_mask(
        &mut self,
        mask: &[u8],
        side: u32,
        cx: f32,
        cy: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let x0 = (self.ox + cx - side as f32 * 0.5).round() as i32;
        let y0 = (self.oy + cy - side as f32 * 0.5).round() as i32;
        for (i, &a) in mask.iter().enumerate() {
            if a == 0 {
                continue;
            }
            let (x, y) = ((i as u32 % side) as i32, (i as u32 / side) as i32);
            self.plot(x0 + x, y0 + y, f32::from(a) / 255.0, rgb, alpha);
        }
    }

    /// A circle with a soft edge `blur` pixels wide on each side (a shadow, a glow).
    pub(super) fn fill_soft_circle(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        blur: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let blur = blur.max(0.5);
        let reach = radius + blur;
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (gx - reach).floor() as i32 - 1,
            (gx + reach).ceil() as i32 + 1,
            (gy - reach).floor() as i32 - 1,
            (gy + reach).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let eff_alpha = alpha * self.ink;
        let solid_a = (eff_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        if solid_a == 0 {
            return;
        }
        let solid_px = premul_argb(rgb.0, rgb.1, rgb.2, solid_a);
        let reach2 = reach * reach;
        let inner = (radius - blur).max(0.0);
        let inner2 = inner * inner;
        let inv_2blur = 1.0 / (2.0 * blur);
        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - gy;
            let dy2 = dy * dy;
            let row_off = py as usize * self.w;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - gx;
                let r2 = dx * dx + dy2;
                if r2 >= reach2 {
                    continue;
                }
                if inner > 0.0 && r2 <= inner2 {
                    blend_over(&mut self.buf[row_off + px as usize], solid_px);
                    continue;
                }
                let t = ((reach - r2.sqrt()) * inv_2blur).clamp(0.0, 1.0);
                let cov = t * t * (3.0 - 2.0 * t);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, eff_alpha);
                }
            }
        }
    }

    /// Delegates to `mako_ui::widgets::slider::draw_slider_track_and_knob` using a centered rail:
    /// `clear`, its rail is a little ink over the glass and not a grey of its own.
    pub(super) fn draw_thin_slider(&mut self, track: UiRect, value: f32, grow: f32, clear: bool) {
        let s = self.scale;
        let mut tokens = self.tokens();
        if clear {
            let ink = if self.dark { 0.20 } else { 0.13 };
            tokens.track = mako_ui::color::with_alpha(tokens.primary, ink);
        }
        let rail_h = 4.0 * s;
        let rail = mako_ui::RectF::new(
            self.ox + track.x,
            self.oy + track.cy() - rail_h * 0.5,
            track.w,
            rail_h,
        );
        let look = mako_ui::widgets::slider::SliderLook {
            fraction: value.clamp(0.0, 1.0),
            morph: grow.clamp(0.0, 1.0) * 0.45,
            stretch: 0.0,
            hovered: grow > 0.05,
            focused: false,
            dimmed: false,
            ticks: 0,
        };
        let mut canvas = self.ui_canvas();
        mako_ui::widgets::slider::draw_slider_track_and_knob(
            &mut canvas,
            rail,
            look,
            shell_core::GlassProfile::default(),
            &tokens,
            s,
        );
    }

    /// Blits a pre-scaled, pre-rounded premultiplied BGRA bitmap (`bw x bh`) at card rect `r`.
    pub(super) fn blit_premul_rect(&mut self, pixels: &[u32], bw: usize, bh: usize, r: UiRect) {
        if bw == 0 || bh == 0 || pixels.len() < bw * bh {
            return;
        }
        let x0 = (self.ox + r.x).round() as i32;
        let y0 = (self.oy + r.y).round() as i32;
        let (min_x, max_x, min_y, max_y) =
            self.clip_bounds(x0, x0 + bw as i32 - 1, y0, y0 + bh as i32 - 1);
        if min_x > max_x || min_y > max_y {
            return;
        }
        let ink = self.ink.clamp(0.0, 1.0);
        if ink <= 0.002 {
            return;
        }
        let scale_ink = ink < 0.998;
        let ink_q = (ink * 256.0).round() as u32;
        for py in min_y..=max_y {
            let sy = (py - y0) as usize;
            let src_row = sy * bw;
            let dst_row = py as usize * self.w;
            for px in min_x..=max_x {
                let mut src = pixels[src_row + (px - x0) as usize];
                if src == 0 {
                    continue;
                }
                if scale_ink {
                    let b = ((src & 0xFF) * ink_q + 128) >> 8;
                    let g = (((src >> 8) & 0xFF) * ink_q + 128) >> 8;
                    let r = (((src >> 16) & 0xFF) * ink_q + 128) >> 8;
                    let a = (((src >> 24) & 0xFF) * ink_q + 128) >> 8;
                    src = (a << 24) | (r << 16) | (g << 8) | b;
                }
                let under = &mut self.buf[dst_row + px as usize];
                blend_over(under, src);
                *under = as_picture(*under);
            }
        }
    }

    /// `bitmap` scaled (area-averaged) into `r`, with rounded corners.
    #[allow(dead_code)]
    pub(super) fn draw_bitmap_rounded(&mut self, bitmap: &IconBitmap, r: UiRect, radius: f32) {
        let (dw, dh) = (r.w.round().max(0.0) as usize, r.h.round().max(0.0) as usize);
        if dw == 0 || dh == 0 {
            return;
        }
        let baked = prebake_rounded_bitmap(bitmap, dw, dh, radius);
        self.blit_premul_rect(&baked, dw, dh, r);
    }
}

