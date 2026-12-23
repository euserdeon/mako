//! What the picker looks like.

use super::*;
use crate::glass_menu::gpu::as_picture;

/// Over the field the rows are gone, and under the buttons too.
const TOP: f32 = 62.0;
const BOTTOM: [f32; 2] = [390.0, 434.0];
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

impl EmojiPanel<'_> {
    pub(super) fn draw_all(&mut self, c: &mut PanelCanvas<'_>, hover: Option<(f32, f32)>) {
        self.draw_cells(c);
        self.draw_veil(c);
        self.draw_field(c);
        self.draw_scroll_bar(c);
        self.draw_buttons(c);
        self.draw_tones(c);
        self.draw_name(c, hover);
    }

    /// Asks for the pictures on the card, then for those near it.
    pub(super) fn want_pictures(&mut self) {
        let range = self.seen(0.0).fold(None, |r: Option<(usize, usize)>, i| {
            Some((r.map_or(i, |r| r.0), i))
        });
        let range = range.or(Some((0, 0)));
        if range == self.asked {
            return;
        }
        self.asked = range;
        let tones = self.tones.and_then(|tones| self.cells.get(tones.cell)?.at);
        let tones = tones
            .into_iter()
            .flat_map(|at| SkinTone::ALL.map(|tone| emojis()[at].text(tone)));
        let texts = |emojis: bool| {
            let near = self.seen(0.0).chain(self.seen(1.0)).map(|i| &self.cells[i]);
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

    /// The grey of what is chosen.
    fn draw_pill(&self, c: &mut PanelCanvas<'_>, r: UiRect) {
        // In the dark it stands out from whatever tone the glass has.
        let (rgb, alpha) = if c.dark {
            ((255, 255, 255), 0.18)
        } else {
            ((218, 219, 219), 1.0)
        };
        c.fill_rounded_rect(r, r.h * 0.5, rgb, alpha);
    }

    /// `text`'s picture with its middle at `at`, or a faint disc where it is still to come.
    fn draw_emoji(&self, c: &mut PanelCanvas<'_>, text: &str, (x, y): (f32, f32)) {
        let Some(pictures) = &self.emojis else { return };
        let side = pictures.side() as f32;
        let place = UiRect::new(
            (x - side * 0.5).round(),
            (y - side * 0.5).round(),
            side,
            side,
        );
        match pictures.get(text) {
            Picture::Here(picture) => {
                c.blit_premul_rect(&picture, side as usize, side as usize, place)
            }
            Picture::Waiting => c.fill_circle(
                x,
                y,
                self.px(FACE * 0.5),
                c.hover_rgb(),
                c.hover_alpha() * 0.5,
            ),
            Picture::Never => {}
        }
    }

    fn draw_cells(&self, c: &mut PanelCanvas<'_>) {
        let rows = self.rect([0.0, 0.0, WIDTH, BOTTOM[1]]);
        let ink = c.text_rgb();
        c.clipped(rows, |c| {
            if let Some(pill) = self.active.and_then(|i| self.pill(i)) {
                self.draw_pill(c, pill);
            }
            for i in self.seen(0.0) {
                let Some(r) = self.cell(i) else { continue };
                let cell = &self.cells[i];
                if cell.at.is_some() {
                    self.draw_emoji(c, &cell.text, (r.cx(), r.cy()));
                } else if let Some(symbols) = &self.symbols
                    && let Picture::Here(picture) = symbols.get(&cell.text)
                {
                    c.draw_ink(&picture, symbols.side(), (r.cx(), r.cy()), ink, 1.0);
                }
            }
        });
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
        if self.button.is_none() {
            let ring = field.inflate(2.0 * s);
            c.stroke_rounded_rect(ring, ring.h * 0.5, 4.0 * s, c.accent_rgb(), 0.58);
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
        if let Some(r) = self.clear() {
            let alpha = if self.pressed == Some(Spot::Clear) {
                0.75
            } else {
                0.5
            };
            c.fill_circle(r.cx(), r.cy(), 7.0 * s, ink, alpha);
            // The cross is cut out of it, as far as one color can.
            let cross = if c.dark {
                (40, 42, 42)
            } else {
                (240, 244, 244)
            };
            c.draw_symbol(
                mako_ui::cupertino::XMARK,
                r.cx(),
                r.cy(),
                9.0 * s,
                cross,
                1.0,
            );
        }
    }

    fn draw_scroll_bar(&self, c: &mut PanelCanvas<'_>) {
        let track = self.rect(TRACK);
        let (under, over) = if c.dark { (27, 123) } else { (242, 127) };
        c.fill_rounded_rect(track, track.w * 0.5, (under, under, under), 1.0);
        if let Some(thumb) = self.thumb() {
            c.fill_rounded_rect(thumb, thumb.w * 0.5, (over, over, over), 1.0);
        }
    }

    fn draw_buttons(&self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let now = self.button_now();
        let ink = c.text_rgb();
        let side = (20.0 * s).round() as u32;
        for i in 0..self.buttons() {
            let (r, (_, button)) = (self.button_rect(i), self.button(i));
            let strength = if now == Some(i) {
                1.0
            } else if self.pressed == Some(Spot::Button(i)) {
                0.6
            } else {
                0.0
            };
            if strength > 0.0 {
                let (rgb, alpha) = if c.dark {
                    ((255, 255, 255), 0.36)
                } else {
                    ((0, 0, 0), 0.17)
                };
                c.fill_rounded_rect(r, r.h * 0.5, rgb, alpha * strength);
            }
            if self.button == Some(i) {
                c.draw_focus_ring(r, r.h * 0.5);
            }
            let (x, y) = (r.cx(), r.cy());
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
                c.draw_mask(mark, side, x, y, ink, 1.0);
                continue;
            }
            let (symbol, size) = match button {
                Button::Settings => (mako_ui::cupertino::GEAR_ALT, 17.0),
                _ => (mako_ui::cupertino::CLOCK, 15.0),
            };
            c.draw_symbol(symbol, x, y, size * s, ink, 1.0);
        }
    }

    /// The tones, on a capsule of their own glass: what is under it blurs into its colour.
    fn draw_tones(&mut self, c: &mut PanelCanvas<'_>) {
        let Some((tones, (r, to))) = self.tones.zip(self.tones_rect()) else {
            return;
        };
        let s = self.scale;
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
        let blurred = self.blur.of(c.buf, w, area, |_| BEHIND_TONES * s);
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
        let split = UiRect::new(self.px(65.0) - 0.5 * s, r.y + 8.0 * s, s, r.h - 16.0 * s);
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
            let middle = (self.px(x), r.cy());
            if tones.at == Some(n) || self.pressed == Some(Spot::Tone(n)) {
                let pill =
                    UiRect::new(middle.0 - 21.0 * s, middle.1 - 20.0 * s, 42.0 * s, 40.0 * s);
                self.draw_pill(c, pill);
            }
            self.draw_emoji(c, &emojis()[at].text(tone), middle);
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
        let ink = if c.dark {
            (255, 255, 255)
        } else {
            (28, 30, 30)
        };
        let text = UiRect::new(r.x + 8.0 * self.scale, r.y, r.w - 15.0 * self.scale, r.h);
        if let Some(name) = &self.name {
            c.draw_text(&name.text, text, FontRole::Small, TextAlign::Left, ink, 1.0);
        }
    }
}
