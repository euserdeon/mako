//! Liquid Glass buttons: a rounded pane of glass that lifts under the pointer, swells like a
//! drop when pressed and bounces when it turns on or off, on springs that settle and stop.

use std::time::Instant;

use finder_render::primitives::Canvas;
use shell_core::GlassProfile;
use shell_ui::RectF;

use super::glass::{glass_panel, glass_rim};
use super::paint::{drop_shadow, mix_argb as mix, with_alpha};
use super::palette::Palette;
use super::spring;

/// What a button is for, which sets the colour its glass is tinted with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ButtonTone {
    /// Clear glass: Cancel, Today, a chooser, a day that is off.
    Plain,
    /// Glass filled with the accent colour: Save, a day that is on.
    Prominent,
    /// Glass with a red cast: Delete.
    Destructive,
    /// Glass with a cast of a colour of its own: green for Start, orange for Pause. The
    /// colour's alpha is how much of it there is (none is clear glass), so a cast can fade in.
    Tinted(u32),
}

/// Where a button's springs are this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ButtonMotion {
    /// 0 = at rest, 1 = under the pointer.
    pub hover: f32,
    /// 0 = up, 1 = held down; it swings a little past 0 as it springs back.
    pub press: f32,
    /// A bounce that dies away: kicked when the button turns on or off, or is pressed from the
    /// keyboard.
    pub pop: f32,
}

/// How one button is drawn this frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ButtonLook {
    pub tone: ButtonTone,
    pub motion: ButtonMotion,
    /// Not available now: drawn faint and still.
    pub dimmed: bool,
}

/// The red of a destructive button, as on every Apple platform.
pub(crate) const fn destructive_red(dark: bool) -> u32 {
    if dark { 0xFF_FF453A } else { 0xFF_FF3B30 }
}

/// How much a button grows, in pixels each way, for `amount` (1 = a full press).
fn swell(rect: RectF, amount: f32, s: f32) -> (f32, f32) {
    let dw = (rect.width * 0.09).min(5.0 * s) * amount;
    let dh = (rect.height * 0.09).min(3.0 * s) * amount;
    (dw, dh)
}

