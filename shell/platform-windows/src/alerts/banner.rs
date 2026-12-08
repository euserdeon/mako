//! One alert banner, off screen: where its parts are, how its glass grows out of a drop at the
//! corner and back into it, and how it is painted: the overlay (words and buttons, and, over the
//! system's plain blur, a shadow and a rim) and the mask (where that blur shows). The Dock's own
//! glass shader shades, lights and shadows the glass itself. No window in here.

use finder_render::primitives::{Canvas, ClipRect};
use finder_render::text::{FontFace, TextEngine};
use shell_core::calendar::{Alert, AlertAction, AlertKind, CalendarStrings};
use shell_ui::RectF;

use mako_ui::color::with_alpha;
use mako_ui::motion::spring_step as spring;
use mako_ui::sdf::rounded_rect_sdf;
use crate::calendar::glyphs::{Glyph, mask as glyph_mask};

/// The card, in DIPs.
pub(crate) const CARD_WIDTH: f32 = 356.0;
pub(crate) const CARD_HEIGHT: f32 = 114.0;
const RADIUS: f32 = 22.0;
/// Room around the card in its window, for the shadow and the spring's overshoot.
pub(crate) const MARGIN: f32 = 24.0;
/// Between two cards of the stack, and between the stack and the screen's edges.
pub(crate) const GAP: f32 = 10.0;
const PAD: f32 = 14.0;
const ICON: f32 = 40.0;
const BUTTON_HEIGHT: f32 = 30.0;
const BUTTON_GAP: f32 = 8.0;
/// The drop the glass grows out of and shrinks back into.
const DROP: f32 = 40.0;
/// Heavy, viscous glass: it settles without wobbling about.
const STIFFNESS: f32 = 240.0;
const ZETA: f32 = 0.86;
/// The second axis follows the first this late: height first on the way in, width first on
/// the way out, so the drop pulls into a teardrop before it spreads.
const AXIS_LAG: f32 = 0.032;
/// Orange, as alarm clocks and timers are.
const ALARM_ORANGE: u32 = 0xFF_FF9F0A;
/// The Timer's green, as its tile in the Calendar's sidebar.
const TIMER_GREEN: u32 = 0xFF_34C759;

/// What part of a banner is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Button(usize),
    Body,
}

/// A banner's parts at full size, in its window's physical pixels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BannerLayout {
    pub scale: f32,
    /// The window, card and margin.
    pub width: i32,
    pub height: i32,
    pub card: RectF,
    pub icon: RectF,
    pub title: RectF,
    pub detail: RectF,
    pub buttons: Vec<RectF>,
}

impl BannerLayout {
    pub(crate) fn new(scale: f32, buttons: usize) -> Self {
        let s = scale;
        let margin = (MARGIN * s).round();
        let card = RectF::new(
            margin,
            margin,
            (CARD_WIDTH * s).round(),
            (CARD_HEIGHT * s).round(),
        );
        let pad = (PAD * s).round();
        let icon = RectF::new(card.x + pad, card.y + pad, ICON * s, ICON * s);
        let text_x = icon.x + icon.width + 12.0 * s;
        let text_w = (card.x + card.width - pad - text_x).max(1.0);
        let title = RectF::new(text_x, card.y + pad - s, text_w, 21.0 * s);
        let detail = RectF::new(text_x, title.y + title.height, text_w, 19.0 * s);
        let count = buttons.max(1);
        let gap = BUTTON_GAP * s;
        let row_y = card.y + card.height - pad - BUTTON_HEIGHT * s;
        let button_w = (card.width - pad * 2.0 - gap * (count - 1) as f32) / count as f32;
        let buttons = (0..count)
            .map(|i| {
                RectF::new(
                    (card.x + pad + i as f32 * (button_w + gap)).round(),
                    row_y.round(),
                    button_w.round(),
                    (BUTTON_HEIGHT * s).round(),
                )
            })
            .collect();
        Self {
            scale,
            width: (card.width + margin * 2.0) as i32,
            height: (card.height + margin * 2.0) as i32,
            card,
            icon,
            title,
            detail,
            buttons,
        }
    }

