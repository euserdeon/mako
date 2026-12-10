//! One alert banner, off screen: where its parts are, how it slides in from the screen's right
//! edge and back out, and how it is painted: the overlay (words and buttons, and, over the
//! system's plain blur, a shadow and a rim) and the mask (where that blur shows). The Dock's own
//! glass shader shades, lights and shadows the glass itself. No window in here.

use finder_render::primitives::{Canvas, ClipRect};
use finder_render::text::{FontFace, TextEngine};
use shell_core::calendar::{Alert, AlertAction, AlertKind, CalendarStrings};
use shell_ui::RectF;

use crate::app_kit::paint::{rounded_rect_sdf, with_alpha};
use crate::app_kit::spring;
use crate::calendar::glyphs::{Glyph, mask as glyph_mask};

/// The card, in DIPs.
pub(crate) const CARD_WIDTH: f32 = 356.0;
pub(crate) const CARD_HEIGHT: f32 = 114.0;
const RADIUS: f32 = 22.0;
/// Room around the card in its window, for the shadow.
pub(crate) const MARGIN: f32 = 24.0;
/// Between two cards of the stack, and between the stack and the screen's edges.
pub(crate) const GAP: f32 = 10.0;
const PAD: f32 = 14.0;
const ICON: f32 = 40.0;
const BUTTON_HEIGHT: f32 = 30.0;
const BUTTON_GAP: f32 = 8.0;
/// A banner gliding down the stack: it settles without wobbling about.
const STIFFNESS: f32 = 240.0;
const ZETA: f32 = 0.86;
/// The slide in and out: quick, and it stops where it goes without passing it.
const SLIDE_STIFFNESS: f32 = 260.0;
const SLIDE_ZETA: f32 = 1.0;
/// Where a leaving card heads, past the edge it leaves by: its spring slows down near the end,
/// which is then out of sight.
const SLIDE_OUT: f32 = -0.5;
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

    /// The same card `dx` pixels further right in the same window.
    pub(crate) fn slid(&self, dx: f32) -> Self {
        let slid = |rect: RectF| RectF::new(rect.x + dx, rect.y, rect.width, rect.height);
        Self {
            card: slid(self.card),
            icon: slid(self.icon),
            title: slid(self.title),
            detail: slid(self.detail),
            buttons: self.buttons.iter().copied().map(slid).collect(),
            ..*self
        }
    }

    /// The card's corner radius.
    pub(crate) fn radius(&self) -> f32 {
        RADIUS * self.scale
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

/// The card's way in from the screen's right edge and back out by it, whole all along: `at` runs
/// from 0 (just out of sight) to 1 (at its place).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Slide {
    at: f32,
    velocity: f32,
    target: f32,
}

impl Slide {
    /// Out of sight, about to come in.
    pub(crate) fn opening() -> Self {
        Self {
            at: 0.0,
            velocity: 0.0,
            target: 1.0,
        }
    }

    /// At its place, at rest (reduced motion, and tests).
    pub(crate) fn opened() -> Self {
        Self {
            at: 1.0,
            ..Self::opening()
        }
    }

    pub(crate) fn close(&mut self) {
        self.target = SLIDE_OUT;
    }

    pub(crate) fn closing(&self) -> bool {
        self.target <= 0.0
    }

    /// Gone: out of sight again.
    pub(crate) fn closed(&self) -> bool {
        self.closing() && self.at <= 0.0
    }

    pub(crate) fn step(&mut self, dt: f32) {
        spring(
            &mut self.at,
            &mut self.velocity,
            self.target,
            SLIDE_STIFFNESS,
            SLIDE_ZETA,
            dt.clamp(0.0, 0.05),
        );
        if (self.at - self.target).abs() < 0.001 && self.velocity.abs() < 0.02 {
            self.finish();
        }
    }

    pub(crate) fn settled(&self) -> bool {
        self.at == self.target && self.velocity == 0.0
    }

    /// Snaps to where it is going.
    pub(crate) fn finish(&mut self) {
        self.at = self.target;
        self.velocity = 0.0;
    }

    /// How far right of its place the card is, in whole pixels so its words stay sharp: at
    /// most out of its window, which ends at the screen's edge but for the shadow's room.
    pub(crate) fn offset(&self, layout: &BannerLayout) -> f32 {
        let way = layout.width as f32 - layout.card.x;
        (way * (1.0 - self.at).clamp(0.0, 1.0)).round()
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

/// Everything over the glass: the icon, the words and the buttons; and over a plain blur (`BannerLook::paints_glass`), its shadow, a veil and the rim.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_overlay(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    layout: &BannerLayout,
    alert: &Alert,
    strings: &CalendarStrings,
    look: BannerLook,
    pointer: Pointer,
) {
    canvas.pixels.fill(0);
    let s = layout.scale;
    let dark = look.dark;
    if look.paints_glass {
        paint_plain_glass(canvas, layout, dark);
    }
    let mut inside = canvas.with_clip(ClipRect::from_rect_f(layout.card));
    let canvas = &mut inside;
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
    canvas.fill_rounded_rect(icon, 11.0 * s, tile);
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
        0xFF_FFFFFF,
    );

    text.draw_text_in_rect(
        canvas,
        &alert.title,
        layout.title,
        FontFace::Semibold,
        14.5 * s,
        primary,
    );
    text.draw_text_in_rect(
        canvas,
        &alert.detail,
        layout.detail,
        FontFace::Regular,
        12.5 * s,
        secondary,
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
        canvas.draw_rounded_shadow(rect, r, 5.0 * s, 0.0, halo);
        canvas.fill_rounded_rect(rect, r, fill);
        let (top, bottom) = if dark {
            (0x40_FFFFFF, 0x10_FFFFFF)
        } else {
            (0xD0_FFFFFF, 0x30_FFFFFF)
        };
        canvas.stroke_rounded_rect_specular(rect, r, top, bottom);
        text.draw_text_centered(
            canvas,
            action.label(strings),
            rect,
            FontFace::Semibold,
            13.0 * s,
            label,
        );
    }
}

