//! What the picker looks like.

use super::moves::Come;
use super::*;
use crate::glass_menu::gpu::as_picture;

/// Over the field the rows are gone, and under the buttons too.
pub(super) const TOP: f32 = 62.0;
pub(super) const BOTTOM: [f32; 2] = [390.0, 434.0];
/// How much the emojis behind the tones blur.
const BEHIND_TONES: f32 = 11.0;
/// The arrow of the tones' capsule: a corner of a square, as the card's is.
const TIP_HALF: f32 = 7.0;
const TIP_ROUND: f32 = 2.0;
const TIP_INSIDE: f32 = 3.5;

/// How much of a row is there at `y` points from the top of the card, and by how many it is
/// blurred: less and less of it on its way under the field, and under the buttons.
fn veil(y: f32) -> (f32, f32) {
    if y < 200.0 {
        let gone = (46.0 - y).max(0.0);
        (
            ((y - 10.0) / 46.0).clamp(0.0, 1.0).powf(0.7),
            (gone * 0.22).min(4.0),
        )
    } else {
        let gone = (y - 393.0).max(0.0);
        (
            (1.0 - gone / 37.0).max(0.0).powf(1.5),
            (gone * 0.07).min(2.6),
        )
    }
}

/// `under` with `rgb` over it.
fn covered(under: [f32; 4], (r, g, b): (u8, u8, u8), alpha: f32) -> [f32; 4] {
    let over = [b, g, r, 255].map(|part| f32::from(part) * alpha);
    std::array::from_fn(|i| over[i] + under[i] * (1.0 - alpha))
}

fn packed(px: [f32; 4]) -> u32 {
    let a = px[3].round().clamp(0.0, 255.0);
    let part = |i: usize| px[i].round().clamp(0.0, a) as u32;
    (a as u32) << 24 | part(2) << 16 | part(1) << 8 | part(0)
}

/// The tones' capsule as it is drawn, still growing or not.
#[derive(Clone, Copy)]
pub(super) struct Capsule {
    of: Tones,
    pub(super) at: UiRect,
    /// Where its arrow points, and how large it is.
    to: f32,
    zoom: f32,
}

