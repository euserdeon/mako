//! Golden Gate segmented control: both Liquid Glass gliding-lens controls (`PillGlide`,
//! `draw_glass_segmented`, `draw_glass_icon_segmented`) and static capsule tracks.

use std::time::Instant;

use shell_core::GlassProfile;

use crate::canvas::{Canvas, ClipRect as RenderClip};
use crate::color::with_alpha;
use crate::geom::RectF;
use crate::glass_surface::{LensSource, glass_capsule, glass_rim, liquid_lens};
use crate::icons::{ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use crate::motion::spring_step;
use crate::text::{FontFace, TextEngine};
use crate::tokens::{ThemeTokens, Typography};

/// One text segment in a static segmented control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment<'a> {
    pub rect: RectF,
    pub label: &'a str,
    pub selected: bool,
    pub hovered: bool,
    /// Has keyboard focus (draws outer focus ring).
    pub focused: bool,
    /// Recedes when the option does not apply right now.
    pub dimmed: bool,
}

/// One monochrome icon segment in a static segmented control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconSegment {
    pub rect: RectF,
    pub icon: ToolbarIconKind,
    pub selected: bool,
    pub hovered: bool,
    pub focused: bool,
    pub dimmed: bool,
}

/// One text segment in a Liquid Glass segmented control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSegment<'a> {
    pub rect: RectF,
    pub label: &'a str,
    /// `0..=1`: how lit the segment is under the pointer.
    pub hover: f32,
    /// Keyboard focus (draws unified outer focus ring).
    pub focused: bool,
    /// Unavailable right now.
    pub dimmed: bool,
}

/// One monochrome icon segment in a Liquid Glass segmented control (e.g. Finder view switcher).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassIconSegment {
    pub rect: RectF,
    pub icon: ToolbarIconKind,
    /// `0..=1`: how lit the segment is under the pointer.
    pub hover: f32,
    pub focused: bool,
    pub dimmed: bool,
}

/// Position and liquid-lens morph state of the gliding selection pill this frame, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillMotion {
    pub center: f32,
    pub width: f32,
    /// `0` = solid pill, `1` = clear refracting liquid lens.
    pub morph: f32,
    /// Squash and stretch along travel: positive is wider and flatter.
    pub stretch: f32,
}

/// Spring physics driving a Liquid Glass segmented control's selection pill.
pub struct PillGlide<K> {
    key: Option<K>,
    center: f32,
    velocity: f32,
    width: f32,
    width_velocity: f32,
    morph: f32,
    morph_velocity: f32,
    target: (f32, f32),
    held: bool,
    moving: bool,
    last_step: Option<Instant>,
    reduced_motion: bool,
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
            reduced_motion: false,
        }
    }
}

