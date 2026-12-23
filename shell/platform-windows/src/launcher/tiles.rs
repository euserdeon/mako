//! How the tiles of the launcher's actions page are drawn: each is a small picture of what it is
//! for, and shows how that stands now (the wallpaper there is, what is in the Trash, day or
//! night, the Dock's own apps).

use std::f32::consts::TAU;

use shell_core::i18n::settings_strings;
use shell_core::{LauncherTab, ui_strings};

use super::deeds::{Deed, PAD, corner};
use super::paint::{Baked, QUIET, Rgb, WHITE, covering, melted, write};
use super::side::Quick;
use super::{
    Control, LauncherPanel, PanelCanvas, PanelGlyph, TextAlign, UiRect, mix_rgb,
    prebake_rounded_bitmap,
};
use crate::trash_icon::generate_mako_trash_icon;
use crate::panel_glyphs::bell;

const ORANGE: Rgb = (255, 149, 0);
const INDIGO: Rgb = (94, 92, 230);
const NIGHT: Rgb = (22, 26, 62);
const DUSK: Rgb = (58, 62, 130);

/// The page's pictures are kept with the files', under names no file has.
pub(super) const WALLPAPER: &str = "?wallpaper";

/// The mini Dock's icons, in DIPs: as one looks with the pointer over its middle.
const WAVE: [f32; 7] = [30.0, 34.0, 43.0, 52.0, 43.0, 34.0, 30.0];

// Shapes, as how far a point is outside them, in DIPs.

fn circle(x: f32, y: f32, radius: f32) -> f32 {
    x.hypot(y) - radius
}

