//! A Liquid Glass segmented control: a capsule of clear glass whose selection is a pill that
//! glides to the segment chosen. On its way it turns into a liquid lens that magnifies the
//! labels it passes over and stretches with its speed, then condenses back into a solid pill.

use std::time::Instant;

use mako_ui::canvas::{Canvas, ClipRect as RenderClip};
use mako_ui::color::with_alpha;
use mako_ui::glass_surface::{LensSource, glass_capsule, glass_rim, liquid_lens};
use mako_ui::motion::spring_step as spring;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens as Palette;
use shell_core::GlassProfile;
use shell_ui::RectF;

/// One segment as it is drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlassSegment<'a> {
    pub rect: RectF,
    pub label: &'a str,
    /// 0..=1: how lit it is under the pointer.
    pub hover: f32,
}

/// Where the selection pill is this frame, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PillMotion {
    pub center: f32,
    pub width: f32,
    /// 0 = a solid pill, 1 = a clear lens.
    pub morph: f32,
    /// Squash and stretch along the travel: positive is wider and flatter.
    pub stretch: f32,
}

/// The springs behind the selection pill. `K` names a segment.
pub(crate) struct PillGlide<K> {
    key: Option<K>,
    center: f32,
    velocity: f32,
    width: f32,
    width_velocity: f32,
    morph: f32,
    morph_velocity: f32,
    /// Where it is going: centre and width.
    target: (f32, f32),
    /// The pointer is held on the control: the pill stays liquid.
    held: bool,
    moving: bool,
    last_step: Option<Instant>,
}

impl<K> Default for PillGlide<K> {
    fn default() -> Self {
        Self {
            key: None,
            center: 0.0,
            velocity: 0.0,
            width: 0.0,
            width_velocity: 0.0,
            morph: 0.0,
            morph_velocity: 0.0,
            target: (0.0, 0.0),
            held: false,
            moving: false,
            last_step: None,
        }
    }
}

impl<K: Copy + PartialEq> PillGlide<K> {
    /// Viscous: it arrives with the faintest overshoot, as a drop of something thick would.
    const STIFFNESS: f32 = 430.0;
    const ZETA: f32 = 0.86;
    const MORPH_STIFFNESS: f32 = 560.0;
    const MORPH_ZETA: f32 = 0.78;

    /// Points the pill at segment `key`, laid out at `rect`. A new segment starts the glide;
    /// the same one moved (the window was resized) is followed at once.
    pub(crate) fn aim(&mut self, key: K, rect: RectF) {
        let target = (rect.center_x(), rect.width);
        match self.key {
            Some(current) if current == key => {
                if target != self.target {
                    self.target = target;
                    if !self.moving {
                        self.center = target.0;
                        self.width = target.1;
                    }
                }
            }
            Some(_) => {
                self.key = Some(key);
                self.target = target;
                self.moving = true;
            }
            None => {
                self.key = Some(key);
                self.target = target;
                self.center = target.0;
                self.width = target.1;
            }
        }
    }

    /// Whether the pointer is held on the control; `true` when that changed.
    pub(crate) fn set_held(&mut self, held: bool) -> bool {
        if self.held == held {
            return false;
        }
        self.held = held;
        self.moving = true;
        true
    }

    pub(crate) fn is_moving(&self) -> bool {
        self.moving
    }

    /// Where the pill is: `None` before it was first aimed.
    pub(crate) fn motion(&self) -> Option<PillMotion> {
        self.key?;
        Some(PillMotion {
            center: self.center,
            width: self.width,
            morph: self.morph,
            stretch: (self.velocity.abs() / (self.width.max(1.0) * 25.0)).min(0.28),
        })
    }

    fn morph_target(&self) -> f32 {
        if self.held {
            return 1.0;
        }
        // Liquid while it travels; it condenses as it arrives.
        ((self.center - self.target.0).abs() / (self.target.1.max(1.0) * 0.45)).min(1.0)
    }