impl<K: Copy + PartialEq> PillGlide<K> {
    const STIFFNESS: f32 = 430.0;
    const ZETA: f32 = 0.86;
    const MORPH_STIFFNESS: f32 = 560.0;
    const MORPH_ZETA: f32 = 0.78;

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            (self.center, self.width) = self.target;
            self.velocity = 0.0;
            self.width_velocity = 0.0;
            self.morph = 0.0;
            self.morph_velocity = 0.0;
            self.moving = false;
            self.last_step = None;
        }
    }

    /// Aims the pill at segment `key` laid out at `rect`. Switching to a new segment starts a
    /// liquid glide (or snaps immediately under reduced motion); resizing follows without gliding.
    pub fn aim(&mut self, key: K, rect: RectF) {
        let target = (rect.center_x(), rect.width);
        if self.reduced_motion {
            self.key = Some(key);
            self.target = target;
            (self.center, self.width) = target;
            self.morph = 0.0;
            self.velocity = 0.0;
            self.width_velocity = 0.0;
            self.morph_velocity = 0.0;
            self.moving = false;
            self.last_step = None;
            return;
        }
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

    /// Sets whether the pointer is held on the control; returns `true` when changed.
    pub fn set_held(&mut self, held: bool) -> bool {
        if self.held == held {
            return false;
        }
        self.held = held;
        if !self.reduced_motion {
            self.moving = true;
        }
        true
    }

    pub fn is_moving(&self) -> bool {
        !self.reduced_motion && self.moving
    }

    pub fn motion(&self) -> Option<PillMotion> {
        self.key?;
        Some(PillMotion {
            center: self.center,
            width: self.width,
            morph: if self.reduced_motion { 0.0 } else { self.morph },
            stretch: if self.reduced_motion {
                0.0
            } else {
                (self.velocity.abs() / (self.width.max(1.0) * 25.0)).min(0.28)
            },
        })
    }

    fn morph_target(&self) -> f32 {
        if self.held {
            return 1.0;
        }
        ((self.center - self.target.0).abs() / (self.target.1.max(1.0) * 0.45)).min(1.0)
    }

    /// Advances springs to `now`; returns `true` while moving and settles cleanly to 0% idle.
    pub fn step(&mut self, now: Instant) -> bool {
        if self.reduced_motion || !self.moving {
            self.moving = false;
            self.last_step = None;
            return false;
        }
        let dt = self.last_step.map_or(1.0 / 120.0, |last| {
            now.duration_since(last).as_secs_f32().min(0.05)
        });
        self.last_step = Some(now);
        self.step_dt(dt)
    }

    /// Advances springs by an explicit `dt` seconds; returns `true` while moving and settles to 0% idle.
    pub fn step_dt(&mut self, dt: f32) -> bool {
        if self.reduced_motion || !self.moving {
            self.moving = false;
            self.last_step = None;
            return false;
        }
        let mut left = dt.clamp(0.0, 0.05);
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            let (center, width) = self.target;
            spring_step(
                &mut self.center,
                &mut self.velocity,
                center,
                Self::STIFFNESS,
                Self::ZETA,
                h,
            );
            spring_step(
                &mut self.width,
                &mut self.width_velocity,
                width,
                Self::STIFFNESS,
                0.95,
                h,
            );
            let morph_to = self.morph_target();
            spring_step(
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

fn draw_glass_track(
    canvas: &mut Canvas<'_>,
    track: RectF,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let radius = track.height * 0.5;
    canvas.draw_rounded_shadow(track, radius, 4.0 * s, 1.0 * s, tokens.panel_shadow);
    glass_capsule(canvas, track, s, glass, tokens.glass_tint);
    glass_rim(canvas, track, radius, tokens.panel_rim, tokens.panel_rim_low);
}

#[allow(clippy::too_many_arguments)]
fn draw_gliding_pill<F: FnOnce(&mut Canvas<'_>, RectF, f32)>(
    canvas: &mut Canvas<'_>,
    first_rect: RectF,
    pill: PillMotion,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
    draw_selected_content: F,
) {
    let liquid = pill.morph.clamp(0.0, 1.0);
    let stretch = pill.stretch.clamp(0.0, 0.3);
    let width = (pill.width + 8.0 * s * liquid) * (1.0 + stretch);
    let height = (first_rect.height + 7.0 * s * liquid) / (1.0 + stretch * 0.6);
    let rect = RectF::new(
        pill.center - width * 0.5,
        first_rect.center_y() - height * 0.5,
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
        with_alpha(tokens.button_shadow, 1.0 - 0.6 * liquid),
    );
    if let Some(source) = source {
        let mut lens = glass;
        lens.refraction_strength *= 0.5;
        liquid_lens(canvas, rect, source, s, lens, tokens.dark);
    }
    let solid = (1.0 - liquid).powf(1.6);
    if solid > 0.0 {
        canvas.fill_rounded_rect(rect, pill_radius, with_alpha(tokens.segment, solid));
        let mut on_pill = canvas.with_clip(RenderClip::from_rect_f(rect));
        if !on_pill.clip.is_empty() {
            draw_selected_content(&mut on_pill, rect, solid);
        }
    }
    canvas.stroke_rounded_rect_specular(
        rect,
        pill_radius,
        with_alpha(0xFF_FFFFFF, if tokens.dark { 0.18 } else { 0.55 }),
        with_alpha(0xFF_000000, 0.06 * solid),
    );
}

/// Draws a Liquid Glass text segmented control at standard 12pt caption size.
#[allow(clippy::too_many_arguments)]
pub fn draw_glass_segmented(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    track: RectF,
    segments: &[GlassSegment<'_>],
    pill: Option<PillMotion>,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    draw_glass_segmented_sized(
        canvas,
        text,
        track,
        segments,
        pill,
        Typography::CAPTION,
        glass,
        tokens,
        s,
    );
}

/// Draws a Liquid Glass text segmented control with an explicit DIP font size.
#[allow(clippy::too_many_arguments)]
pub fn draw_glass_segmented_sized(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    track: RectF,
    segments: &[GlassSegment<'_>],
    pill: Option<PillMotion>,
    font_dip: f32,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    draw_glass_track(canvas, track, glass, tokens, s);
    let size = (font_dip * s).round();
    let well = if tokens.dark {
        0xFF_FFFFFF
    } else {
        tokens.primary
    };
    for segment in segments {
        if !segment.dimmed && segment.hover > 0.0 {
            canvas.fill_rounded_rect(
                segment.rect,
                segment.rect.height * 0.5,
                with_alpha(well, 0.08 * segment.hover.min(1.0)),
            );
        }
        let alpha = if segment.dimmed { 0.4 } else { 0.88 };
        text.draw_text_centered(
            canvas,
            segment.label,
            segment.rect,
            FontFace::Regular,
            size,
            with_alpha(tokens.primary, alpha),
        );
    }
    if let (Some(pill), Some(first)) = (pill, segments.first()) {
        draw_gliding_pill(canvas, first.rect, pill, glass, tokens, s, |on_pill, rect, solid| {
            for segment in segments {
                if segment.rect.right() > rect.x && segment.rect.x < rect.right() {
                    let alpha = solid * solid * if segment.dimmed { 0.45 } else { 1.0 };
                    text.draw_text_centered(
                        on_pill,
                        segment.label,
                        segment.rect,
                        FontFace::Semibold,
                        size,
                        with_alpha(tokens.primary, alpha),
                    );
                }
            }
        });
    }
    for segment in segments {
        if !segment.dimmed && segment.focused {
            canvas.focus_ring(
                segment.rect,
                segment.rect.height * 0.5,
                with_alpha(tokens.blue, 0.75),
                s,
            );
        }
    }
}

/// Draws a Liquid Glass icon segmented control with gliding lens pill and focus rings.
#[allow(clippy::too_many_arguments)]
pub fn draw_glass_icon_segmented(
    canvas: &mut Canvas<'_>,
    icons: &mut ToolbarIconAtlas,
    track: RectF,
    segments: &[GlassIconSegment],
    pill: Option<PillMotion>,
    icon_dip: f32,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    draw_glass_track(canvas, track, glass, tokens, s);
    let icon_px = (icon_dip * s).round().max(10.0) as u32;
    let well = if tokens.dark {
        0xFF_FFFFFF
    } else {
        tokens.primary
    };
    for segment in segments {
        if !segment.dimmed && segment.hover > 0.0 {
            canvas.fill_rounded_rect(
                segment.rect,
                segment.rect.height * 0.5,
                with_alpha(well, 0.08 * segment.hover.min(1.0)),
            );
        }
        let alpha = if segment.dimmed { 0.35 } else { 0.72 };
        blit_toolbar_icon(
            canvas,
            icons,
            segment.icon,
            icon_px,
            segment.rect.center_x(),
            segment.rect.center_y(),
            with_alpha(tokens.primary, alpha),
        );
    }
    if let (Some(pill), Some(first)) = (pill, segments.first()) {
        draw_gliding_pill(canvas, first.rect, pill, glass, tokens, s, |on_pill, rect, solid| {
            for segment in segments {
                if segment.rect.right() > rect.x && segment.rect.x < rect.right() {
                    let alpha = solid * solid * if segment.dimmed { 0.45 } else { 1.0 };
                    blit_toolbar_icon(
                        on_pill,
                        icons,
                        segment.icon,
                        icon_px,
                        segment.rect.center_x(),
                        segment.rect.center_y(),
                        with_alpha(tokens.primary, alpha),
                    );
                }
            }
        });
    }
    for segment in segments {
        if !segment.dimmed && segment.focused {
            canvas.focus_ring(
                segment.rect,
                segment.rect.height * 0.5,
                with_alpha(tokens.blue, 0.75),
                s,
            );
        }
    }
}

/// Draws a Golden Gate static text segmented control at the standard 12pt caption size.
pub fn draw_segmented(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    track: RectF,
    segments: &[Segment<'_>],
    tokens: &ThemeTokens,
    s: f32,
) {
    draw_segmented_sized(
        canvas,
        text,
        track,
        segments,
        Typography::CAPTION,
        tokens,
        s,
    );
}

/// Draws a Golden Gate static text segmented control with an explicit DIP font size.
#[allow(clippy::too_many_arguments)]
pub fn draw_segmented_sized(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    track: RectF,
    segments: &[Segment<'_>],
    font_dip: f32,
    tokens: &ThemeTokens,
    s: f32,
) {
    let fade = |color: u32, dimmed: bool| {
        if dimmed {
            with_alpha(color, 0.45)
        } else {
            color
        }
    };
    canvas.fill_rounded_rect(track, track.height * 0.5, tokens.track_fill);
    for pair in segments.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if !left.selected && !right.selected {
            let a = left.rect;
            canvas.fill_rect(
                RectF::new(
                    a.right().round(),
                    a.y + 5.0 * s,
                    s.round().max(1.0),
                    (a.height - 10.0 * s).max(1.0),
                ),
                tokens.segment_divider,
            );
        }
    }
    for segment in segments {
        let rect = segment.rect;
        let radius = rect.height * 0.5;
        if segment.selected {
            canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, tokens.button_shadow);
            canvas.fill_rounded_rect(rect, radius, fade(tokens.segment, segment.dimmed));
            canvas.stroke_rounded_rect_specular(rect, radius, tokens.button_rim, 0x0C_000000);
        } else if segment.hovered {
            canvas.fill_rounded_rect(rect, radius, tokens.segment_hover);
        }
        if !segment.dimmed && segment.focused {
            canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75), s);
        }
        text.draw_text_centered(
            canvas,
            segment.label,
            rect,
            if segment.selected {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (font_dip * s).round(),
            fade(tokens.primary, segment.dimmed),
        );
    }
}

/// Draws a Golden Gate static icon segmented control.
pub fn draw_icon_segmented(
    canvas: &mut Canvas<'_>,
    icons: &mut ToolbarIconAtlas,
    track: RectF,
    segments: &[IconSegment],
    icon_dip: f32,
    tokens: &ThemeTokens,
    s: f32,
) {
    let fade = |color: u32, dimmed: bool| {
        if dimmed {
            with_alpha(color, 0.45)
        } else {
            color
        }
    };
    canvas.fill_rounded_rect(track, track.height * 0.5, tokens.track_fill);
    for pair in segments.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if !left.selected && !right.selected {
            let a = left.rect;
            canvas.fill_rect(
                RectF::new(
                    a.right().round(),
                    a.y + 5.0 * s,
                    s.round().max(1.0),
                    (a.height - 10.0 * s).max(1.0),
                ),
                tokens.segment_divider,
            );
        }
    }
    let icon_px = (icon_dip * s).round().max(10.0) as u32;
    for segment in segments {
        let rect = segment.rect;
        let radius = rect.height * 0.5;
        if segment.selected {
            canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, tokens.button_shadow);
            canvas.fill_rounded_rect(rect, radius, fade(tokens.segment, segment.dimmed));
            canvas.stroke_rounded_rect_specular(rect, radius, tokens.button_rim, 0x0C_000000);
        } else if segment.hovered {
            canvas.fill_rounded_rect(rect, radius, tokens.segment_hover);
        }
        if !segment.dimmed && segment.focused {
            canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75), s);
        }
        let icon_color = if segment.selected {
            fade(tokens.primary, segment.dimmed)
        } else {
            fade(with_alpha(tokens.primary, 0.72), segment.dimmed)
        };
        blit_toolbar_icon(
            canvas,
            icons,
            segment.icon,
            icon_px,
            rect.center_x(),
            rect.center_y(),
            icon_color,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn segment_rect(index: usize) -> RectF {
        RectF::new(10.0 + index as f32 * 60.0, 4.0, 60.0, 24.0)
    }

    #[test]
    fn pill_glides_liquid_to_chosen_segment_and_settles_idle() {
        let mut glide = PillGlide::<usize>::default();
        assert!(glide.motion().is_none());
        glide.aim(0, segment_rect(0));
        assert!(!glide.is_moving());
        glide.aim(3, segment_rect(3));
        assert!(glide.is_moving());
        let mut now = Instant::now();
        let (mut most_liquid, mut most_stretched, mut frames) = (0.0f32, 0.0f32, 0);
        while glide.is_moving() {
            now += Duration::from_millis(8);
            glide.step(now);
            let motion = glide.motion().unwrap();
            most_liquid = most_liquid.max(motion.morph);
            most_stretched = most_stretched.max(motion.stretch);
            frames += 1;
            assert!(frames < 200);
        }
        assert!(most_liquid > 0.5);
        assert!(most_stretched > 0.05);
        let rest = glide.motion().unwrap();
        assert_eq!(rest.center, segment_rect(3).center_x());
        assert_eq!((rest.morph, rest.stretch), (0.0, 0.0));
        assert!(!glide.step(now + Duration::from_millis(8)));
    }

    #[test]
    fn pill_reduced_motion_snaps_without_requesting_frames() {
        let mut glide = PillGlide::<usize>::default();
        glide.set_reduced_motion(true);
        glide.aim(0, segment_rect(0));
        glide.aim(2, segment_rect(2));
        assert!(!glide.is_moving());
        let rest = glide.motion().unwrap();
        assert_eq!(rest.center, segment_rect(2).center_x());
        assert_eq!(rest.morph, 0.0);
        assert!(!glide.step(Instant::now()));
    }

    #[test]
    fn glass_icon_segmented_renders_icons_pill_and_focus_ring() {
        let (w, h) = (140usize, 48usize);
        let mut pixels = vec![0xFF_FBFBFBu32; w * h];
        let mut canvas = Canvas::new(&mut pixels, w, h);
        let mut icons = ToolbarIconAtlas::new();
        let tokens = ThemeTokens::light();
        let track = RectF::new(10.0, 10.0, 120.0, 28.0);
        let segments = [
            GlassIconSegment {
                rect: RectF::new(13.0, 13.0, 38.0, 22.0),
                icon: ToolbarIconKind::ViewIcons,
                hover: 0.0,
                focused: false,
                dimmed: false,
            },
            GlassIconSegment {
                rect: RectF::new(51.0, 13.0, 38.0, 22.0),
                icon: ToolbarIconKind::ViewList,
                hover: 0.5,
                focused: true,
                dimmed: false,
            },
            GlassIconSegment {
                rect: RectF::new(89.0, 13.0, 38.0, 22.0),
                icon: ToolbarIconKind::ViewColumns,
                hover: 0.0,
                focused: false,
                dimmed: false,
            },
        ];
        let pill = Some(PillMotion {
            center: segments[0].rect.center_x(),
            width: segments[0].rect.width,
            morph: 0.0,
            stretch: 0.0,
        });
        draw_glass_icon_segmented(
            &mut canvas,
            &mut icons,
            track,
            &segments,
            pill,
            13.0,
            GlassProfile::default(),
            &tokens,
            1.0,
        );
        // Focus ring right above middle segment should carry accent blue.
        let sample = pixels[11 * w + 70];
        let b = (sample & 0xFF) as i32;
        let r = ((sample >> 16) & 0xFF) as i32;
        assert!(b - r > 20, "expected focus ring blue over middle icon segment: {sample:08X}");
    }
}