    /// What is at (`x`, `y`) in the window, if the card is there.
    pub(crate) fn hit(&self, x: f32, y: f32) -> Option<Part> {
        if !contains(self.card, x, y) {
            return None;
        }
        Some(
            self.buttons
                .iter()
                .position(|&button| contains(button, x, y))
                .map_or(Part::Body, Part::Button),
        )
    }
}

fn contains(rect: RectF, x: f32, y: f32) -> bool {
    x >= rect.x && y >= rect.y && x < rect.x + rect.width && y < rect.y + rect.height
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The glass's shape on its way in and out: `tall` and `wide` run from 0 (the drop) to 1 (the
/// card), each on its own spring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Morph {
    tall: f32,
    tall_v: f32,
    wide: f32,
    wide_v: f32,
    target: f32,
    /// Seconds before the following axis starts after the leading one.
    lag: f32,
}

impl Morph {
    /// A drop at the corner, about to grow into the card.
    pub(crate) fn opening() -> Self {
        Self {
            tall: 0.0,
            tall_v: 0.0,
            wide: 0.0,
            wide_v: 0.0,
            target: 1.0,
            lag: AXIS_LAG,
        }
    }

    /// The whole card, at rest (reduced motion, and tests).
    pub(crate) fn opened() -> Self {
        Self {
            tall: 1.0,
            wide: 1.0,
            lag: 0.0,
            ..Self::opening()
        }
    }

    pub(crate) fn close(&mut self) {
        if self.target != 0.0 {
            self.target = 0.0;
            self.lag = AXIS_LAG;
        }
    }

    pub(crate) fn closing(&self) -> bool {
        self.target == 0.0
    }

    /// Gone: back to a drop and faded out, on both axes.
    pub(crate) fn closed(&self) -> bool {
        self.closing() && self.tall.max(self.wide) < 0.03
    }

    pub(crate) fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        let opening = self.target > 0.5;
        // Height leads on the way in, width on the way out.
        let (lead, lead_v, follow, follow_v) = if opening {
            (
                &mut self.tall,
                &mut self.tall_v,
                &mut self.wide,
                &mut self.wide_v,
            )
        } else {
            (
                &mut self.wide,
                &mut self.wide_v,
                &mut self.tall,
                &mut self.tall_v,
            )
        };
        spring(lead, lead_v, self.target, STIFFNESS, ZETA, dt);
        if self.lag > 0.0 {
            self.lag -= dt;
        } else {
            spring(follow, follow_v, self.target, STIFFNESS, ZETA, dt);
        }
    }

    pub(crate) fn settled(&self) -> bool {
        let near = |x: f32, v: f32| (x - self.target).abs() < 0.002 && v.abs() < 0.02;
        self.lag <= 0.0 && near(self.tall, self.tall_v) && near(self.wide, self.wide_v)
    }

    /// Snaps to where it is going.
    pub(crate) fn finish(&mut self) {
        self.tall = self.target;
        self.wide = self.target;
        self.tall_v = 0.0;
        self.wide_v = 0.0;
        self.lag = 0.0;
    }

    /// The glass now, and its corner radius: anchored at the card's top right corner, and
    /// thinner while it overshoots in width (narrower in height), as a liquid keeps its volume.
    pub(crate) fn shape(&self, card: RectF, scale: f32) -> (RectF, f32) {
        let drop = DROP * scale;
        let (tall, wide) = (self.tall.clamp(0.0, 1.08), self.wide.clamp(0.0, 1.08));
        let mut width = drop + (card.width - drop) * wide;
        let mut height = drop + (card.height - drop) * tall;
        height -= (wide - 1.0).max(0.0) * card.height * 0.28;
        width -= (tall - 1.0).max(0.0) * card.width * 0.12;
        let (width, height) = (width.max(2.0), height.max(2.0));
        let rect = RectF::new(card.x + card.width - width, card.y, width, height);
        let radius = (RADIUS * scale).min(height * 0.5).min(width * 0.5);
        (rect, radius)
    }

    /// How much the words and buttons show: they come once the glass is nearly the card.
    pub(crate) fn content(&self) -> f32 {
        smoothstep(0.6, 0.98, self.tall.min(self.wide))
    }

    /// How much the glass itself shows: the drop fades in as it forms and out as it goes.
    pub(crate) fn opacity(&self) -> f32 {
        smoothstep(0.0, 0.3, self.tall.max(self.wide))
    }
}