fn boxed(x: f32, y: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let (qx, qy) = (x.abs() - half_w + radius, y.abs() - half_h + radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

/// A line from `a` to `b`, round at its ends.
fn line(x: f32, y: f32, a: (f32, f32), b: (f32, f32), half: f32) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let along = ((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy).max(1.0e-4);
    let t = along.clamp(0.0, 1.0);
    (x - a.0 - dx * t).hypot(y - a.1 - dy * t) - half
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Goes over the pixels of `r` with each one's place in DIPs from its middle, and draws what
/// `ink` gives there: how covered it is, its colour and how opaque.
fn stamp(c: &mut PanelCanvas<'_>, r: UiRect, ink: impl Fn(f32, f32) -> (f32, Rgb, f32)) {
    let s = c.scale;
    let (cx, cy) = (c.ox + r.cx(), c.oy + r.cy());
    let (x0, x1, y0, y1) = c.clip_bounds(
        (c.ox + r.x).floor() as i32,
        (c.ox + r.right()).ceil() as i32,
        (c.oy + r.y).floor() as i32,
        (c.oy + r.bottom()).ceil() as i32,
    );
    for py in y0..=y1 {
        for px in x0..=x1 {
            let (x, y) = ((px as f32 + 0.5 - cx) / s, (py as f32 + 0.5 - cy) / s);
            let (far, rgb, alpha) = ink(x, y);
            let covered = (0.5 - far * s).clamp(0.0, 1.0);
            if covered * alpha > 0.004 {
                c.plot(px, py, covered, rgb, alpha);
            }
        }
    }
}

fn square(cx: f32, cy: f32, side: f32) -> UiRect {
    UiRect::new(cx - side * 0.5, cy - side * 0.5, side, side)
}

impl LauncherPanel {
    /// The timer's tile, then every other one where it is now, scrolled.
    pub(super) fn tiles(&self) -> Vec<(Option<Deed>, UiRect)> {
        let board = &self.plan.actions;
        let deeds = board.deeds.iter().map(|&(deed, r)| (Some(deed), r));
        std::iter::once((None, board.timer))
            .chain(deeds)
            .map(|(deed, r)| {
                let r = self.px(r);
                (deed, UiRect::new(r.x, r.y - self.scroll.value, r.w, r.h))
            })
            .collect()
    }

    /// Where the timer's dial is, and its name beside it.
    pub(super) fn dial_rects(&self) -> (UiRect, UiRect) {
        let s = self.scale;
        let r = self.tiles()[0].1;
        let side = r.h - 2.0 * PAD * s;
        let dial = UiRect::new(r.x + PAD * s, r.y + PAD * s, side, side);
        let x = dial.right() + 18.0 * s;
        let name = UiRect::new(x, dial.y + 2.0 * s, r.right() - PAD * s - x, 20.0 * s);
        (dial, name)
    }

    pub(super) fn draw_actions(&mut self, c: &mut PanelCanvas<'_>) {
        let t = ui_strings(self.lang);
        let name = LauncherTab::Actions.label(settings_strings(self.lang));
        self.draw_header(c, name, self.page_rect().y);
        self.draw_hint(c, name, t.launcher_actions_hint);
        let view = self.view_rect();
        c.clipped(view, |c| {
            for (deed, r) in self.tiles() {
                if r.bottom() > view.y && r.y < view.bottom() {
                    self.draw_tile(c, deed, r);
                }
            }
        });
        self.draw_scroll_bar(c);
    }

    /// A tile's name along its foot, with how it stands over it.
    fn draw_name(&self, c: &mut PanelCanvas<'_>, r: UiRect, name: &str, now: &str) {
        let s = self.scale;
        let ink = c.text_rgb();
        let (x, w) = (r.x + PAD * s, r.w - (PAD + 8.0) * s);
        let foot = UiRect::new(x, r.bottom() - 31.0 * s, w, 18.0 * s);
        if now.is_empty() {
            write(c, name, foot, (true, 13.0), TextAlign::Left, ink, 0.97);
            return;
        }
        let over = UiRect::new(x, foot.y - 14.0 * s, w, 18.0 * s);
        write(c, name, over, (true, 13.0), TextAlign::Left, ink, 0.97);
        let foot = UiRect::new(x, foot.y + 3.0 * s, w, 16.0 * s);
        write(c, now, foot, (false, 11.5), TextAlign::Left, ink, QUIET);
    }

    fn draw_tile(&mut self, c: &mut PanelCanvas<'_>, deed: Option<Deed>, r: UiRect) {
        let t = ui_strings(self.lang);
        let s = self.scale;
        let ink = c.text_rgb();
        let Some(deed) = deed else {
            self.draw_dial(c);
            return;
        };
        // The middle of what is left over the name, and how large a picture fits there.
        let art = ((r.h / s - 46.0) * 0.92).min(86.0);
        let (cx, cy) = (r.cx(), r.y + (r.h - 34.0 * s) * 0.5 + 3.0 * s);
        match deed {
            Deed::Timer(minutes) => {
                let text = minutes.to_string();
                write(c, &text, r, (true, 14.5), TextAlign::Center, ink, 0.95);
            }
            Deed::Stopwatch => {
                c.draw_glyph(PanelGlyph::Stopwatch, r.cx(), r.cy(), 21.0 * s, ink, 0.92);
            }
            Deed::Wallpaper => self.draw_wallpaper(c, r),
            Deed::Capture => {
                draw_finder(c, (cx, cy), art, ink);
                self.draw_name(c, r, t.launcher_action_capture, "");
            }
            Deed::Look => {
                draw_day_and_night(c, (cx, cy), art, self.side.shift(Quick::Look));
                self.draw_name(c, r, t.launcher_action_look, "");
            }
            Deed::Focus => {
                let on = self.side.shift(Quick::Focus);
                draw_bell(c, (cx, cy - 4.0 * s), art, on, ink);
                let now = if on > 0.5 { t.on_label } else { t.off_label };
                self.draw_name(c, r, t.launcher_action_dnd, now);
            }
            Deed::Downloads => {
                draw_sheets(c, (cx, cy), art);
                self.draw_name(c, r, t.go_downloads, "");
            }
            Deed::Dock => {
                self.draw_wave(c, r);
                self.draw_name(c, r, t.launcher_action_dock, "");
            }
            Deed::Trash => {
                let bin = self.side.trash;
                let full = bin.is_some_and(|bin| bin.is_full);
                let side = ((art * 0.94) * s).round() as usize;
                let baked = self.kept(&format!("?trash {full}"), (side, side), |_| {
                    Some(generate_mako_trash_icon(side as u32, full).bgra_premul.to_vec())
                });
                if let Some(pixels) = baked {
                    let at = square(cx.round(), (cy - 7.0 * s).round(), side as f32);
                    c.blit_premul_rect(&pixels, side, side, at);
                }
                let now = match bin.map(|bin| bin.item_count) {
                    None => String::new(),
                    Some(0) => t.launcher_trash_empty.to_owned(),
                    Some(1) => t.stack_item_count_one.to_owned(),
                    Some(many) => t.stack_item_count_many.replace("{0}", &many.to_string()),
                };
                self.draw_name(c, r, t.launcher_action_trash, &now);
            }
            Deed::Calendar | Deed::Lock | Deed::Customize => {
                let (glyph, name) = match deed {
                    Deed::Calendar => (PanelGlyph::Calendar, t.launcher_action_calendar),
                    Deed::Lock => (PanelGlyph::Lock, t.lock_screen),
                    _ => (PanelGlyph::Sliders, t.launcher_action_customize),
                };
                c.draw_glyph(glyph, r.x + 22.0 * s, r.cy(), 17.0 * s, ink, 0.92);
                let text = UiRect::new(r.x + 40.0 * s, r.y, r.w - 50.0 * s, r.h);
                write(c, name, text, (true, 12.5), TextAlign::Left, ink, 0.95);
            }
        }
    }

    /// A picture of the page's own, made once at each size: `None` while there is nothing of it.
    fn kept(
        &mut self,
        name: &str,
        size: (usize, usize),
        make: impl FnOnce(&mut Self) -> Option<Vec<u32>>,
    ) -> Option<Vec<u32>> {
        if let Some(baked) = self.covers.get(name).filter(|baked| baked.size == size) {
            return Some(baked.pixels.clone());
        }
        let pixels = make(self)?;
        let baked = Baked {
            size,
            pixels: pixels.clone(),
        };
        self.covers.insert(name.to_owned(), baked);
        Some(pixels)
    }

    /// The dial: a mark a minute, lit as far as the time pointed at goes round it.
    fn draw_dial(&self, c: &mut PanelCanvas<'_>) {
        let t = ui_strings(self.lang);
        let s = self.scale;
        let ink = c.text_rgb();
        let (dial, name) = self.dial_rects();
        let minutes = self.dial.value;
        let radius = dial.w * 0.5 / s - 1.5;
        stamp(c, dial, |x, y| {
            let turn = (x.atan2(-y) / TAU).rem_euclid(1.0);
            let at = (turn * 60.0).round();
            let (sin, cos) = (at / 60.0 * TAU).sin_cos();
            // Turned back to noon, where the mark is upright.
            let (mx, my) = (x * cos + y * sin, y * cos - x * sin);
            let hour = (at as i32) % 5 == 0;
            let (from, half) = if hour { (10.5, 1.15) } else { (7.5, 0.8) };
            let far = line(mx, my, (0.0, -radius + from), (0.0, -radius + 1.0), half);
            let lit = (minutes - at.rem_euclid(60.0) + 0.5).clamp(0.0, 1.0);
            (far, mix_rgb(ink, ORANGE, lit), mix(if hour { 0.5 } else { 0.28 }, 1.0, lit))
        });
        let shown = format!("{:.0}", minutes);
        let size = radius * 0.72;
        let number = UiRect::new(dial.x, dial.cy() - size * 0.78 * s, dial.w, size * 1.24 * s);
        write(c, &shown, number, (true, size), TextAlign::Center, ink, 0.97);
        let unit = UiRect::new(dial.x, dial.cy() + size * 0.36 * s, dial.w, 14.0 * s);
        let quiet = (true, (radius * 0.24).max(9.5));
        write(c, t.launcher_action_minutes, unit, quiet, TextAlign::Center, ink, QUIET);
        let text = if self.active == Some(Control::Deed(Deed::Stopwatch)) {
            t.launcher_action_stopwatch
        } else {
            t.launcher_action_timer
        };
        write(c, text, name, (true, 14.0), TextAlign::Left, ink, 0.97);
    }

    /// The desktop's wallpaper as it is now, its name over its foot.
    fn draw_wallpaper(&mut self, c: &mut PanelCanvas<'_>, r: UiRect) {
        let s = self.scale;
        let size = (r.w.round() as usize, r.h.round() as usize);
        let radius = corner(r.h / s) * s;
        let path = self.wallpaper.clone();
        let look = path.and_then(|path| self.look_at(&path, size.0.min(640) as u32));
        let look = look.filter(|look| look.thumbnail);
        // Mako's own colours until it is here.
        let name = if look.is_some() { WALLPAPER } else { "?no wallpaper" };
        let pixels = self.kept(name, size, |_| {
            let mut pixels = match look {
                Some(look) => covering(&look.picture, size, radius).pixels,
                None => melted(size, radius).pixels,
            };
            // Darker toward its foot, for the name there.
            for (row, line) in pixels.chunks_mut(size.0).enumerate() {
                let down = (row as f32 / size.1 as f32 - 0.48).max(0.0) / 0.52;
                let keep = ((1.0 - 0.58 * down * (2.0 - down)) * 256.0) as u32;
                for pixel in line {
                    let part = |shift: u32| ((((*pixel >> shift) & 0xFF) * keep) >> 8) << shift;
                    *pixel = (*pixel & 0xFF00_0000) | part(16) | part(8) | part(0);
                }
            }
            Some(pixels)
        });
        if let Some(pixels) = pixels {
            let at = UiRect::new(r.x.round(), r.y.round(), size.0 as f32, size.1 as f32);
            c.blit_premul_rect(&pixels, size.0, size.1, at);
        }
        // It covers its glass: the light along its edge, and the pointer on it, are drawn.
        let pointed = self.active == Some(Control::Deed(Deed::Wallpaper));
        if pointed {
            c.fill_rounded_rect(r, radius, WHITE, 0.12);
        }
        let rim = r.inflate(-0.6 * s);
        let light = if pointed { 0.62 } else { 0.34 };
        c.stroke_rounded_rect(rim, radius - 0.6 * s, 1.2 * s, WHITE, light);
        let t = ui_strings(self.lang);
        let foot = UiRect::new(r.x + PAD * s, r.bottom() - 32.0 * s, r.w - 60.0 * s, 20.0 * s);
        write(c, t.launcher_action_wallpaper, foot, (true, 14.0), TextAlign::Left, WHITE, 0.98);
        let x = r.right() - 20.0 * s;
        c.draw_glyph(PanelGlyph::ChevronRight, x, foot.cy(), 11.0 * s, WHITE, 0.85);
    }

    /// A small Dock of the apps used most, swelling as the Dock does under the pointer.
    fn draw_wave(&mut self, c: &mut PanelCanvas<'_>, r: UiRect) {
        let s = self.scale;
        let fit = ((r.h / s - 50.0) / 62.0).min((r.w / s - 60.0) / 290.0).min(1.15);
        let all = if self.most_used.is_empty() { &self.apps } else { &self.most_used };
        let apps: Vec<String> = all
            .iter()
            .take(WAVE.len())
            .map(|&i| self.catalog[i].target.clone())
            .collect();
        // Fewer apps keep the middle of the wave.
        let sizes = &WAVE[(WAVE.len() - apps.len()) / 2..];
        let gap = 5.0 * fit * s;
        let wide: f32 = sizes.iter().take(apps.len()).map(|size| size * fit * s + gap).sum();
        let foot = r.bottom() - 43.0 * s;
        let pill_h = 41.0 * fit * s;
        let pill = UiRect::new(
            r.cx() - wide * 0.5 - 6.0 * s,
            foot - pill_h + 5.0 * fit * s,
            wide + 12.0 * s,
            pill_h,
        );
        let (fill, rim) = if c.dark { (0.13, 0.30) } else { (0.36, 0.80) };
        c.fill_rounded_rect(pill, pill.h * 0.36, WHITE, fill);
        let edge = pill.inflate(-0.5 * s);
        c.stroke_rounded_rect(edge, edge.h * 0.36, s, WHITE, rim);
        let mut x = pill.x + 6.0 * s + gap * 0.5;
        let read_at = (self.plan.app_icon * s).round() as u32;
        for (target, size) in apps.iter().zip(sizes) {
            let side = (size * fit * s).round();
            let cells = side as usize;
            let at = UiRect::new(x.round(), (foot - side).round(), side, side);
            let pixels = self.kept(&format!("?dock {cells} {target}"), (cells, cells), |panel| {
                let icon = panel.icon(target, false, read_at)?;
                icon.is_valid()
                    .then(|| prebake_rounded_bitmap(&icon, cells, cells, 0.0))
            });
            match pixels {
                Some(pixels) => c.blit_premul_rect(&pixels, cells, cells, at),
                None => c.fill_rounded_rect(at, side * 0.24, c.hover_rgb(), 0.08),
            }
            x += side + gap;
        }
    }
}

/// A viewfinder: its four corners around what is being taken.
fn draw_finder(c: &mut PanelCanvas<'_>, (cx, cy): (f32, f32), art: f32, ink: Rgb) {
    let s = c.scale;
    let (half_w, half_h) = (art * 0.66, art * 0.46);
    let arm = art * 0.17;
    stamp(c, square(cx, cy, art * 1.5 * s), |x, y| {
        // All four corners are one, seen in two mirrors.
        let (x, y) = (x.abs(), y.abs());
        let outline = boxed(x, y, half_w, half_h, art * 0.15).abs() - 1.3;
        let cut = (half_w - arm - x).max(half_h - arm - y);
        (outline.max(cut), ink, 0.92)
    });
    stamp(c, square(cx, cy, art * 0.6 * s), |x, y| {
        (circle(x, y, art * 0.20).abs() - 1.1, ink, 0.55)
    });
    c.fill_circle(cx, cy, art * 0.115 * s, (255, 69, 58), 1.0);
}

/// A switch with the day on one side and the night on the other, `night` of the way there.
fn draw_day_and_night(c: &mut PanelCanvas<'_>, (cx, cy): (f32, f32), art: f32, night: f32) {
    let s = c.scale;
    let night = night.clamp(0.0, 1.0);
    let (half_w, half_h) = (art * 0.72, art * 0.37);
    let all = UiRect::new(
        cx - (half_w + 2.0) * s,
        cy - (half_h + 2.0) * s,
        (half_w + 2.0) * 2.0 * s,
        (half_h + 2.0) * 2.0 * s,
    );
    let track = move |x: f32, y: f32| boxed(x, y, half_w, half_h, half_h);
    stamp(c, all, |x, y| {
        let down = (y / half_h * 0.5 + 0.5).clamp(0.0, 1.0);
        let day = mix_rgb((46, 134, 240), (142, 202, 255), down);
        let dark = mix_rgb(NIGHT, DUSK, down);
        (track(x, y), mix_rgb(day, dark, night), 1.0)
    });
    // Clouds go down with the day, and stars come out where the sun was.
    let sunk = night * half_h * 1.6;
    stamp(c, all, |x, y| {
        let y = y - sunk;
        let puffs = [(0.30, 0.78, 0.40), (0.56, 0.52, 0.44), (0.86, 0.30, 0.52), (0.04, 1.04, 0.36)];
        let cloud = puffs
            .map(|(px, py, pr)| circle(x - px * half_w, y - py * half_h, pr * half_h))
            .into_iter()
            .fold(f32::MAX, f32::min);
        (cloud.max(track(x, y + sunk)), WHITE, 0.94)
    });
    stamp(c, all, |x, y| {
        let stars = [(-0.66, -0.30, 1.5), (-0.36, 0.22, 1.1), (-0.14, -0.48, 1.3), (-0.58, 0.44, 0.9)];
        let star = stars
            .map(|(px, py, pr)| circle(x - px * half_w, y - py * half_h, pr))
            .into_iter()
            .fold(f32::MAX, f32::min);
        (star, WHITE, 0.95 * night)
    });
    let knob = half_h * 0.76;
    let x = cx + mix(-1.0, 1.0, night) * (half_w - half_h) * s;
    c.fill_soft_circle(x, cy, knob * 1.25 * s, 7.0 * s, (255, 226, 140), 0.45 * (1.0 - night));
    let body = mix_rgb((255, 204, 51), (226, 230, 244), night);
    c.fill_circle(x, cy, knob * s, body, 1.0);
    let crater = mix_rgb(body, (150, 158, 190), 0.75);
    for (dx, dy, size) in [(-0.30, -0.26, 0.24), (0.34, 0.06, 0.30), (-0.14, 0.44, 0.17)] {
        let at = (x + dx * knob * s, cy + dy * knob * s);
        c.fill_circle(at.0, at.1, size * knob * s, crater, night);
    }
    // The light along the glass it is under.
    stamp(c, all, |x, y| (track(x, y).abs() - 0.5, WHITE, 0.40));
}

/// The bell of Do Not Disturb: it rings, and is struck through and lit as far as that is `on`.
fn draw_bell(c: &mut PanelCanvas<'_>, (cx, cy): (f32, f32), art: f32, on: f32, ink: Rgb) {
    let s = c.scale;
    let on = on.clamp(0.0, 1.0);
    let size = art * 0.46;
    c.fill_soft_circle(cx, cy, size * 0.80 * s, size * 0.75 * s, INDIGO, 0.50 * on);
    // What it rings with, gone as it is silenced.
    stamp(c, square(cx, cy, size * 3.4 * s), |x, y| {
        let far = x.hypot(y + size * 0.12);
        let side = x.abs() - y.abs() * 1.35;
        let waves = [1.02, 1.34].map(|at| (far - size * at).abs() - 1.3);
        let wave = waves[0].min(waves[1]).max(-side * 0.8);
        (wave, ink, 0.55 * (1.0 - on))
    });
    stamp(c, square(cx, cy, size * 2.2 * s), |x, y| {
        let down = (y / size * 0.5 + 0.5).clamp(0.0, 1.0);
        let lit = mix_rgb((176, 172, 255), INDIGO, down);
        let far = bell(x / size, y / size, 3.2 / size, on) * size;
        (far, mix_rgb(ink, lit, on), mix(0.88, 1.0, on))
    });
}

/// What was downloaded: a few sheets, the last with the arrow on it.
fn draw_sheets(c: &mut PanelCanvas<'_>, (cx, cy): (f32, f32), art: f32) {
    let s = c.scale;
    let (half_w, half_h) = (art * 0.30, art * 0.385);
    for (lean, aside, rgb, alpha) in [
        (0.30_f32, 0.24, (100, 210, 255), 0.75),
        (-0.22, -0.20, (64, 156, 255), 0.85),
        (0.0, 0.0, (10, 122, 255), 1.0),
    ] {
        let (sin, cos) = lean.sin_cos();
        stamp(c, square(cx, cy, art * 1.5 * s), |x, y| {
            let (x, y) = (x - aside * art, y - aside.abs() * art * 0.10);
            let (rx, ry) = (x * cos + y * sin, y * cos - x * sin);
            let down = (ry / half_h * 0.5 + 0.5).clamp(0.0, 1.0);
            (boxed(rx, ry, half_w, half_h, art * 0.09), mix_rgb(rgb, WHITE, 0.22 * (1.0 - down)), alpha)
        });
    }
    let (long, wide) = (art * 0.17, art * 0.115);
    stamp(c, square(cx, cy, art * 0.8 * s), |x, y| {
        let stem = line(x, y, (0.0, -long), (0.0, long), 1.5);
        let barb = line(x.abs(), y, (0.0, long), (wide, long - wide), 1.5);
        (stem.min(barb), WHITE, 1.0)
    });
}
