//! Drawing of the Timer, Stopwatch and World Clock sections: the card that starts a timer and
//! the timers' rings, the stopwatch's readout, round buttons and laps, the cities' clock faces
//! and the card that finds a city.

use std::f32::consts::TAU;

use mako_ui::canvas::{Canvas, ClipRect as RenderClip};
use mako_ui::color::{blend_straight, with_alpha};
use mako_ui::geom::inflate;
use mako_ui::icons::{ToolbarIconKind, blit_toolbar_icon};
use mako_ui::sdf::segment;
use mako_ui::text::FontFace;
use mako_ui::tokens::ThemeTokens as Palette;
use mako_ui::widgets::text_field::FieldStyle;
use shell_core::calendar::cities::find_city;
use shell_core::calendar::clocks::{
    format_countdown, format_duration, format_offset, format_stopwatch,
};
use shell_core::calendar::text::format_time;
use shell_core::calendar::{Section, TimeOfDay, TimerState, WorldClock};
use shell_ui::RectF;

use super::super::glyphs::Glyph;
use super::super::layout::{Hit, Layout};
use super::super::stopwatch::{StopwatchHit, best_and_worst};
use super::super::timers::{
    ComposerField, ComposerLayout, PRESETS, RING_WIDTH, TimerAction, TimerHit, TimerRow, actions,
};
use super::super::world::{CityPicker, CityRow, PickerLayout, WorldHit, WorldNow};
use super::{Scene, View, card_veil, drop_shadow, focus_ring, section_tile, today_red, visible};
use mako_ui::widgets::button::{ButtonMotion, ButtonTone};
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;

/// What a button's colour says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    /// Start, resume, repeat: green.
    Go,
    /// Pause: orange.
    Hold,
    /// Stop, delete: red.
    Stop,
    /// Cancel, lap, reset, a shortcut: no colour of its own.
    Plain,
}

const fn green(dark: bool) -> u32 {
    if dark { 0xFF_30D158 } else { 0xFF_34C759 }
}

const fn orange(dark: bool) -> u32 {
    if dark { 0xFF_FF9F0A } else { 0xFF_FF9500 }
}

fn tone_color(tone: Tone, dark: bool) -> Option<u32> {
    match tone {
        Tone::Go => Some(green(dark)),
        Tone::Hold => Some(orange(dark)),
        Tone::Stop => Some(today_red(dark)),
        Tone::Plain => None,
    }
}

/// A colour deep enough (or, in the dark, light enough) to read on its own tint.
fn ink_of(color: u32, dark: bool) -> u32 {
    if dark {
        blend_straight(color, 0xFF_FFFFFF, 0.12)
    } else {
        blend_straight(color, 0xFF_000000, 0.24)
    }
}