/// A spring that carries a banner to its place in the stack (physical pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Glide {
    pub at: f32,
    velocity: f32,
    pub target: f32,
}

impl Glide {
    pub(crate) const fn at(position: f32) -> Self {
        Self {
            at: position,
            velocity: 0.0,
            target: position,
        }
    }

    pub(crate) fn step(&mut self, dt: f32) {
        spring(
            &mut self.at,
            &mut self.velocity,
            self.target,
            STIFFNESS,
            ZETA,
            dt.clamp(0.0, 0.05),
        );
        if self.settled() {
            self.at = self.target;
            self.velocity = 0.0;
        }
    }

    pub(crate) fn settled(&self) -> bool {
        (self.at - self.target).abs() < 0.3 && self.velocity.abs() < 2.0
    }
}

/// Where the card `slot` places down the stack (0 is the newest, on top) sits, as the top of
/// its window: `top` is where the first card's glass starts.
pub(crate) fn slot_top(top: f32, slot: usize, scale: f32) -> f32 {
    let margin = (MARGIN * scale).round();
    top - margin + slot as f32 * ((CARD_HEIGHT * scale).round() + GAP * scale)
}

/// The colours a banner is painted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BannerLook {
    pub dark: bool,
    /// Straight ARGB.
    pub accent: u32,
    /// The overlay paints the glass's shadow, a veil and its rim: the system's plain blur
    /// behind it has none of its own (the Dock's glass shader draws them).
    pub paints_glass: bool,
}

/// What the pointer is doing to the banner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Pointer {
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
}

/// Calls `each` with the index and coverage of every pixel the glass covers at all.
fn covered(width: usize, height: usize, glass: RectF, r: f32, mut each: impl FnMut(usize, f32)) {
    let x0 = (glass.x - 1.0).floor().max(0.0) as usize;
    let y0 = (glass.y - 1.0).floor().max(0.0) as usize;
    let x1 = ((glass.x + glass.width + 1.0).ceil().max(0.0) as usize).min(width);
    let y1 = ((glass.y + glass.height + 1.0).ceil().max(0.0) as usize).min(height);
    for y in y0..y1 {
        for x in x0..x1 {
            let (distance, _, _) = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, glass, r);
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                each(y * width + x, coverage);
            }
        }
    }
}

/// Paints where the glass is: premultiplied white, its alpha the glass's coverage.
pub(crate) fn paint_mask(pixels: &mut [u32], width: usize, height: usize, glass: RectF, r: f32) {
    pixels.fill(0);
    covered(width, height, glass, r, |i, coverage| {
        let a = (coverage * 255.0).round() as u32;
        pixels[i] = (a << 24) | (a << 16) | (a << 8) | a;
    });
}

/// Takes away, by the glass's coverage, what was painted where the glass is: its shadow is
/// painted over it and must stay outside.
fn erase_glass(pixels: &mut [u32], width: usize, glass: RectF, r: f32) {
    let height = pixels.len() / width.max(1);
    covered(width, height, glass, r, |i, coverage| {
        let keep = 1.0 - coverage;
        let px = pixels[i];
        pixels[i] = [24u32, 16, 8, 0].into_iter().fold(0, |out, shift| {
            let c = ((px >> shift) & 0xFF) as f32 * keep;
            out | ((c.round() as u32) << shift)
        });
    });
}