/// Draws a Liquid Glass button over `rect` (corner `radius`; half the height for a capsule)
/// and returns where it was drawn, which grows while it is pressed: centre its label there.
/// The glass bends what is under it, more so while it is held; light gathers in it under the
/// pointer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_glass_button(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    look: ButtonLook,
    glass: GlassProfile,
    palette: &Palette,
    dark: bool,
    s: f32,
) -> RectF {
    let ButtonMotion { hover, press, pop } = if look.dimmed {
        ButtonMotion::default()
    } else {
        look.motion
    };
    let hover = hover.clamp(0.0, 1.0);
    let held = press.clamp(0.0, 1.2);
    // A press swells it; the spring back swings it a touch smaller; a pop bounces it.
    let (dw, dh) = swell(rect, press.clamp(-0.4, 1.2) + pop.clamp(-1.0, 1.5), s);
    let drawn = RectF::new(
        rect.x - dw,
        rect.y - dh,
        (rect.width + dw * 2.0).max(1.0),
        (rect.height + dh * 2.0).max(1.0),
    );
    let radius = (radius + dh.min(dw)).clamp(0.0, drawn.width.min(drawn.height) * 0.5);

    // A destructive button is glass with a red cast. `cast` is the colour of coloured glass and
    // `amount` how much of it there is (none on clear or accent glass).
    let tone = match look.tone {
        ButtonTone::Destructive => ButtonTone::Tinted(destructive_red(dark)),
        tone => tone,
    };
    let (cast, amount) = match tone {
        ButtonTone::Tinted(color) => (color | 0xFF00_0000, (color >> 24) as f32 / 255.0),
        _ => (0xFF_FFFFFF, 0.0),
    };
    let clear = mix(
        palette.glass_tint,
        if dark { 0x2E_FFFFFF } else { 0x8C_FFFFFF },
        hover,
    );
    let tint = match tone {
        ButtonTone::Prominent => {
            let base = with_alpha(palette.blue, if dark { 0.86 } else { 0.9 });
            let lit = with_alpha(palette.blue_hover, if dark { 0.9 } else { 0.94 });
            mix(base, lit, hover)
        }
        ButtonTone::Tinted(_) => {
            let strength = if dark {
                0.26 + 0.1 * hover
            } else {
                0.18 + 0.08 * hover
            };
            mix(clear, with_alpha(cast, strength), amount)
        }
        _ => clear,
    };
    let tint = if look.dimmed {
        with_alpha(tint, 0.55)
    } else {
        tint
    };

    // It floats a little higher under the pointer and settles into the page when held.
    let lift = (hover - held * 0.6).max(0.0);
    drop_shadow(
        canvas,
        drawn,
        radius,
        (4.0 + 3.0 * lift) * s,
        (1.0 + 1.0 * lift) * s,
        with_alpha(palette.panel_shadow, 0.75 + 0.25 * lift),
    );
    // Held, the glass thickens: it bends its surroundings harder and its rim catches more light.
    // Coloured glass keeps its colour out to its edge: it bends and lights its bevel less, so
    // the bevel does not pull the page's white into a ring around the colour.
    let mut profile = glass;
    profile.refraction_strength *= (1.0 + 0.7 * held) * (1.0 - 0.6 * amount);
    profile.rim_light_intensity *= (1.0 + 0.35 * hover + 0.5 * held) * (1.0 - 0.65 * amount);
    // Clear glass on a light page is near white already: lit fully, its bevel runs out to a
    // flat white band along its top, so it catches only a glint. Coloured glass keeps its
    // light in step with how much colour it has.
    let clear_on_light = !dark && tone != ButtonTone::Prominent;
    if clear_on_light {
        profile.rim_light_intensity *= 0.1 + 0.9 * amount;
    }
    glass_panel(canvas, drawn, radius, s, profile, tint);

    // Light gathers in the glass under the pointer, and more where it is held; coloured glass
    // deepens in its own colour.
    let glow = match tone {
        ButtonTone::Prominent => with_alpha(0xFF_FFFFFF, 0.04 * hover + 0.07 * held),
        ButtonTone::Tinted(_) if amount > 0.5 => with_alpha(cast, 0.05 * hover + 0.08 * held),
        _ if dark => with_alpha(0xFF_FFFFFF, 0.06 * hover + 0.1 * held),
        _ => with_alpha(palette.primary, 0.035 * hover + 0.06 * held),
    };
    if glow >> 24 != 0 {
        canvas.fill_rounded_rect(drawn, radius, glow);
    }
    // The rim: white on accent glass; on coloured glass, a lighter and a deeper shade of its
    // colour, never a white ring.
    let (rim, rim_low) = match tone {
        ButtonTone::Prominent => (
            with_alpha(0xFF_FFFFFF, 0.42 + 0.15 * hover),
            with_alpha(0xFF_000000, 0.1),
        ),
        _ => {
            let (top, low) = if dark {
                (
                    with_alpha(mix(cast, 0xFF_FFFFFF, 0.4), 0.5 + 0.15 * hover),
                    with_alpha(cast, 0.3),
                )
            } else {
                (
                    with_alpha(mix(cast, 0xFF_FFFFFF, 0.6), 0.6),
                    with_alpha(mix(cast, 0xFF_000000, 0.15), 0.3),
                )
            };
            (
                mix(palette.panel_rim, top, amount),
                mix(palette.panel_rim_low, low, amount),
            )
        }
    };
    // On clear glass over a light page the rim is a faint line, not a white edge.
    let rim = if clear_on_light {
        with_alpha(rim, 0.4 + 0.6 * amount)
    } else {
        rim
    };
    glass_rim(canvas, drawn, radius, rim, rim_low);
    drawn
}

/// The colour for a button's label: white on accent glass, red on a destructive one, a tinted
/// one's colour on it.
pub(crate) fn button_ink(tone: ButtonTone, palette: &Palette, dark: bool, dimmed: bool) -> u32 {
    let ink = match tone {
        ButtonTone::Plain => palette.primary,
        ButtonTone::Prominent => 0xFF_FFFFFF,
        ButtonTone::Destructive => destructive_red(dark),
        ButtonTone::Tinted(color) => color | 0xFF00_0000,
    };
    if dimmed { with_alpha(ink, 0.4) } else { ink }
}

/// One button's springs while it moves.
#[derive(Clone, Copy, Debug)]
struct Entry<K> {
    key: K,
    hover: f32,
    hover_v: f32,
    press: f32,
    press_v: f32,
    pop: f32,
    pop_v: f32,
}