    /// Advances to `now`; `true` while it moved. It lands exactly where it is going.
    pub(crate) fn step(&mut self, now: Instant) -> bool {
        if !self.moving {
            self.last_step = None;
            return false;
        }
        let dt = self.last_step.map_or(1.0 / 120.0, |last| {
            now.duration_since(last).as_secs_f32().min(0.05)
        });
        self.last_step = Some(now);
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            let (center, width) = self.target;
            spring(
                &mut self.center,
                &mut self.velocity,
                center,
                Self::STIFFNESS,
                Self::ZETA,
                h,
            );
            spring(
                &mut self.width,
                &mut self.width_velocity,
                width,
                Self::STIFFNESS,
                0.95,
                h,
            );
            let morph_to = self.morph_target();
            spring(
                &mut self.morph,
                &mut self.morph_velocity,
                morph_to,
                Self::MORPH_STIFFNESS,
                Self::MORPH_ZETA,
                h,
            );
            left -= h;
        }
        let morph_to = if self.held { 1.0 } else { 0.0 };
        let settled = (self.center - self.target.0).abs() < 0.05
            && self.velocity.abs() < 2.0
            && (self.width - self.target.1).abs() < 0.05
            && self.width_velocity.abs() < 2.0
            && (self.morph - morph_to).abs() < 0.004
            && self.morph_velocity.abs() < 0.05;
        if settled {
            (self.center, self.width) = self.target;
            self.morph = morph_to;
            self.velocity = 0.0;
            self.width_velocity = 0.0;
            self.morph_velocity = 0.0;
            self.moving = false;
            self.last_step = None;
        }
        true
    }
}