/// Everything over the glass: as the glass reaches the card, the icon, the words and the
/// buttons; and over a plain blur (`BannerLook::paints_glass`), its shadow, a veil and the rim.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_overlay(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    layout: &BannerLayout,
    morph: &Morph,
    alert: &Alert,
    strings: &CalendarStrings,
    look: BannerLook,
    pointer: Pointer,
) {
    canvas.pixels.fill(0);
    let s = layout.scale;
    let (glass, radius) = morph.shape(layout.card, s);
    let shown = morph.opacity();
    if shown <= 0.0 {
        return;
    }
    let dark = look.dark;
    if look.paints_glass {
        paint_plain_glass(canvas, layout, glass, radius, dark, shown);
    }

    let content = morph.content();
    if content <= 0.0 {
        return;
    }
    let mut inside = canvas.with_clip(ClipRect::from_rect_f(glass));
    let canvas = &mut inside;
    let fade = |argb: u32| with_alpha(argb, content);
    let (primary, secondary) = if dark {
        (0xF2_FFFFFF, 0xA6_EBEBF5)
    } else {
        (0xF2_1D1D1F, 0x9E_3C3C43)
    };

    // The icon: a rounded tile in the event's colour, orange for alarms and timers.
    let tile = alert.color.unwrap_or(match alert.kind {
        AlertKind::Timer => TIMER_GREEN,
        _ => ALARM_ORANGE,
    }) | 0xFF00_0000;
    let icon = layout.icon;
    canvas.fill_rounded_rect(icon, 11.0 * s, fade(tile));
    let glyph = match alert.kind {
        AlertKind::Alarm => Glyph::Alarm,
        AlertKind::Timer => Glyph::Timer,
        AlertKind::Reminder => Glyph::Calendar,
    };
    let side = (icon.width * 0.62).round().clamp(8.0, 64.0) as u32;
    let mask = glyph_mask(glyph, side);
    let side = side.clamp(8, 64) as usize;
    canvas.blit_alpha_mask(
        &mask,
        side,
        side,
        (icon.center_x() - side as f32 * 0.5).round() as i32,
        (icon.center_y() - side as f32 * 0.5).round() as i32,
        fade(0xFF_FFFFFF),
    );

    text.draw_text_in_rect(
        canvas,
        &alert.title,
        layout.title,
        FontFace::Semibold,
        14.5 * s,
        fade(primary),
    );
    text.draw_text_in_rect(
        canvas,
        &alert.detail,
        layout.detail,
        FontFace::Regular,
        12.5 * s,
        fade(secondary),
    );

    let last = alert.actions.len().saturating_sub(1);
    for (i, (&action, &rect)) in alert.actions.iter().zip(&layout.buttons).enumerate() {
        // The last button is the main one, unless it is the only one and only closes.
        let main = i == last && !(alert.actions.len() == 1 && action == AlertAction::Close);
        let hovered = pointer.hover == Some(Part::Button(i));
        let pressed = hovered && pointer.pressed == Some(Part::Button(i));
        let r = rect.height * 0.5;
        let (fill, label) = if main {
            let fill = match (pressed, hovered) {
                (true, _) => with_alpha(look.accent | 0xFF00_0000, 0.78),
                (false, true) => with_alpha(look.accent | 0xFF00_0000, 0.92),
                _ => look.accent | 0xFF00_0000,
            };
            (fill, 0xFF_FFFFFF)
        } else {
            let fill = match (dark, pressed, hovered) {
                (true, true, _) => 0x14_FFFFFF,
                (true, false, true) => 0x30_FFFFFF,
                (true, false, false) => 0x22_FFFFFF,
                (false, true, _) => 0x78_E5E5EA,
                (false, false, true) => 0xE4_FFFFFF,
                (false, false, false) => 0xBC_FFFFFF,
            };
            (fill, primary)
        };
        // A soft halo lifts each button off the glass, which may be as white as it is.
        let halo = if dark { 0x40_000000 } else { 0x22_000000 };
        canvas.draw_rounded_shadow(rect, r, 5.0 * s, 0.0, fade(halo));
        canvas.fill_rounded_rect(rect, r, fade(fill));
        let (top, bottom) = if dark {
            (0x40_FFFFFF, 0x10_FFFFFF)
        } else {
            (0xD0_FFFFFF, 0x30_FFFFFF)
        };
        canvas.stroke_rounded_rect_specular(rect, r, fade(top), fade(bottom));
        text.draw_text_centered(
            canvas,
            action.label(strings),
            rect,
            FontFace::Semibold,
            13.0 * s,
            fade(label),
        );
    }
}