/// The springs behind a window's buttons. Only buttons that are moving have springs; one at
/// rest is drawn from whether it is hovered or held, so a still window keeps none and asks
/// for no frames.
pub(crate) struct ButtonPhysics<K> {
    entries: Vec<Entry<K>>,
    hovered: Option<K>,
    pressed: Option<K>,
    last_step: Option<Instant>,
}

impl<K> Default for ButtonPhysics<K> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            hovered: None,
            pressed: None,
            last_step: None,
        }
    }
}

impl<K: Copy + PartialEq> ButtonPhysics<K> {
    /// The light comes up quickly and fades without swinging.
    const HOVER_STIFFNESS: f32 = 520.0;
    const HOVER_ZETA: f32 = 1.0;
    /// The press is firm going down and springs back with a little give.
    const PRESS_STIFFNESS: f32 = 900.0;
    const PRESS_ZETA: f32 = 0.6;
    /// A pop is a drop that wobbles twice and is still.
    const POP_STIFFNESS: f32 = 640.0;
    const POP_ZETA: f32 = 0.42;
    /// How hard a pop is kicked (its speed, per second).
    const POP_KICK: f32 = 11.0;
    const SETTLE: f32 = 0.004;

    fn targets(&self, key: K) -> (f32, f32) {
        (
            if self.hovered == Some(key) { 1.0 } else { 0.0 },
            if self.pressed == Some(key) { 1.0 } else { 0.0 },
        )
    }

    /// The springs of `key`, started from where it rests now.
    fn entry(&mut self, key: K) -> &mut Entry<K> {
        let index = match self.entries.iter().position(|entry| entry.key == key) {
            Some(index) => index,
            None => {
                let (hover, press) = self.targets(key);
                self.entries.push(Entry {
                    key,
                    hover,
                    hover_v: 0.0,
                    press,
                    press_v: 0.0,
                    pop: 0.0,
                    pop_v: 0.0,
                });
                self.entries.len() - 1
            }
        };
        &mut self.entries[index]
    }

    /// The button under the pointer; `true` when that changed.
    pub(crate) fn set_hovered(&mut self, key: Option<K>) -> bool {
        if self.hovered == key {
            return false;
        }
        let old = self.hovered;
        for key in [old, key].into_iter().flatten() {
            self.entry(key);
        }
        self.hovered = key;
        true
    }

    /// The button held down; `true` when that changed.
    pub(crate) fn set_pressed(&mut self, key: Option<K>) -> bool {
        if self.pressed == key {
            return false;
        }
        let old = self.pressed;
        for key in [old, key].into_iter().flatten() {
            self.entry(key);
        }
        self.pressed = key;
        true
    }

    /// Bounces `key`: it turned on or off, or was pressed from the keyboard.
    pub(crate) fn kick(&mut self, key: K) {
        let entry = self.entry(key);
        entry.pop_v += Self::POP_KICK;
    }

    /// Whether any button is still moving.
    pub(crate) fn is_moving(&self) -> bool {
        !self.entries.is_empty()
    }