/// Draws the control: the glass track, the labels, and the pill where `pill` says (none before
/// a segment is chosen). Labels under the solid pill turn semibold where it covers them; under
/// the lens they are magnified.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_glass_segmented(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    track: RectF,
    segments: &[GlassSegment<'_>],
    pill: Option<PillMotion>,
    glass: GlassProfile,
    palette: &Palette,
    dark: bool,
    s: f32,
) {
    let radius = track.height * 0.5;
    canvas.draw_rounded_shadow(track, radius, 4.0 * s, 1.0 * s, palette.panel_shadow);
    glass_capsule(canvas, track, s, glass, palette.glass_tint);
    glass_rim(
        canvas,
        track,
        radius,
        palette.panel_rim,
        palette.panel_rim_low,
    );
    let size = (12.0 * s).round();
    let well = if dark { 0xFF_FFFFFF } else { palette.primary };
    for segment in segments {
        if segment.hover > 0.0 {
            canvas.fill_rounded_rect(
                segment.rect,
                segment.rect.height * 0.5,
                with_alpha(well, 0.08 * segment.hover.min(1.0)),
            );
        }
        text.draw_text_centered(
            canvas,
            segment.label,
            segment.rect,
            FontFace::Regular,
            size,
            with_alpha(palette.primary, 0.88),
        );
    }
    let (Some(pill), Some(first)) = (pill, segments.first()) else {
        return;
    };
    let liquid = pill.morph.clamp(0.0, 1.0);
    let stretch = pill.stretch.clamp(0.0, 0.3);
    // As a lens it swells past the track; stretched, it keeps its volume.
    let width = (pill.width + 8.0 * s * liquid) * (1.0 + stretch);
    let height = (first.rect.height + 7.0 * s * liquid) / (1.0 + stretch * 0.6);
    let rect = RectF::new(
        pill.center - width * 0.5,
        first.rect.center_y() - height * 0.5,
        width,
        height,
    );
    let pill_radius = width.min(height) * 0.5;
    let source = (liquid > 0.0).then(|| LensSource::capture(canvas, rect));
    canvas.draw_rounded_shadow(
        rect,
        pill_radius,
        (2.0 + 3.0 * liquid) * s,
        (0.5 + 0.5 * liquid) * s,
        with_alpha(palette.button_shadow, 1.0 - 0.6 * liquid),
    );
    if let Some(source) = source {
        // A wide lens: half the bend of the switch's knob, so the labels it passes over read
        // as magnified, not torn.
        let mut lens = glass;
        lens.refraction_strength *= 0.5;
        liquid_lens(canvas, rect, source, s, lens, dark);
    }
    let solid = (1.0 - liquid).powf(1.6);
    if solid > 0.0 {
        canvas.fill_rounded_rect(rect, pill_radius, with_alpha(palette.segment, solid));
        // Where the solid pill covers a label, the label is the selected one: semibold.
        let mut on_pill = canvas.with_clip(RenderClip::from_rect_f(rect));
        if !on_pill.clip.is_empty() {
            for segment in segments {
                if segment.rect.right() > rect.x && segment.rect.x < rect.right() {
                    text.draw_text_centered(
                        &mut on_pill,
                        segment.label,
                        segment.rect,
                        FontFace::Semibold,
                        size,
                        with_alpha(palette.primary, solid * solid),
                    );
                }
            }
        }
    }
    canvas.stroke_rounded_rect_specular(
        rect,
        pill_radius,
        with_alpha(0xFF_FFFFFF, if dark { 0.18 } else { 0.55 }),
        with_alpha(0xFF_000000, 0.06 * solid),
    );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn segment_rect(index: usize) -> RectF {
        RectF::new(10.0 + index as f32 * 60.0, 4.0, 60.0, 24.0)
    }

    #[test]
    fn the_pill_glides_liquid_to_the_segment_chosen_and_stops() {
        let mut glide = PillGlide::<usize>::default();
        assert!(glide.motion().is_none());
        glide.aim(0, segment_rect(0));
        assert!(!glide.is_moving(), "the first aim puts it in place");
        assert_eq!(glide.motion().unwrap().center, segment_rect(0).center_x());
        glide.aim(3, segment_rect(3));
        assert!(glide.is_moving());
        let start = Instant::now();
        let mut now = start;
        let (mut most_liquid, mut most_stretched, mut frames) = (0.0f32, 0.0f32, 0);
        let mut last_center = glide.motion().unwrap().center;
        while glide.is_moving() {
            now += Duration::from_millis(8);
            glide.step(now);
            let motion = glide.motion().unwrap();
            assert!(motion.center >= last_center - 1.0, "it never runs back far");
            last_center = motion.center;
            most_liquid = most_liquid.max(motion.morph);
            most_stretched = most_stretched.max(motion.stretch);
            frames += 1;
            assert!(frames < 200, "the pill never came to rest");
        }
        assert!(
            most_liquid > 0.5,
            "it turns into a lens on the way: {most_liquid}"
        );
        assert!(
            most_stretched > 0.05,
            "it stretches with its speed: {most_stretched}"
        );
        let rest = glide.motion().unwrap();
        assert_eq!(rest.center, segment_rect(3).center_x(), "it lands exactly");
        assert_eq!(
            (rest.morph, rest.stretch),
            (0.0, 0.0),
            "and condenses solid"
        );
        assert!(
            !glide.step(now + Duration::from_millis(8)),
            "still: no frames"
        );
    }

    #[test]
    fn held_the_pill_turns_liquid_and_rests_so_and_a_resize_does_not_glide() {
        let mut glide = PillGlide::<usize>::default();
        glide.aim(1, segment_rect(1));
        assert!(glide.set_held(true));
        let mut now = Instant::now();
        while glide.is_moving() {
            now += Duration::from_millis(8);
            glide.step(now);
        }
        assert_eq!(glide.motion().unwrap().morph, 1.0);
        glide.set_held(false);
        while glide.is_moving() {
            now += Duration::from_millis(8);
            glide.step(now);
        }
        assert_eq!(glide.motion().unwrap().morph, 0.0);
        let wider = RectF::new(30.0, 4.0, 80.0, 24.0);
        glide.aim(1, wider);
        assert!(!glide.is_moving());
        assert_eq!(glide.motion().unwrap().center, wider.center_x());
    }
}