/// What the system's plain blur lacks: a shadow under the glass, a veil for the words, a rim.
fn paint_plain_glass(
    canvas: &mut Canvas<'_>,
    layout: &BannerLayout,
    glass: RectF,
    radius: f32,
    dark: bool,
    shown: f32,
) {
    let s = layout.scale;
    let shadow = if dark { 0x6A_000000 } else { 0x3A_000000 };
    // The primitive leaves its rectangle's inside empty: pushing it down would leave an
    // unshaded strip under the glass, so its top comes down instead.
    let drop = (7.0 * s).min(glass.height * 0.5);
    let low = RectF::new(glass.x, glass.y + drop, glass.width, glass.height - drop);
    canvas.draw_rounded_shadow(
        low,
        radius,
        20.0 * s,
        drop.min(2.0),
        with_alpha(shadow, shown),
    );
    erase_glass(canvas.pixels, layout.width as usize, glass, radius);
    let veil = if dark { 0x22_1C1C1E } else { 0x2E_FFFFFF };
    canvas.fill_rounded_rect(glass, radius, with_alpha(veil, shown));
    let (rim_top, rim_bottom) = if dark {
        (0x58_FFFFFF, 0x1C_FFFFFF)
    } else {
        (0xC8_FFFFFF, 0x40_FFFFFF)
    };
    canvas.stroke_rounded_rect_specular(
        glass,
        radius,
        with_alpha(rim_top, shown),
        with_alpha(rim_bottom, shown),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use shell_core::Language;
    use shell_core::calendar::{AlertSound, Date, Due, DueKind, DueTime, calendar_strings};
    use shell_ports::FontSourcePort;

    fn alert(actions: Vec<AlertAction>) -> Alert {
        Alert {
            due: Due {
                kind: DueKind::Alarm(1),
                time: DueTime::Local(Date::new(2026, 12, 7).at(7, 0)),
            },
            kind: AlertKind::Alarm,
            item: 1,
            title: "Academia".into(),
            detail: "07:00".into(),
            sound: AlertSound::Ring(1),
            late: false,
            color: None,
            actions,
            date: None,
        }
    }

    /// Renders banners offscreen to PNGs for visual review, the glass stood in for by a tinted
    /// gradient (no window is created):
    /// `MAKO_ALERT_SNAPSHOT_DIR=<dir> cargo test -p platform-windows alert_banner_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn alert_banner_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_ALERT_SNAPSHOT_DIR").map(std::path::PathBuf::from)
        else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let fonts = Win32FontSource.load_ui_fonts();
        let mut text = TextEngine::from_system_fonts(&fonts);
        let strings = calendar_strings(Language::PtBr);
        let mut reminder = alert(vec![AlertAction::Close, AlertAction::Open]);
        reminder.kind = AlertKind::Reminder;
        reminder.title = "Dentista".into();
        reminder.detail = "Em 15 min · 15:30 – 16:15".into();
        reminder.color = Some(0xFF_0A84FF);
        reminder.sound = AlertSound::Chime;
        let mut timer = alert(vec![AlertAction::Restart, AlertAction::Stop]);
        timer.kind = AlertKind::Timer;
        timer.title = "Macarrão".into();
        timer.detail = "Terminou · 10 min".into();
        let ring = alert(vec![AlertAction::Snooze, AlertAction::Stop]);
        let mut growing = Morph::opening();
        for _ in 0..7 {
            growing.step(1.0 / 120.0);
        }
        for (name, dark, scale, alert, morph, pointer) in [
            (
                "light-alarm",
                false,
                1.0f32,
                &ring,
                Morph::opened(),
                Pointer::default(),
            ),
            (
                "dark-alarm-hover-1.5x",
                true,
                1.5,
                &ring,
                Morph::opened(),
                Pointer {
                    hover: Some(Part::Button(1)),
                    pressed: None,
                },
            ),
            (
                "light-reminder",
                false,
                1.0,
                &reminder,
                Morph::opened(),
                Pointer::default(),
            ),
            (
                "dark-timer",
                true,
                1.0,
                &timer,
                Morph::opened(),
                Pointer::default(),
            ),
            (
                "light-alarm-growing",
                false,
                1.0,
                &ring,
                growing,
                Pointer::default(),
            ),
        ] {
            let layout = BannerLayout::new(scale, alert.actions.len());
            let (w, h) = (layout.width as usize, layout.height as usize);
            let (glass, radius) = morph.shape(layout.card, scale);
            let mut mask = vec![0u32; w * h];
            paint_mask(&mut mask, w, h, glass, radius);
            let mut overlay = vec![0u32; w * h];
            paint_overlay(
                &mut Canvas::new(&mut overlay, w, h),
                &mut text,
                &layout,
                &morph,
                alert,
                strings,
                BannerLook {
                    dark,
                    accent: 0xFF_0A84FF,
                    paints_glass: true,
                },
                pointer,
            );
            // The host backdrop's tint, as `AlertService` sets it.
            let (tint, tint_a): ([f32; 3], f32) = if dark {
                ([0.105, 0.112, 0.132], 0.52)
            } else {
                ([0.97, 0.982, 0.996], 0.62)
            };
            let mut rgb = Vec::with_capacity(w * h * 3);
            for y in 0..h {
                for x in 0..w {
                    let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                    // A stand-in desktop: the screen behind the banner.
                    let base: [f32; 3] = if dark {
                        [40.0 + 60.0 * u, 50.0 + 30.0 * v, 90.0 + 40.0 * (1.0 - u)]
                    } else {
                        [150.0 + 80.0 * u, 170.0 + 50.0 * v, 210.0 + 40.0 * (1.0 - u)]
                    };
                    let coverage = (mask[y * w + x] >> 24) as f32 / 255.0;
                    let px = overlay[y * w + x];
                    let a = (px >> 24) as f32 / 255.0;
                    for (i, shift) in [16u32, 8, 0].into_iter().enumerate() {
                        let glassy = base[i] * (1.0 - tint_a) + tint[i] * 255.0 * tint_a;
                        let under = base[i] + (glassy - base[i]) * coverage;
                        let c = ((px >> shift) & 0xFF) as f32 + under * (1.0 - a);
                        rgb.push(c.round().clamp(0.0, 255.0) as u8);
                    }
                }
            }
            std::fs::write(
                dir.join(format!("banner-{name}.png")),
                crate::test_png::encode_png(w as u32, h as u32, &rgb),
            )
            .unwrap();
        }
    }

    #[test]
    fn the_parts_sit_inside_the_card_and_the_buttons_share_its_width() {
        for scale in [1.0, 1.5, 2.0] {
            for count in 1..=2 {
                let layout = BannerLayout::new(scale, count);
                let card = layout.card;
                assert_eq!(layout.buttons.len(), count);
                for part in [layout.icon, layout.title, layout.detail]
                    .iter()
                    .chain(&layout.buttons)
                {
                    assert!(part.x >= card.x && part.x + part.width <= card.x + card.width + 0.5);
                    assert!(part.y >= card.y && part.y + part.height <= card.y + card.height + 0.5);
                }
                // The words end above the buttons.
                assert!(layout.detail.y + layout.detail.height <= layout.buttons[0].y);
                let first = layout.buttons[0];
                let last = layout.buttons[count - 1];
                let spread = last.x + last.width - first.x;
                assert!((spread - (card.width - 2.0 * (PAD * scale).round())).abs() <= 2.0);
                assert_eq!(
                    layout.hit(first.center_x(), first.center_y()),
                    Some(Part::Button(0))
                );
                assert_eq!(
                    layout.hit(layout.title.x, layout.title.y + 2.0),
                    Some(Part::Body)
                );
                assert_eq!(layout.hit(1.0, 1.0), None, "the margin is not the card");
                assert_eq!(layout.width as f32, card.width + 2.0 * card.x);
            }
        }
    }

    #[test]
    fn the_glass_grows_from_a_drop_settles_and_goes_back() {
        let card = BannerLayout::new(1.5, 2).card;
        let mut morph = Morph::opening();
        let (drop, _) = morph.shape(card, 1.5);
        assert!(drop.width < card.width * 0.25 && drop.height < card.height * 0.6);
        assert_eq!(
            drop.x + drop.width,
            card.x + card.width,
            "anchored at the corner"
        );
        assert_eq!(morph.content(), 0.0);
        // Height first: a teardrop before it spreads.
        for _ in 0..4 {
            morph.step(1.0 / 120.0);
        }
        let (early, _) = morph.shape(card, 1.5);
        assert!(early.height / card.height > early.width / card.width);
        let mut frames = 0;
        while !morph.settled() {
            morph.step(1.0 / 120.0);
            frames += 1;
            let (glass, radius) = morph.shape(card, 1.5);
            let window = BannerLayout::new(1.5, 2);
            assert!(glass.x >= 0.0 && glass.y + glass.height <= window.height as f32);
            assert!(radius <= glass.height * 0.5 + 0.01);
            assert!(frames < 240, "settles in under two seconds");
        }
        assert!(frames < 90, "settles in {frames} frames");
        assert_eq!(morph.content(), 1.0);
        let (full, _) = morph.shape(card, 1.5);
        assert!((full.width - card.width).abs() < 1.0 && (full.height - card.height).abs() < 1.0);
        morph.close();
        assert!(morph.closing() && !morph.closed());
        let mut frames = 0;
        while !morph.closed() {
            morph.step(1.0 / 120.0);
            frames += 1;
            assert!(frames < 240);
        }
        assert!(morph.opacity() < 0.05);
    }

    #[test]
    fn a_banner_glides_to_its_place_and_stops() {
        let mut glide = Glide::at(slot_top(40.0, 0, 1.0));
        glide.target = slot_top(40.0, 1, 1.0);
        assert_eq!(glide.target - glide.at, CARD_HEIGHT + GAP);
        let mut frames = 0;
        while !glide.settled() {
            glide.step(1.0 / 120.0);
            frames += 1;
            assert!(frames < 240);
        }
        assert_eq!(glide.at, glide.target);
    }

    #[test]
    fn the_mask_covers_the_glass_and_the_overlay_paints_words_and_buttons() {
        let layout = BannerLayout::new(1.5, 2);
        let (w, h) = (layout.width as usize, layout.height as usize);
        let morph = Morph::opened();
        let (glass, radius) = morph.shape(layout.card, 1.5);
        let mut mask = vec![0u32; w * h];
        paint_mask(&mut mask, w, h, glass, radius);
        let at = |pixels: &[u32], x: f32, y: f32| pixels[y as usize * w + x as usize];
        assert_eq!(at(&mask, glass.center_x(), glass.center_y()), 0xFFFF_FFFF);
        assert_eq!(at(&mask, 2.0, 2.0), 0, "no glass in the margin");
        assert_eq!(at(&mask, glass.x + 1.0, glass.y + 1.0), 0, "rounded corner");

        let fonts = Win32FontSource.load_ui_fonts();
        let mut text = TextEngine::from_system_fonts(&fonts);
        let strings = calendar_strings(Language::PtBr);
        let alert = alert(vec![AlertAction::Snooze, AlertAction::Stop]);
        let mut overlay = vec![0u32; w * h];
        for dark in [false, true] {
            let look = BannerLook {
                dark,
                accent: 0xFF_0A84FF,
                paints_glass: true,
            };
            let mut canvas = Canvas::new(&mut overlay, w, h);
            paint_overlay(
                &mut canvas,
                &mut text,
                &layout,
                &morph,
                &alert,
                strings,
                look,
                Pointer::default(),
            );
            let main = layout.buttons[1];
            let px = at(&overlay, main.x + main.width * 0.15, main.center_y());
            assert!(
                px >> 24 == 0xFF && px & 0xFF > 0xC0,
                "the main button is the accent"
            );
            let shadow = at(&overlay, glass.center_x(), glass.y + glass.height + 8.0);
            assert!(shadow >> 24 > 0, "a shadow under the card");
            let title_ink = (layout.title.y as usize
                ..(layout.title.y + layout.title.height) as usize)
                .flat_map(|y| {
                    let row = y * w;
                    (layout.title.x as usize..(layout.title.x + 60.0) as usize)
                        .map(move |x| row + x)
                })
                .filter(|&i| overlay[i] >> 24 > 0x80)
                .count();
            assert!(title_ink > 20, "the title is drawn");
        }
        // Before the glass is the card, no words.
        let mut canvas = Canvas::new(&mut overlay, w, h);
        paint_overlay(
            &mut canvas,
            &mut text,
            &layout,
            &Morph::opening(),
            &alert,
            strings,
            BannerLook {
                dark: false,
                accent: 0xFF_0A84FF,
                paints_glass: true,
            },
            Pointer::default(),
        );
        let main = layout.buttons[1];
        assert_eq!(at(&overlay, main.center_x(), main.center_y()) >> 24, 0);
    }
}