impl EmojiPanel<'_> {
    pub(super) fn draw_all(&mut self, c: &mut PanelCanvas<'_>, hover: Option<(f32, f32)>) {
        self.draw_cells(c);
        // A part of the card that is drawn alone is never under the veil (`animate_dirty`).
        if c.clip.is_none() {
            self.draw_veil(c);
        }
        self.draw_field(c);
        self.draw_scroll_bar(c);
        self.draw_buttons(c);
        self.draw_tones(c);
        self.draw_name(c, hover);
    }

    /// Asks for the pictures on the card, then for those near it.
    pub(super) fn want_pictures(&mut self) {
        let to = self.scroll.target;
        let ranges = [self.slid(), to].map(|slid| {
            let mut seen = self.seen_at(slid, 0.0);
            let first = seen.next().unwrap_or(0);
            (first, seen.last().unwrap_or(first))
        });
        if self.asked == Some(ranges) {
            return;
        }
        self.asked = Some(ranges);
        // First where the page is going: a fast one is there before its emojis would be.
        let mut near: Vec<usize> = self.seen_at(to, 0.0).collect();
        for i in self.seen(0.0).chain(self.seen_at(to, 1.0)) {
            if !near.contains(&i) {
                near.push(i);
            }
        }
        let tones = self.tones.and_then(|tones| self.cells.get(tones.cell)?.at);
        let tones = tones
            .into_iter()
            .flat_map(|at| SkinTone::ALL.map(|tone| emojis()[at].text(tone)));
        let texts = |emojis: bool| {
            let near = near.iter().map(|&i| &self.cells[i]);
            near.filter(move |cell| cell.at.is_some() == emojis)
                .map(|cell| cell.text.clone())
        };
        if let Some(pictures) = &self.emojis {
            pictures.want(tones.chain(texts(true)));
        }
        if let Some(pictures) = &self.symbols {
            pictures.want(texts(false));
        }
    }

    /// The grey of what is chosen, as much of it as there is.
    fn draw_pill(&self, c: &mut PanelCanvas<'_>, r: UiRect, there: f32) {
        // In the dark it stands out from whatever tone the glass has.
        let (rgb, alpha) = if c.dark {
            ((255, 255, 255), 0.18)
        } else {
            ((218, 219, 219), 1.0)
        };
        c.fill_rounded_rect(r, r.h * 0.5, rgb, alpha * there);
    }

    /// `text`'s picture with its middle at `at`, `zoom` times its size, or a faint disc where it is
    /// still to come: `false` then.
    fn draw_emoji(&self, c: &mut PanelCanvas<'_>, text: &str, at: (f32, f32), zoom: f32) -> bool {
        let Some(pictures) = &self.emojis else {
            return true;
        };
        match pictures.get(text) {
            Picture::Here(picture) => c.blit_zoomed(&picture, pictures.side(), at, zoom),
            Picture::Waiting => {
                let (radius, faint) = (self.px(FACE * 0.5) * zoom, c.hover_alpha() * 0.5);
                c.fill_circle(at.0, at.1, radius, c.hover_rgb(), faint);
                return false;
            }
            Picture::Never => {}
        }
        true
    }

    /// How much of what is at `r` of the card has come out, and is there of it for the pointer.
    fn come(&self, r: UiRect, spot: Spot) -> Come {
        let at = (r.cx() / self.scale, r.cy() / self.scale);
        let come = if matches!(spot, Spot::Button(_)) {
            self.moves.come_around(at)
        } else {
            self.moves.come(at)
        };
        Come {
            zoom: come.zoom * self.moves.lift(spot),
            ..come
        }
    }

    fn draw_cells(&mut self, c: &mut PanelCanvas<'_>) {
        let rows = self.rect([0.0, 0.0, WIDTH, BOTTOM[1]]);
        let (text, ink) = (c.text_rgb(), c.ink);
        let gone = self.gone().filter(|_| !self.moves.calm);
        let mut missing = Vec::new();
        c.clipped(rows, |c| {
            if let Some((r, there)) = self.moves.pill.now() {
                let r = UiRect::new(r.x, r.y - self.slid(), r.w, r.h);
                let come = self.moves.come((r.cx() / self.scale, r.cy() / self.scale));
                self.draw_pill(c, r, there * come.ink);
            }
            for i in self.seen(0.0) {
                let Some(r) = self.cell(i) else { continue };
                let (cell, mut at) = (&self.cells[i], (r.cx(), r.cy()));
                let (mut come, popped) = (self.come(r, Spot::Cell(i)), self.moves.popped(i));
                if let Some((dx, dy)) = self.moves.still(i) {
                    at = (at.0 + dx, at.1 + dy);
                    come = Come {
                        zoom: self.moves.lift(Spot::Cell(i)),
                        ink: 1.0,
                    };
                }
                let mut zoom = come.zoom * popped.zoom;
                c.ink = ink * come.ink * popped.ink;
                if let Some(gone) = gone.filter(|_| self.picked_from.is_some()) {
                    // The one picked leaps out as the others go.
                    if self.picked_from == Some(Spot::Cell(i)) {
                        zoom += 0.9 * (gone * 2.0).min(1.0);
                    } else {
                        c.ink *= 1.0 - (gone * 1.8).min(1.0);
                    }
                }
                if cell.at.is_some() {
                    if !self.draw_emoji(c, &cell.text, at, zoom) {
                        missing.push(i);
                    }
                } else if let Some(symbols) = &self.symbols {
                    match symbols.get(&cell.text) {
                        Picture::Here(picture) => {
                            c.draw_ink_zoomed(&picture, symbols.side(), at, zoom, text);
                        }
                        Picture::Waiting => missing.push(i),
                        Picture::Never => {}
                    }
                }
            }
            c.ink = ink;
        });
        self.missing = missing;
        if self.cells.is_empty() {
            let r = self.rect([0.0, 210.0, WIDTH, 24.0]);
            let none = ui_strings(self.lang).emoji_none;
            c.draw_text(
                none,
                r,
                FontRole::Regular,
                TextAlign::Center,
                c.muted_rgb(),
                0.95,
            );
        }
    }

    /// Blurs and fades the rows at both ends.
    fn draw_veil(&mut self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let field = self.field();
        // Letters stay letters.
        let pictures = !self.more || self.searching();
        for [from, to] in [[0.0, TOP], BOTTOM] {
            let across = |x: f32| (c.ox + x).round().clamp(0.0, c.w as f32) as usize;
            let down = |y: f32| (c.oy + y * s).round().clamp(0.0, c.h as f32) as usize;
            let area = [across(0.0), down(from), across(self.px(WIDTH)), down(to)];
            let (oy, ox) = (c.oy, c.ox);
            let at = |y: usize| veil((y as f32 + 0.5 - oy) / s);
            let blurred = self.blur.of(c.buf, c.w, area, |y| at(y).1 * s);
            for (row, y) in blurred
                .chunks_exact((area[2] - area[0]).max(1))
                .zip(area[1]..)
            {
                let there = at(y).0;
                for (px, x) in row.iter().zip(area[0]..) {
                    if px[3] <= 0.0 {
                        c.buf[y * c.w + x] = 0;
                        continue;
                    }
                    let (dx, dy) = (
                        x as f32 + 0.5 - ox - field.cx(),
                        y as f32 + 0.5 - oy - field.cy(),
                    );
                    let under =
                        0.5 - sd_rounded_box(dx, dy, field.w * 0.5, field.h * 0.5, field.h * 0.5);
                    let there = there * (1.0 - 0.5 * under.clamp(0.0, 1.0));
                    let px = packed(px.map(|part| part * there));
                    c.buf[y * c.w + x] = if pictures { as_picture(px) } else { px };
                }
            }
        }
    }

    fn measure_query(&mut self, c: &PanelCanvas<'_>) {
        let text = self.query.text();
        let ends = text.char_indices().map(|(i, _)| i).chain([text.len()]);
        self.query_xs = ends
            .map(|end| c.measure_text_w(&text[..end], FontRole::Regular))
            .collect();
    }

    /// How far the query is slid left: one longer than its room shows its caret.
    pub(super) fn query_slid(&self) -> f32 {
        let caret = self
            .query_xs
            .get(self.query.cursor())
            .copied()
            .unwrap_or(0.0);
        (caret + self.px(3.0) - self.field_text().w).max(0.0)
    }

    fn draw_field(&mut self, c: &mut PanelCanvas<'_>) {
        self.measure_query(c);
        let s = self.scale;
        let field = self.field();
        let grey = if c.dark {
            (100, 100, 100)
        } else {
            (174, 174, 176)
        };
        c.fill_rounded_rect(field, field.h * 0.5, grey, 0.26);
        let there = self.moves.ring.value.clamp(0.0, 1.0);
        if there > 0.01 {
            // It closes in on the field.
            let ring = field.inflate((2.0 + 5.0 * (1.0 - self.moves.ring.value)) * s);
            c.stroke_rounded_rect(ring, ring.h * 0.5, 4.0 * s, c.accent_rgb(), 0.58 * there);
        }
        let ink = c.text_rgb();
        draw_search_icon(
            c.buf,
            c.w,
            c.h,
            c.ox + 24.5 * s,
            c.oy + 26.25 * s,
            s * 0.95,
            ink,
            0.72,
            0.0,
        );
        let room = self.field_text();
        let slid = self.query_slid();
        let at = |i: usize| self.query_xs.get(i).copied().unwrap_or(0.0) - slid;
        let middle = 25.0 * s;
        c.clipped(room.inflate(2.0 * s), |c| {
            if self.query.is_empty() {
                let hint = ui_strings(self.lang).emoji_search;
                c.draw_text(
                    hint,
                    room,
                    FontRole::Regular,
                    TextAlign::Left,
                    c.muted_rgb(),
                    0.9,
                );
            }
            if let Some((from, to)) = self.query.selection() {
                let r = UiRect::new(
                    room.x + at(from),
                    middle - 8.0 * s,
                    at(to) - at(from),
                    16.0 * s,
                );
                c.fill_rounded_rect(r, 2.0 * s, c.accent_rgb(), 0.40);
            }
            let r = UiRect::new(room.x - slid, room.y, room.w + slid, room.h);
            c.draw_text(
                self.query.text(),
                r,
                FontRole::Regular,
                TextAlign::Left,
                ink,
                0.98,
            );
            if self.button.is_none() {
                let x = (room.x + at(self.query.cursor()) - 0.5 * s).round();
                let r = UiRect::new(x, middle - 8.0 * s, 2.0 * s, 16.0 * s);
                c.fill_rounded_rect(r, s, c.accent_rgb(), 1.0);
            }
        });
        let there = self.moves.cross.value;
        if there > 0.05 {
            let r = self.rect(CLEAR);
            let alpha = if self.pressed == Some(Spot::Clear) {
                0.75
            } else {
                0.5
            };
            c.fill_circle(r.cx(), r.cy(), 7.0 * s * there, ink, alpha);
            // The cross is cut out of it, as far as one color can.
            let cross = if c.dark {
                (40, 42, 42)
            } else {
                (240, 244, 244)
            };
            self.draw_symbol(c, (mako_ui::cupertino::XMARK, 9.0), (r.cx(), r.cy()), there, cross);
        }
    }

    /// One of the Cupertino icons, `size` points large and `zoom` times that.
    fn draw_symbol(
        &self,
        c: &mut PanelCanvas<'_>,
        (icon, size): (char, f32),
        at: (f32, f32),
        zoom: f32,
        rgb: (u8, u8, u8),
    ) {
        let side = self.px(size).round().max(6.0) as u32;
        c.draw_mask_zoomed(&panel_glyphs::symbol_mask(icon, side), side, at, zoom, rgb, 1.0);
    }

    fn draw_scroll_bar(&self, c: &mut PanelCanvas<'_>) {
        let track = self.rect(TRACK);
        let (under, over) = if c.dark { (27, 123) } else { (242, 127) };
        // It stands out while it is pointed at, or held.
        let more = 45.0 * self.moves.thumb.value.clamp(0.0, 1.0);
        let over = (over as f32 + if c.dark { more } else { -more }).round() as u8;
        // It comes out with the emojis beside it.
        let there = self.moves.come_around((TRACK[0], TRACK[1])).ink;
        c.fill_rounded_rect(track, track.w * 0.5, (under, under, under), there);
        if let Some(thumb) = self.thumb() {
            c.fill_rounded_rect(thumb, thumb.w * 0.5, (over, over, over), there);
        }
    }

    fn draw_buttons(&self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let now = self.button_now();
        let (ink, there) = (c.text_rgb(), c.ink);
        let side = (20.0 * s).round() as u32;
        let (rgb, alpha) = if c.dark {
            ((255, 255, 255), 0.36)
        } else {
            ((0, 0, 0), 0.17)
        };
        if let Some((r, strength)) = self.moves.tab.now() {
            let come = self.moves.come_around((r.cx() / s, r.cy() / s));
            c.fill_rounded_rect(r, r.h * 0.5, rgb, alpha * strength * come.ink);
        }
        for i in 0..self.buttons() {
            let (r, (_, button)) = (self.button_rect(i), self.button(i));
            if now != Some(i) && self.pressed == Some(Spot::Button(i)) {
                c.fill_rounded_rect(r, r.h * 0.5, rgb, alpha * 0.6);
            }
            if self.button == Some(i) {
                c.draw_focus_ring(r, r.h * 0.5);
            }
            let (at, come) = ((r.cx(), r.cy()), self.come(r, Spot::Button(i)));
            c.ink = there * come.ink;
            let mark = match button {
                Button::Go(Kind::Group(group)) => EmojiGroup::ALL.iter().position(|&g| g == group),
                Button::Go(Kind::Symbols(n)) => Some(EmojiGroup::ALL.len() + n),
                _ => None,
            };
            let mark = match button {
                Button::Back => Some(&self.arrows[0]),
                Button::More => Some(&self.arrows[1]),
                _ => mark
                    .and_then(|at| self.marks.get(at))
                    .filter(|mark| !mark.is_empty()),
            };
            if let Some(mark) = mark {
                c.draw_mask_zoomed(mark, side, at, come.zoom, ink, 1.0);
                continue;
            }
            let symbol = match button {
                Button::Settings => (mako_ui::cupertino::GEAR_ALT, 17.0),
                _ => (mako_ui::cupertino::CLOCK, 15.0),
            };
            self.draw_symbol(c, symbol, at, come.zoom, ink);
        }
        c.ink = there;
    }

    /// The capsule of the tones, on its way in or out too.
    pub(super) fn tones_drawn(&self) -> Option<Capsule> {
        let of = self.moves.tones_of?;
        let zoom = self.moves.tones.value;
        let ((r, to), true) = (self.tones_of(of)?, zoom > 0.04) else {
            return None;
        };
        // Out of its arrow.
        let from = (to, r.bottom());
        let at = UiRect::new(
            from.0 + (r.x - from.0) * zoom,
            from.1 + (r.y - from.1) * zoom,
            r.w * zoom,
            r.h * zoom,
        );
        Some(Capsule { of, at, to, zoom })
    }

    /// The tones, on a capsule of their own glass: what is under it blurs into its colour.
    fn draw_tones(&mut self, c: &mut PanelCanvas<'_>) {
        let Some(Capsule { of: tones, at: r, to, zoom }) = self.tones_drawn() else {
            return;
        };
        let s = self.scale * zoom;
        let (cx, cy) = (c.ox + r.cx(), c.oy + r.cy());
        let tip = (c.ox + to, c.oy + r.bottom() - TIP_INSIDE * s);
        // How far a pixel is off it.
        let off = |x: usize, y: usize| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let body = sd_rounded_box(x - cx, y - cy, r.w * 0.5, r.h * 0.5, r.h * 0.5);
            let turned = std::f32::consts::FRAC_1_SQRT_2;
            let (dx, dy) = ((x - tip.0) * turned, (y - tip.1) * turned);
            let room = (TIP_HALF - TIP_ROUND) * s;
            let (qx, qy) = ((dx + dy).abs() - room, (dx - dy).abs() - room);
            let corner = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - TIP_ROUND * s;
            body.min(corner)
        };
        let shade = 12.0 * s;
        let around = r.inflate(shade + s);
        let limit = |at: f32, end: usize| at.clamp(0.0, end as f32) as usize;
        let area = [
            limit((c.ox + around.x).floor(), c.w),
            limit((c.oy + around.y).floor(), c.h),
            limit((c.ox + around.right()).ceil(), c.w),
            limit((c.oy + around.bottom()).ceil(), c.h),
        ];
        let (dark, w) = (c.dark, c.w);
        let blurred = self.blur.of(c.buf, w, area, |_| BEHIND_TONES * self.scale);
        for (row, y) in blurred
            .chunks_exact((area[2] - area[0]).max(1))
            .zip(area[1]..)
        {
            for (px, x) in row.iter().zip(area[0]..) {
                let d = off(x, y);
                if d >= shade {
                    continue;
                }
                let place = &mut c.buf[y * w + x];
                let was = place.to_le_bytes().map(f32::from);
                // Its shadow, and the dark line all around it.
                let far = 1.0 - (d / shade).clamp(0.0, 1.0);
                let line = (1.0 - (d / s - 0.5).abs().max(0.5) + 0.5).clamp(0.0, 1.0);
                let outside = covered(was, (0, 0, 0), 0.20 * far * far);
                let outside = covered(outside, (0, 0, 0), line * if dark { 0.86 } else { 0.24 });
                let inside = (0.5 - d).clamp(0.0, 1.0);
                if inside <= 0.0 {
                    *place = as_picture(packed(outside));
                    continue;
                }
                // The colours come through stronger than they are.
                let kept = if dark { 0.62 } else { 0.34 };
                let grey = (px[0] + px[1] + px[2]) / 3.0;
                let px: [f32; 4] = std::array::from_fn(|i| {
                    let part = if i == 3 {
                        px[3]
                    } else {
                        (grey + (px[i] - grey) * 1.3).max(0.0)
                    };
                    part * kept
                });
                let fill = covered(px, (255, 255, 255), if dark { 0.085 } else { 0.24 });
                let rim = (1.0 + d / s).clamp(0.0, 1.0);
                let next = (2.0 + d / s).clamp(0.0, 1.0) - rim;
                let (first, second) = if dark { (0.20, 0.05) } else { (0.14, 0.02) };
                let fill = covered(fill, (255, 255, 255), first * rim + second * next);
                *place = as_picture(packed(std::array::from_fn(|i| {
                    outside[i] + (fill[i] - outside[i]) * inside
                })));
            }
        }
        let across = |x: f32| to + (self.px(x) - to) * zoom;
        let split = UiRect::new(across(65.0) - 0.5 * s, r.y + 8.0 * s, s, r.h - 16.0 * s);
        let (rgb, alpha) = if dark {
            ((255, 255, 255), 0.10)
        } else {
            ((255, 255, 255), 0.18)
        };
        c.fill_rounded_rect(split, 0.0, rgb, alpha);
        let Some(at) = self.cells.get(tones.cell).and_then(|cell| cell.at) else {
            return;
        };
        for (n, (tone, x)) in SkinTone::ALL.into_iter().zip(TONE_X).enumerate() {
            let middle = (across(x), r.cy());
            if tones.at == Some(n) || self.pressed == Some(Spot::Tone(n)) {
                let pill =
                    UiRect::new(middle.0 - 21.0 * s, middle.1 - 20.0 * s, 42.0 * s, 40.0 * s);
                self.draw_pill(c, pill, 1.0);
            }
            let zoom = zoom * self.moves.lift(Spot::Tone(n));
            self.draw_emoji(c, &emojis()[at].text(tone), middle, zoom);
        }
    }

    /// Where the name of what the pointer rests on is, as wide as its text is.
    pub(super) fn name_rect(&self) -> Option<UiRect> {
        let name = self.name.as_ref()?;
        let s = self.scale;
        let room = (PAD - 4.0) * s;
        let w = (name.wide + 16.0 * s)
            .round()
            .min(self.card().0 + 2.0 * room);
        let h = (20.0 * s).round();
        // Under the pointer and to its right, moved as far as the window goes.
        let x = (name.at.0 + 2.0 * s)
            .min(self.card().0 + room - w)
            .max(-room)
            .round();
        let y = (name.at.1 + 29.0 * s).round();
        let y = if y + h > self.card().1 + room {
            (name.at.1 - 6.0 * s - h).round()
        } else {
            y
        };
        Some(UiRect::new(x, y, w, h))
    }

    fn draw_name(&mut self, c: &mut PanelCanvas<'_>, hover: Option<(f32, f32)>) {
        let Some(name) = &mut self.name else { return };
        name.wide = c.measure_text_w(&name.text, FontRole::Small);
        let of = name.of;
        let Some(r) = self.name_rect() else { return };
        // Off what it is the name of, it goes.
        let spot = match of {
            Spot::Cell(i) => self.cell(i),
            Spot::Button(i) => {
                let r = self.button_rect(i);
                Some(UiRect::new(
                    r.cx() - self.px(16.0),
                    self.px(CELLS[1]),
                    self.px(32.0),
                    self.px(HEIGHT - CELLS[1]),
                ))
            }
            _ => None,
        };
        if let Some(spot) = spot {
            c.over(hover, spot);
        }
        // It rises into its place.
        let (there, ink) = (self.moves.name.value.clamp(0.0, 1.0), c.ink);
        let r = UiRect { y: r.y + self.px(5.0) * (1.0 - there), ..r };
        c.ink *= there;
        let s = self.scale.round().max(1.0);
        let inner = UiRect::new(r.x + s, r.y + s, r.w - 2.0 * s, r.h - 2.0 * s);
        let (line, fill, first) = if c.dark {
            (((75, 78, 76), 1.0), (43, 47, 45), (49, 53, 51))
        } else {
            (((0, 0, 0), 0.22), (221, 228, 229), (224, 231, 232))
        };
        for side in [
            UiRect { h: s, ..r },
            UiRect {
                y: r.bottom() - s,
                h: s,
                ..r
            },
            UiRect {
                y: inner.y,
                w: s,
                h: inner.h,
                ..r
            },
            UiRect {
                x: r.right() - s,
                y: inner.y,
                w: s,
                h: inner.h,
            },
        ] {
            c.fill_rounded_rect(side, 0.0, line.0, line.1);
        }
        c.fill_rounded_rect(inner, 0.0, fill, 1.0);
        c.fill_rounded_rect(UiRect { h: s, ..inner }, 0.0, first, 1.0);
        let rgb = if c.dark {
            (255, 255, 255)
        } else {
            (28, 30, 30)
        };
        let text = UiRect::new(r.x + 8.0 * self.scale, r.y, r.w - 15.0 * self.scale, r.h);
        if let Some(name) = &self.name {
            c.draw_text(&name.text, text, FontRole::Small, TextAlign::Left, rgb, 1.0);
        }
        c.ink = ink;
    }
}