/// What the system's plain blur lacks: a shadow under the glass, a veil for the words, a rim.
fn paint_plain_glass(canvas: &mut Canvas<'_>, layout: &BannerLayout, dark: bool) {
    let s = layout.scale;
    let (glass, radius) = (layout.card, layout.radius());
    let shadow = if dark { 0x6A_000000 } else { 0x3A_000000 };
    // The primitive leaves its rectangle's inside empty: pushing it down would leave an
    // unshaded strip under the glass, so its top comes down instead.
    let drop = (7.0 * s).min(glass.height * 0.5);
    let low = RectF::new(glass.x, glass.y + drop, glass.width, glass.height - drop);
    canvas.draw_rounded_shadow(low, radius, 20.0 * s, drop.min(2.0), shadow);
    erase_glass(canvas.pixels, layout.width as usize, glass, radius);
    let veil = if dark { 0x22_1C1C1E } else { 0x2E_FFFFFF };
    canvas.fill_rounded_rect(glass, radius, veil);
    let (rim_top, rim_bottom) = if dark {
        (0x58_FFFFFF, 0x1C_FFFFFF)
    } else {
        (0xC8_FFFFFF, 0x40_FFFFFF)
    };
    canvas.stroke_rounded_rect_specular(glass, radius, rim_top, rim_bottom);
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
        let mut arriving = Slide::opening();
        for _ in 0..10 {
            arriving.step(1.0 / 120.0);
        }
        for (name, dark, scale, alert, slide, pointer) in [
            (
                "light-alarm",
                false,
                1.0f32,
                &ring,
                Slide::opened(),
                Pointer::default(),
            ),
            (
                "dark-alarm-hover-1.5x",
                true,
                1.5,
                &ring,
                Slide::opened(),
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
                Slide::opened(),
                Pointer::default(),
            ),
            (
                "dark-timer",
                true,
                1.0,
                &timer,
                Slide::opened(),
                Pointer::default(),
            ),
            (
                "light-alarm-sliding",
                false,
                1.0,
                &ring,
                arriving,
                Pointer::default(),
            ),
        ] {
            let layout = BannerLayout::new(scale, alert.actions.len());
            let (w, h) = (layout.width as usize, layout.height as usize);
            let layout = layout.slid(slide.offset(&layout));
            let mut mask = vec![0u32; w * h];
            paint_mask(&mut mask, w, h, layout.card, layout.radius());
            let mut overlay = vec![0u32; w * h];
            paint_overlay(
                &mut Canvas::new(&mut overlay, w, h),
                &mut text,
                &layout,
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
    fn a_banner_slides_in_whole_from_the_edge_stops_and_slides_back_out() {
        for scale in [1.0, 1.5, 2.0] {
            let layout = BannerLayout::new(scale, 2);
            let mut slide = Slide::opening();
            let out = layout.slid(slide.offset(&layout));
            assert!(out.card.x >= layout.width as f32, "it starts out of sight");
            let mut last = slide.offset(&layout);
            let mut frames = 0;
            while !slide.settled() {
                slide.step(1.0 / 120.0);
                frames += 1;
                assert!(frames < 90, "in well under a second");
                let dx = slide.offset(&layout);
                assert!(
                    dx <= last && dx >= 0.0,
                    "leftwards only, never past its place"
                );
                last = dx;
                let now = layout.slid(dx);
                assert_eq!(
                    (now.card.y, now.card.width, now.card.height),
                    (layout.card.y, layout.card.width, layout.card.height),
                    "the card keeps its shape"
                );
                // Its parts go with it.
                assert_eq!(
                    now.buttons[1].x - now.card.x,
                    layout.buttons[1].x - layout.card.x
                );
                assert_eq!(now.title.x - now.card.x, layout.title.x - layout.card.x);
            }
            assert_eq!(slide.offset(&layout), 0.0);
            assert_eq!(layout.slid(0.0), layout);

            slide.close();
            assert!(slide.closing() && !slide.closed());
            let mut frames = 0;
            while !slide.closed() {
                slide.step(1.0 / 120.0);
                frames += 1;
                assert!(frames < 40, "gone in a third of a second");
            }
            let gone = layout.slid(slide.offset(&layout));
            assert!(gone.card.x >= layout.width as f32);
        }
        let mut still = Slide::opened();
        assert!(still.settled());
        still.close();
        still.finish();
        assert!(still.closed(), "without motion it goes at once");
    }

    #[test]
    fn a_banner_still_sliding_is_hit_where_it_is() {
        let layout = BannerLayout::new(1.0, 2);
        let button = layout.buttons[0];
        let slid = layout.slid(100.0);
        assert_eq!(
            slid.hit(button.center_x() + 100.0, button.center_y()),
            Some(Part::Button(0))
        );
        assert_eq!(slid.hit(layout.card.x + 50.0, layout.card.y + 50.0), None);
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
        let (glass, radius) = (layout.card, layout.radius());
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
        // Out of sight, nothing of it is left in the window.
        let mut canvas = Canvas::new(&mut overlay, w, h);
        paint_overlay(
            &mut canvas,
            &mut text,
            &layout.slid(Slide::opening().offset(&layout)),
            &alert,
            strings,
            BannerLook {
                dark: false,
                accent: 0xFF_0A84FF,
                paints_glass: false,
            },
            Pointer::default(),
        );
        assert!(overlay.iter().all(|&px| px == 0));
    }
}