fn action_label(action: TimerAction, view: &View<'_>) -> &'static str {
    let strings = view.strings;
    match action {
        TimerAction::Start => strings.start,
        TimerAction::Pause => strings.pause,
        TimerAction::Resume => strings.resume,
        TimerAction::Repeat => strings.restart,
        TimerAction::Cancel => strings.cancel,
        TimerAction::Delete => strings.delete,
    }
}

const fn action_tone(action: TimerAction) -> Tone {
    match action {
        TimerAction::Start | TimerAction::Resume | TimerAction::Repeat => Tone::Go,
        TimerAction::Pause => Tone::Hold,
        TimerAction::Cancel => Tone::Plain,
        TimerAction::Delete => Tone::Stop,
    }
}

/// An arc of a ring from twelve o'clock, clockwise, over `sweep` of a turn, with round ends:
/// `radius` to the middle of its stroke, `width` across it.
fn draw_arc(
    canvas: &mut Canvas<'_>,
    (cx, cy): (f32, f32),
    radius: f32,
    width: f32,
    sweep: f32,
    argb: u32,
) {
    if sweep <= 0.0 {
        return;
    }
    let half = width * 0.5;
    let reach = radius + half + 1.0;
    let bounds = RectF::new(cx - reach, cy - reach, reach * 2.0, reach * 2.0);
    if sweep >= 1.0 {
        canvas.fill_sdf(bounds, argb, |x, y| {
            ((x - cx).hypot(y - cy) - radius).abs() - half
        });
        return;
    }
    let end = sweep * TAU;
    let (ex, ey) = (cx + radius * end.sin(), cy - radius * end.cos());
    let (sx, sy) = (cx, cy - radius);
    canvas.fill_sdf(bounds, argb, |x, y| {
        let (dx, dy) = (x - cx, y - cy);
        // From twelve o'clock, clockwise (y grows downwards).
        let angle = dx.atan2(-dy).rem_euclid(TAU);
        if angle <= end {
            (dx.hypot(dy) - radius).abs() - half
        } else {
            (x - sx).hypot(y - sy).min((x - ex).hypot(y - ey)) - half
        }
    });
}

/// A clock's hand from the middle, `angle` from twelve o'clock.
fn draw_hand(
    canvas: &mut Canvas<'_>,
    (cx, cy): (f32, f32),
    angle: f32,
    length: f32,
    width: f32,
    argb: u32,
) {
    let (ex, ey) = (cx + length * angle.sin(), cy - length * angle.cos());
    let pad = width + 1.0;
    let bounds = RectF::new(
        cx.min(ex) - pad,
        cy.min(ey) - pad,
        (cx - ex).abs() + pad * 2.0,
        (cy - ey).abs() + pad * 2.0,
    );
    canvas.fill_sdf(bounds, argb, |x, y| {
        segment(x, y, cx, cy, ex, ey) - width * 0.5
    });
}

/// A small clock face at `time`: light by day, dark by night.
fn draw_dial(canvas: &mut Canvas<'_>, rect: RectF, time: TimeOfDay, palette: &Palette, s: f32) {
    let night = time.hour < 6 || time.hour >= 18;
    let (face, ink, tick) = if night {
        (0xFF_161618, 0xFF_F2F2F7, 0x8C_FFFFFF)
    } else {
        (0xFF_FFFFFF, 0xFF_1C1C1E, 0x7A_000000)
    };
    let (cx, cy, r) = (rect.center_x(), rect.center_y(), rect.width * 0.5);
    canvas.draw_rounded_shadow(rect, r, 3.0 * s, 1.0 * s, 0x2E_000000);
    canvas.fill_circle(cx, cy, r, face);
    canvas.stroke_rounded_rect_specular(rect, r, palette.card_rim, palette.card_rim_low);
    if night {
        // A thin light rim, so the dark face stands out on a dark card too.
        let rim = (1.0 * s).max(1.0);
        draw_arc(canvas, (cx, cy), r - rim * 0.5, rim, 1.0, 0x40_FFFFFF);
    }
    for hour in 0..12 {
        let angle = hour as f32 * TAU / 12.0;
        let at = r - 5.0 * s;
        let dot = if hour % 3 == 0 { 1.4 } else { 0.9 } * s;
        canvas.fill_circle(cx + at * angle.sin(), cy - at * angle.cos(), dot, tick);
    }
    let minutes = time.minutes() as f32;
    draw_hand(
        canvas,
        (cx, cy),
        minutes / 720.0 * TAU,
        r * 0.5,
        2.4 * s,
        ink,
    );
    draw_hand(
        canvas,
        (cx, cy),
        minutes % 60.0 / 60.0 * TAU,
        r * 0.74,
        1.6 * s,
        ink,
    );
    canvas.fill_circle(cx, cy, 2.4 * s, orange(night));
}

impl Scene {
    /// How the Timer's and the city picker's text fields are drawn: the duration large.
    pub(in crate::calendar) fn clock_field_style(
        large: bool,
        palette: &Palette,
        s: f32,
    ) -> FieldStyle {
        FieldStyle {
            face: FontFace::Regular,
            size_px: ((if large { 30.0 } else { 13.0 }) * s).round(),
            text: palette.primary,
            placeholder: with_alpha(palette.secondary, 0.6),
            selection: with_alpha(palette.blue, 0.34),
            caret: palette.blue,
        }
    }

    /// A section's picture, title and hint when it has nothing to list.
    #[allow(clippy::too_many_arguments)]
    fn draw_empty(
        &mut self,
        canvas: &mut Canvas<'_>,
        section: Section,
        [tile, title, hint]: [RectF; 3],
        title_text: &str,
        hint_text: &str,
        palette: &Palette,
        s: f32,
    ) {
        let (glyph, color) = section_tile(section);
        let radius = (12.0 * s).round();
        canvas.draw_rounded_shadow(tile, radius, 4.0 * s, 1.0 * s, 0x2A_000000);
        canvas.fill_rounded_rect(tile, radius, color);
        canvas.stroke_rounded_rect_specular(tile, radius, 0x55_FFFFFF, 0x1A_000000);
        self.blit_glyph(
            canvas,
            glyph,
            (32.0 * s).round() as u32,
            tile.center_x(),
            tile.center_y(),
            0xFF_FFFFFF,
        );
        self.text.draw_text_centered(
            canvas,
            title_text,
            title,
            FontFace::Semibold,
            (17.0 * s).round(),
            palette.primary,
        );
        self.text.draw_text_centered(
            canvas,
            hint_text,
            hint,
            FontFace::Regular,
            (12.5 * s).round(),
            palette.secondary,
        );
    }

    /// A card of the list: shadow, fill, a wash under the pointer, rim and focus ring. One that
    /// does something (`hit`) rises a little under the pointer, its shadow growing, and settles
    /// when pressed, on springs.
    fn draw_card(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        hit: Option<Hit>,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let radius = (14.0 * s).round();
        let motion = hit.map_or(ButtonMotion::default(), |hit| view.motion(hit));
        let lift = (motion.hover - motion.press.max(0.0) * 0.7).clamp(0.0, 1.0);
        let rest = if hit.is_some() { 0.85 } else { 1.0 };
        drop_shadow(
            canvas,
            rect,
            radius,
            (6.0 + 6.0 * lift) * s,
            (1.0 + 2.0 * lift) * s,
            with_alpha(palette.panel_shadow, rest + (1.0 - rest) * lift),
        );
        canvas.fill_rounded_rect(rect, radius, palette.card);
        let lit = 0.035 * motion.hover.clamp(0.0, 1.0) + 0.035 * motion.press.max(0.0);
        if lit > 0.001 {
            canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, lit));
        }
        canvas.stroke_rounded_rect_specular(rect, radius, palette.card_rim, palette.card_rim_low);
        if let Some(hit) = hit
            && view.focused(hit)
        {
            focus_ring(canvas, rect, radius, with_alpha(palette.blue, 0.75), s);
        }
    }

    /// A Liquid Glass capsule (or, `round`, a circle) with its word: clear glass, or glass with
    /// the cast of its colour. It lights under the pointer and swells when pressed, on springs.
    #[allow(clippy::too_many_arguments)]
    fn action_button(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        round: bool,
        label: &str,
        tone: Tone,
        hit: Hit,
        enabled: bool,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let dark = view.state.dark();
        let radius = if round {
            rect.width * 0.5
        } else {
            (rect.height * 0.5).round()
        };
        let color = tone_color(tone, dark);
        let drawn = self.glass_button(
            canvas,
            rect,
            radius,
            hit,
            color.map_or(ButtonTone::Plain, ButtonTone::Tinted),
            view.focused(hit),
            !enabled,
            view,
            palette,
            s,
        );
        let ink = color.map_or(palette.primary, |color| ink_of(color, dark));
        let ink = if enabled { ink } else { with_alpha(ink, 0.38) };
        let size = if round { 14.0 } else { 12.5 };
        self.text.draw_text_centered(
            canvas,
            label,
            drawn,
            FontFace::Semibold,
            (size * s).round(),
            ink,
        );
    }

    pub(super) fn draw_timers(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let Some(timers) = layout.timers.as_ref() else {
            return;
        };
        if let Some(composer) = view.clocks.composer {
            self.draw_composer(canvas, &timers.composer, composer, view, palette, s);
        }
        if let Some(empty) = timers.empty {
            self.draw_empty(
                canvas,
                Section::Timer,
                empty,
                view.strings.no_timers,
                view.strings.no_timers_hint,
                palette,
                s,
            );
        }
        let mut clipped = canvas.with_clip(RenderClip::from_rect_f(inflate(timers.area, 4.0 * s)));
        for row in &timers.rows {
            if visible(&clipped, inflate(row.rect, 4.0 * s)) {
                self.draw_timer_row(&mut clipped, row, view, palette, s);
            }
        }
        if timers.max_scroll > 0.5 && view.scroll.timers_alpha > 0.01 {
            draw_overlay_scrollbar(
                canvas,
                timers.area,
                view.scroll.timers * s,
                timers.max_scroll * s,
                view.scroll.timers_alpha,
                false,
                palette,
                s,
            );
        }
    }

    /// The card that starts a timer: the duration, a name, Start and the shortcuts.
    fn draw_composer(
        &mut self,
        canvas: &mut Canvas<'_>,
        card: &ComposerLayout,
        composer: &super::super::timers::TimerComposer,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let dark = view.state.dark();
        self.draw_card(canvas, card.card, None, view, palette, s);
        let well = with_alpha(palette.primary, if dark { 0.1 } else { 0.06 });
        let well_hover = with_alpha(palette.primary, if dark { 0.15 } else { 0.1 });
        for (field, large) in [
            (ComposerField::Duration, true),
            (ComposerField::Label, false),
        ] {
            let hit = Hit::Timer(TimerHit::Composer(field));
            let rect = card.field(field);
            let focused = view.focused(hit);
            let radius = (if large { 12.0 } else { 8.0 } * s).round();
            canvas.fill_rounded_rect(
                rect,
                radius,
                if focused || view.hovered(hit) {
                    well_hover
                } else {
                    well
                },
            );
            if field == ComposerField::Duration && composer.invalid {
                focus_ring(canvas, rect, radius, with_alpha(today_red(dark), 0.85), s);
            } else if focused {
                focus_ring(canvas, rect, radius, with_alpha(palette.blue, 0.8), s);
            }
            if let Some(text) = composer.text_field(field) {
                let style = Self::clock_field_style(large, palette, s);
                text.draw(
                    &mut self.text,
                    canvas,
                    ComposerLayout::text_rect(rect, s),
                    &style,
                    focused,
                    if large {
                        view.strings.duration_placeholder
                    } else {
                        view.strings.label
                    },
                );
            }
        }
        self.action_button(
            canvas,
            card.start,
            false,
            view.strings.start,
            Tone::Go,
            Hit::Timer(TimerHit::Composer(ComposerField::Start)),
            true,
            view,
            palette,
            s,
        );
        for (index, &minutes) in PRESETS.iter().enumerate() {
            let label = format_duration(minutes * 60_000, view.strings.lang);
            self.action_button(
                canvas,
                card.presets[index],
                false,
                &label,
                Tone::Plain,
                Hit::Timer(TimerHit::Composer(ComposerField::Preset(index))),
                true,
                view,
                palette,
                s,
            );
        }
    }

    fn draw_timer_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &TimerRow,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let Some(timer) = view.data.timer(row.id) else {
            return;
        };
        let dark = view.state.dark();
        let now = view.clocks.now_ms;
        let finished = timer.is_finished(now);
        self.draw_card(canvas, row.rect, None, view, palette, s);

        // The ring: what is left of it, coloured by what the timer is doing.
        let color = match timer.state {
            _ if finished => today_red(dark),
            TimerState::Running { .. } => green(dark),
            TimerState::Paused { .. } => orange(dark),
            TimerState::Idle => with_alpha(green(dark), 0.55),
        };
        let width = (RING_WIDTH * s).round();
        let center = (row.ring.center_x(), row.ring.center_y());
        let radius = row.ring.width * 0.5 - width * 0.5;
        let track = with_alpha(palette.primary, if dark { 0.14 } else { 0.09 });
        draw_arc(canvas, center, radius, width, 1.0, track);
        draw_arc(canvas, center, radius, width, timer.left(now), color);
        self.blit_glyph(
            canvas,
            Glyph::Timer,
            (22.0 * s).round() as u32,
            center.0,
            center.1,
            with_alpha(color, 0.85),
        );

        let ink = match timer.state {
            _ if finished => today_red(dark),
            TimerState::Idle => with_alpha(palette.primary, 0.62),
            _ => palette.primary,
        };
        self.text.draw_text_in_rect(
            canvas,
            &format_countdown(timer.remaining_ms(now)),
            row.time,
            FontFace::Regular,
            (36.0 * s).round(),
            ink,
        );
        let strings = view.strings;
        let name = if timer.label.trim().is_empty() {
            strings.timer
        } else {
            timer.label.trim()
        };
        let length = format_duration(timer.duration_ms, strings.lang);
        let detail = match timer.state {
            _ if finished => format!("{} · {name}", strings.timer_done),
            TimerState::Paused { .. } => format!("{} · {name} · {length}", strings.paused),
            _ => format!("{name} · {length}"),
        };
        let size = (12.5 * s).round();
        let detail = self
            .text
            .ellipsize(&detail, FontFace::Regular, size, row.detail.width);
        self.text.draw_text_in_rect(
            canvas,
            &detail,
            row.detail,
            FontFace::Regular,
            size,
            if finished {
                today_red(dark)
            } else {
                palette.secondary
            },
        );

        let (primary, secondary) = actions(timer, now);
        for (rect, action, hit) in [
            (row.primary, primary, TimerHit::Primary(row.id)),
            (row.secondary, secondary, TimerHit::Secondary(row.id)),
        ] {
            self.action_button(
                canvas,
                rect,
                false,
                action_label(action, view),
                action_tone(action),
                Hit::Timer(hit),
                true,
                view,
                palette,
                s,
            );
        }
    }

    /// Draws `text` in `rect` with each digit in a cell as wide as the widest digit, so a
    /// running readout does not shift sideways as its digits change. `align` places it: 0 at
    /// the left, 0.5 in the middle, 1 at the right.
    fn draw_tabular(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        size: f32,
        argb: u32,
        align: f32,
    ) {
        let face = FontFace::Regular;
        let cell = ('0'..='9')
            .map(|digit| {
                self.text
                    .measure_width(digit.encode_utf8(&mut [0; 4]), face, size)
            })
            .fold(0.0_f32, f32::max);
        // Measured twice rather than kept: a running stopwatch draws this every frame, and
        // a frame allocates nothing.
        let mut total = 0.0;
        for ch in text.chars() {
            total += if ch.is_ascii_digit() {
                cell
            } else {
                self.text
                    .measure_width(ch.encode_utf8(&mut [0; 4]), face, size)
            };
        }
        let mut x = (rect.x + (rect.width - total) * align).max(rect.x).round();
        let mut clipped = canvas.with_clip(RenderClip::from_rect_f(rect));
        for ch in text.chars() {
            let own = self
                .text
                .measure_width(ch.encode_utf8(&mut [0; 4]), face, size);
            let width = if ch.is_ascii_digit() { cell } else { own };
            let at = (x + (width - own) * 0.5).round();
            // Room past the glyph's advance for its edge.
            let slot = RectF::new(at, rect.y, own + size * 0.25, rect.height);
            self.text.draw_text_in_rect(
                &mut clipped,
                ch.encode_utf8(&mut [0; 4]),
                slot,
                face,
                size,
                argb,
            );
            x += width;
        }
    }

    pub(super) fn draw_stopwatch(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let Some(page) = layout.stopwatch.as_ref() else {
            return;
        };
        let dark = view.state.dark();
        let strings = view.strings;
        let stopwatch = &view.data.stopwatch;
        let now = view.clocks.now_ms;
        let elapsed = stopwatch.elapsed_ms(now);
        self.draw_tabular(
            canvas,
            &format_stopwatch(elapsed, strings.lang),
            page.readout,
            (64.0 * s).round(),
            palette.primary,
            0.5,
        );
        let running = stopwatch.is_running();
        self.action_button(
            canvas,
            page.left,
            true,
            if running { strings.lap } else { strings.reset },
            Tone::Plain,
            Hit::Stopwatch(StopwatchHit::Left),
            page.left_enabled,
            view,
            palette,
            s,
        );
        let (label, tone) = if running {
            (strings.stop, Tone::Stop)
        } else {
            (strings.start, Tone::Go)
        };
        self.action_button(
            canvas,
            page.right,
            true,
            label,
            tone,
            Hit::Stopwatch(StopwatchHit::Right),
            true,
            view,
            palette,
            s,
        );

        // The laps: the one under way on top, then the marked ones, newest first. The best is
        // green and the worst red, once there are two to tell apart.
        let marked = stopwatch.laps.last().copied().unwrap_or(0);
        // Worked out only when a marked lap is drawn: a running stopwatch's frames redraw the
        // lap under way alone.
        let mut marked_laps = None;
        let mut list = canvas.with_clip(RenderClip::from_rect_f(page.laps));
        let line = palette.separator;
        if !page.rows.is_empty() {
            list.fill_rect(
                RectF::new(
                    page.laps.x,
                    page.laps.y,
                    page.laps.width,
                    s.round().max(1.0),
                ),
                line,
            );
        }
        let size = (14.0 * s).round();
        let inset = (12.0 * s).round();
        for row in &page.rows {
            if !visible(&list, row.rect) {
                continue;
            }
            let (ms, color) = if row.current {
                (elapsed.saturating_sub(marked), palette.primary)
            } else {
                let index = row.number - 1;
                let (laps, extremes) = marked_laps.get_or_insert_with(|| {
                    let laps = stopwatch.lap_times();
                    let extremes = best_and_worst(&laps);
                    (laps, extremes)
                });
                let color = match *extremes {
                    Some((best, _)) if best == index => green(dark),
                    Some((_, worst)) if worst == index => today_red(dark),
                    _ => palette.primary,
                };
                (laps.get(index).copied().unwrap_or(0), color)
            };
            let text = RectF::new(
                row.rect.x + inset,
                row.rect.y,
                row.rect.width - inset * 2.0,
                row.rect.height,
            );
            self.text.draw_text_in_rect(
                &mut list,
                &format!("{} {}", strings.lap, row.number),
                text,
                FontFace::Regular,
                size,
                color,
            );
            self.draw_tabular(
                &mut list,
                &format_stopwatch(ms, strings.lang),
                text,
                size,
                color,
                1.0,
            );
            list.fill_rect(
                RectF::new(
                    row.rect.x,
                    row.rect.bottom() - s.round().max(1.0),
                    row.rect.width,
                    s.round().max(1.0),
                ),
                line,
            );
        }
        if page.max_scroll > 0.5 && view.scroll.laps_alpha > 0.01 {
            draw_overlay_scrollbar(
                &mut list,
                page.laps,
                view.scroll.laps * s,
                page.max_scroll * s,
                view.scroll.laps_alpha,
                false,
                palette,
                s,
            );
        }
    }

    pub(super) fn draw_world(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let Some(world) = layout.world.as_ref() else {
            return;
        };
        if let Some(empty) = world.empty {
            self.draw_empty(
                canvas,
                Section::WorldClock,
                empty,
                view.strings.no_cities,
                view.strings.no_cities_hint,
                palette,
                s,
            );
        }
        if let Some(now) = view.clocks.world {
            let mut clipped =
                canvas.with_clip(RenderClip::from_rect_f(inflate(world.area, 4.0 * s)));
            for row in &world.rows {
                let city = view.data.world_clocks.iter().find(|city| city.id == row.id);
                if let Some(city) = city
                    && visible(&clipped, inflate(row.rect, 4.0 * s))
                {
                    self.draw_city_row(&mut clipped, row, city, now, view, palette, s);
                }
            }
            if world.max_scroll > 0.5 && view.scroll.world_alpha > 0.01 {
                draw_overlay_scrollbar(
                    canvas,
                    world.area,
                    view.scroll.world * s,
                    world.max_scroll * s,
                    view.scroll.world_alpha,
                    false,
                    palette,
                    s,
                );
            }
        }
        if view.veil {
            canvas.fill_rect(layout.pane, card_veil(view.state.dark()));
        }
    }

    /// "Hoje, +3 h": the city's day from the local one and how far its clock is.
    fn city_detail(time: Option<super::super::world::CityTime>, view: &View<'_>) -> String {
        let strings = view.strings;
        let Some(time) = time else {
            return "\u{2014}".into();
        };
        let day = match time.day {
            ..0 => strings.yesterday,
            0 => strings.today,
            _ => strings.tomorrow,
        };
        let offset = if time.diff == 0 {
            strings.same_time.to_string()
        } else {
            format_offset(time.diff, strings.lang)
        };
        format!("{day}, {offset}")
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_city_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &CityRow,
        city: &WorldClock,
        now: WorldNow,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let hit = Hit::World(WorldHit::Row(row.id));
        let remove = Hit::World(WorldHit::Remove(row.id));
        self.draw_card(canvas, row.rect, Some(hit), view, palette, s);
        let time = now.city(&city.zone);
        let lang = view.strings.lang;
        if let Some(time) = time {
            draw_dial(canvas, row.dial, time.at.time, palette, s);
        }
        let name = find_city(&city.city).map_or(city.city.as_str(), |known| known.name(lang));
        let size = (16.0 * s).round();
        let name = self
            .text
            .ellipsize(name, FontFace::Semibold, size, row.city.width);
        self.text.draw_text_in_rect(
            canvas,
            &name,
            row.city,
            FontFace::Semibold,
            size,
            palette.primary,
        );
        let detail_size = (12.5 * s).round();
        let detail = self.text.ellipsize(
            &Self::city_detail(time, view),
            FontFace::Regular,
            detail_size,
            row.detail.width,
        );
        self.text.draw_text_in_rect(
            canvas,
            &detail,
            row.detail,
            FontFace::Regular,
            detail_size,
            palette.secondary,
        );

        if let Some(time) = time {
            let text = format_time(time.at.time, view.state.h24);
            let (main, suffix) = match text.rsplit_once(' ') {
                Some((main, suffix)) if !view.state.h24 => (main.to_string(), suffix.to_string()),
                _ => (text.clone(), String::new()),
            };
            let size = (36.0 * s).round();
            let mut right = row.time;
            if !suffix.is_empty() {
                // "AM" small, on the time's line.
                let small = (16.0 * s).round();
                let width = self.text.measure_width(&suffix, FontFace::Regular, small);
                self.text.draw_text_right(
                    canvas,
                    &suffix,
                    RectF::new(
                        right.x,
                        right.y + (size - small) * 0.3,
                        right.width,
                        right.height,
                    ),
                    FontFace::Regular,
                    small,
                    palette.primary,
                );
                right.width = (right.width - width - 4.0 * s).max(1.0);
            }
            self.text.draw_text_right(
                canvas,
                &main,
                right,
                FontFace::Regular,
                size,
                palette.primary,
            );
        }

        // Remove shows under the pointer and with the keyboard on the city.
        let shown = [hit, remove]
            .iter()
            .any(|&each| view.hovered(each) || view.focused(each));
        if shown {
            // A drop of clear glass that turns red as the pointer comes onto it.
            let rect = row.remove;
            let dark = view.state.dark();
            let red = today_red(dark);
            let toward = view.motion(remove).hover.clamp(0.0, 1.0);
            let drawn = self.glass_button(
                canvas,
                rect,
                rect.width * 0.5,
                remove,
                ButtonTone::Tinted(with_alpha(red, toward)),
                view.focused(remove),
                false,
                view,
                palette,
                s,
            );
            self.blit_glyph(
                canvas,
                Glyph::Cross,
                (14.0 * s).round() as u32,
                drawn.center_x(),
                drawn.center_y(),
                with_alpha(
                    blend_straight(palette.primary, ink_of(red, dark), toward),
                    0.7 + 0.3 * toward,
                ),
            );
        }
    }

    /// The card that finds a city: a search field and what it finds, each with its time.
    pub(super) fn draw_city_picker(
        &mut self,
        canvas: &mut Canvas<'_>,
        card: &PickerLayout,
        picker: &CityPicker,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let state = view.state;
        let dark = state.dark();
        let strings = view.strings;
        let radius = (18.0 * s).round();
        drop_shadow(
            canvas,
            card.card,
            radius,
            48.0 * s,
            16.0 * s,
            if dark { 0x58_000000 } else { 0x2A_000000 },
        );
        drop_shadow(
            canvas,
            card.card,
            radius,
            7.0 * s,
            1.5 * s,
            if dark { 0x40_000000 } else { 0x1C_000000 },
        );
        let tint = if dark { 0xD6_2A2A2E } else { 0xDE_F6F6F8 };
        self.card_glass
            .panel(canvas, card.card, radius, s, state.appearance.glass, tint);
        canvas.stroke_rounded_rect_specular(
            card.card,
            radius,
            palette.panel_rim,
            palette.panel_rim_low,
        );
        let mut inner = canvas.with_clip(RenderClip::from_rect_f(card.card));
        let canvas = &mut inner;
        self.text.draw_text_centered(
            canvas,
            strings.add_city,
            card.heading,
            FontFace::Semibold,
            (14.5 * s).round(),
            palette.primary,
        );

        // The search field: always the one with the caret while the card is open.
        let search = card.search;
        let field_radius = (8.0 * s).round();
        canvas.fill_rounded_rect(
            search,
            field_radius,
            with_alpha(palette.primary, if dark { 0.12 } else { 0.07 }),
        );
        focus_ring(
            canvas,
            search,
            field_radius,
            with_alpha(palette.blue, 0.8),
            s,
        );
        let icon = (12.0 * s).round();
        blit_toolbar_icon(
            canvas,
            &mut self.icons,
            ToolbarIconKind::Search,
            icon as u32,
            search.x + (8.0 * s).round() + icon * 0.5,
            search.center_y(),
            with_alpha(palette.primary, 0.55),
        );
        let style = Self::clock_field_style(false, palette, s);
        picker.query.draw(
            &mut self.text,
            canvas,
            card.search_text(s),
            &style,
            state.focused,
            strings.search_city,
        );

        let mut list = canvas.with_clip(RenderClip::from_rect_f(card.list));
        if picker.results.is_empty() {
            self.text.draw_text_centered(
                &mut list,
                strings.no_results,
                RectF::new(
                    card.list.x,
                    card.list.y,
                    card.list.width,
                    (60.0 * s).round(),
                ),
                FontFace::Regular,
                (12.5 * s).round(),
                palette.secondary,
            );
            return;
        }
        let lang = strings.lang;
        let inset = (12.0 * s).round();
        for &(index, rect) in &card.rows {
            let Some(city) = picker.results.get(index) else {
                continue;
            };
            let highlighted = index == picker.highlighted;
            let hovered = view.hovered(Hit::World(WorldHit::Result(index)));
            let row_radius = (8.0 * s).round();
            let row = inflate(rect, -2.0 * s);
            if highlighted {
                list.fill_rounded_rect(row, row_radius, palette.blue);
            } else if hovered {
                list.fill_rounded_rect(
                    row,
                    row_radius,
                    with_alpha(palette.primary, if dark { 0.1 } else { 0.06 }),
                );
            }
            let (ink, sub) = if highlighted {
                (0xFF_FFFFFF, 0xCC_FFFFFF)
            } else {
                (palette.primary, palette.secondary)
            };
            let text = RectF::new(row.x + inset, row.y, row.width - inset * 2.0, row.height);
            let half = (row.height * 0.5).round();
            self.text.draw_text_in_rect(
                &mut list,
                city.name(lang),
                RectF::new(text.x, row.y + (3.0 * s).round(), text.width, half),
                FontFace::Semibold,
                (13.0 * s).round(),
                ink,
            );
            self.text.draw_text_in_rect(
                &mut list,
                city.country(lang),
                RectF::new(text.x, row.y + half - (2.0 * s).round(), text.width, half),
                FontFace::Regular,
                (11.5 * s).round(),
                sub,
            );
            if let Some(time) = view.clocks.world.and_then(|now| now.city(city.zone)) {
                self.text.draw_text_right(
                    &mut list,
                    &format_time(time.at.time, state.h24),
                    text,
                    FontFace::Regular,
                    (13.0 * s).round(),
                    sub,
                );
            }
        }
        if card.max_scroll > 0.5 && view.scroll.picker_alpha > 0.01 {
            draw_overlay_scrollbar(
                &mut list,
                card.list,
                picker.scroll * s,
                card.max_scroll * s,
                view.scroll.picker_alpha,
                false,
                palette,
                s,
            );
        }
    }
}