    /// The buttons that are moving.
    pub(crate) fn moving(&self) -> impl Iterator<Item = K> + '_ {
        self.entries.iter().map(|entry| entry.key)
    }

    /// Where `key`'s springs are now.
    pub(crate) fn motion(&self, key: K) -> ButtonMotion {
        match self.entries.iter().find(|entry| entry.key == key) {
            Some(entry) => ButtonMotion {
                hover: entry.hover,
                press: entry.press,
                pop: entry.pop,
            },
            None => {
                let (hover, press) = self.targets(key);
                ButtonMotion {
                    hover,
                    press,
                    pop: 0.0,
                }
            }
        }
    }

    /// Advances the springs to `now`; `true` while anything moved. Buttons that come to rest
    /// are dropped exactly where they rest.
    pub(crate) fn step(&mut self, now: Instant) -> bool {
        if self.entries.is_empty() {
            self.last_step = None;
            return false;
        }
        let dt = self.last_step.map_or(1.0 / 120.0, |last| {
            now.duration_since(last).as_secs_f32().min(0.05)
        });
        self.last_step = Some(now);
        let (hovered, pressed) = (self.hovered, self.pressed);
        for entry in &mut self.entries {
            let hover_to = if hovered == Some(entry.key) { 1.0 } else { 0.0 };
            let press_to = if pressed == Some(entry.key) { 1.0 } else { 0.0 };
            let mut left = dt;
            while left > 0.0 {
                let h = left.min(1.0 / 240.0);
                spring(
                    &mut entry.hover,
                    &mut entry.hover_v,
                    hover_to,
                    Self::HOVER_STIFFNESS,
                    Self::HOVER_ZETA,
                    h,
                );
                spring(
                    &mut entry.press,
                    &mut entry.press_v,
                    press_to,
                    Self::PRESS_STIFFNESS,
                    Self::PRESS_ZETA,
                    h,
                );
                spring(
                    &mut entry.pop,
                    &mut entry.pop_v,
                    0.0,
                    Self::POP_STIFFNESS,
                    Self::POP_ZETA,
                    h,
                );
                left -= h;
            }
        }
        let settle = Self::SETTLE;
        self.entries.retain(|entry| {
            let hover_to = if hovered == Some(entry.key) { 1.0 } else { 0.0 };
            let press_to = if pressed == Some(entry.key) { 1.0 } else { 0.0 };
            (entry.hover - hover_to).abs() > settle
                || entry.hover_v.abs() > settle * 10.0
                || (entry.press - press_to).abs() > settle
                || entry.press_v.abs() > settle * 10.0
                || entry.pop.abs() > settle
                || entry.pop_v.abs() > settle * 10.0
        });
        if self.entries.is_empty() {
            self.last_step = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use finder_render::primitives::Canvas;
    use shell_core::GlassProfile;

    use super::*;

    fn run_until_still(physics: &mut ButtonPhysics<u8>, start: Instant) -> (Instant, usize) {
        let mut now = start;
        let mut frames = 0;
        while physics.is_moving() {
            now += Duration::from_millis(8);
            physics.step(now);
            frames += 1;
            assert!(frames < 600, "the buttons never came to rest");
        }
        (now, frames)
    }

    #[test]
    fn a_hovered_button_lights_up_and_then_stops_asking_for_frames() {
        let mut physics = ButtonPhysics::<u8>::default();
        let start = Instant::now();
        assert!(!physics.is_moving());
        assert!(physics.set_hovered(Some(1)));
        assert!(!physics.set_hovered(Some(1)), "nothing changed");
        assert!(physics.is_moving());
        assert_eq!(physics.motion(1).hover, 0.0, "it starts from rest");
        physics.step(start + Duration::from_millis(16));
        let early = physics.motion(1).hover;
        assert!(early > 0.0 && early < 1.0, "it eases in: {early}");
        let (now, frames) = run_until_still(&mut physics, start);
        assert!(
            frames < 80,
            "it settles within a few hundred ms: {frames} frames"
        );
        assert_eq!(physics.motion(1).hover, 1.0, "at rest it is exactly lit");
        assert!(
            !physics.step(now + Duration::from_millis(8)),
            "still: no frames"
        );
        // The pointer leaves: it fades back to exactly nothing.
        physics.set_hovered(None);
        run_until_still(&mut physics, now);
        assert_eq!(physics.motion(1), ButtonMotion::default());
    }

    #[test]
    fn a_press_swells_the_button_and_springs_back_past_rest() {
        let mut physics = ButtonPhysics::<u8>::default();
        let start = Instant::now();
        physics.set_hovered(Some(3));
        physics.set_pressed(Some(3));
        let (now, _) = run_until_still(&mut physics, start);
        assert_eq!(physics.motion(3).press, 1.0);
        physics.set_pressed(None);
        let mut lowest = 1.0f32;
        let mut t = now;
        while physics.is_moving() {
            t += Duration::from_millis(4);
            physics.step(t);
            lowest = lowest.min(physics.motion(3).press);
        }
        assert!(lowest < -0.02, "it swings a little past rest: {lowest}");
        assert_eq!(physics.motion(3).press, 0.0);
    }

    #[test]
    fn a_kick_bounces_and_dies_away() {
        let mut physics = ButtonPhysics::<u8>::default();
        let start = Instant::now();
        physics.kick(7);
        let mut highest = 0.0f32;
        let mut t = start;
        while physics.is_moving() {
            t += Duration::from_millis(4);
            physics.step(t);
            highest = highest.max(physics.motion(7).pop);
        }
        assert!(highest > 0.15, "it bounces: {highest}");
        assert_eq!(physics.motion(7).pop, 0.0);
        assert_eq!(physics.moving().count(), 0);
    }

    #[test]
    fn a_pressed_button_is_drawn_bigger_and_covers_its_rect() {
        let (w, h) = (120usize, 60usize);
        let palette = Palette::new(&finder_core::FinderTheme::light(), false);
        let rect = RectF::new(20.0, 16.0, 80.0, 28.0);
        let mut drawn_rects = Vec::new();
        for (tone, press) in [
            (ButtonTone::Plain, 0.0),
            (ButtonTone::Prominent, 1.0),
            (ButtonTone::Destructive, 0.5),
        ] {
            let mut pixels = vec![0xFF_F2F2F2u32; w * h];
            let mut canvas = Canvas::new(&mut pixels, w, h);
            let drawn = draw_glass_button(
                &mut canvas,
                rect,
                14.0,
                ButtonLook {
                    tone,
                    motion: ButtonMotion {
                        hover: 1.0,
                        press,
                        pop: 0.0,
                    },
                    dimmed: false,
                },
                GlassProfile::default(),
                &palette,
                false,
                1.0,
            );
            drawn_rects.push(drawn);
            let center = pixels[30 * w + 60];
            assert_eq!(center >> 24, 0xFF, "{tone:?} is opaque over an opaque page");
            if tone == ButtonTone::Prominent {
                let blue = (center & 0xFF) as i32 - ((center >> 16) & 0xFF) as i32;
                assert!(blue > 60, "accent glass is blue: {center:08X}");
            }
        }
        assert_eq!(
            drawn_rects[0], rect,
            "at rest it is drawn where it is laid out"
        );
        assert!(drawn_rects[1].width > rect.width && drawn_rects[1].height > rect.height);
        assert!(drawn_rects[1].x < rect.x && drawn_rects[1].right() > rect.right());
    }

    #[test]
    fn a_tinted_button_takes_its_colour_and_none_of_it_is_clear_glass() {
        let (w, h) = (120usize, 60usize);
        let palette = Palette::new(&finder_core::FinderTheme::light(), false);
        let rect = RectF::new(20.0, 16.0, 80.0, 28.0);
        let green = 0xFF_34C759u32;
        let draw = |tone| {
            let mut pixels = vec![0xFF_F2F2F2u32; w * h];
            let mut canvas = Canvas::new(&mut pixels, w, h);
            let look = ButtonLook {
                tone,
                motion: ButtonMotion::default(),
                dimmed: false,
            };
            let glass = GlassProfile::default();
            draw_glass_button(&mut canvas, rect, 14.0, look, glass, &palette, false, 1.0);
            pixels
        };
        let tinted = draw(ButtonTone::Tinted(green))[30 * w + 60];
        let (r, g) = (
            ((tinted >> 16) & 0xFF) as i32,
            ((tinted >> 8) & 0xFF) as i32,
        );
        assert!(g - r > 20, "green glass is green: {tinted:08X}");
        assert_eq!(
            draw(ButtonTone::Tinted(green & 0x00FF_FFFF)),
            draw(ButtonTone::Plain),
            "a cast of nothing is clear glass"
        );
        assert_eq!(
            button_ink(
                ButtonTone::Tinted(green & 0x80FF_FFFF),
                &palette,
                false,
                false
            ),
            green
        );
    }

    #[test]
    fn a_lifted_buttons_shadow_starts_right_under_it_with_no_pale_gap() {
        let (w, h) = (120usize, 70usize);
        let palette = Palette::new(&finder_core::FinderTheme::light(), false);
        let rect = RectF::new(20.0, 16.0, 80.0, 28.0);
        let page = 0xFF_F2F2F2u32;
        let mut pixels = vec![page; w * h];
        let mut canvas = Canvas::new(&mut pixels, w, h);
        let look = ButtonLook {
            tone: ButtonTone::Plain,
            motion: ButtonMotion {
                hover: 1.0,
                press: 0.0,
                pop: 0.0,
            },
            dimmed: false,
        };
        let glass = GlassProfile::default();
        let drawn = draw_glass_button(&mut canvas, rect, 14.0, look, glass, &palette, false, 1.0);
        let below = drawn.bottom().ceil() as usize;
        for y in below..below + 3 {
            let pixel = pixels[y * w + 60];
            assert!(
                (pixel & 0xFF) + 2 < (page & 0xFF),
                "the row {} px under the button is shaded: {pixel:08X}",
                y - below
            );
        }
    }
}
