//! What Control Center draws over its glass: each module's content, the open list, and the
//! keyboard's ring.

use super::detail::{Row, RowLook};
use super::*;

/// The values a frame's content depends on, to tell which modules changed between frames.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Look {
    modules: [[f32; 3]; MODULES],
    buttons: [[f32; 2]; 5],
    bright: [f32; 2],
    volume: [f32; 2],
    night: f32,
    rows: (f32, Option<usize>),
    focus: (Option<Focus>, bool),
}

/// The accent a lit Focus disc's glyph takes, as macOS's Focus is.
const FOCUS_TINT: (u8, u8, u8) = (94, 92, 230);
/// A glyph on a lit disc of no accent (a dark look's).
const ON_WHITE_INK: (u8, u8, u8) = (28, 28, 30);

impl ControlCenterPanel {
    pub(super) fn look(&self) -> Look {
        Look {
            modules: self
                .modules
                .map(|m| [m.on.value, m.pop.value, m.press.value]),
            buttons: self.buttons.map(|m| [m.hover.value, m.press.value]),
            bright: [self.brightness_shown.value, self.brightness_grow.value],
            volume: [self.volume_shown.value, self.volume_grow.value],
            night: self.night.value,
            rows: (self.rows_hover.value, self.row_hover),
            focus: (self.focus, self.focus_shown),
        }
    }

    /// What has to be drawn again between two looks: the modules that changed, or all of it.
    pub(super) fn dirty_between(&self, a: &Look, b: &Look) -> ContentDirty {
        if a.rows != b.rows || a.focus != b.focus || (self.detail.is_some() && a != b) {
            return ContentDirty::All;
        }
        let pad = 10.0 * self.scale;
        let mut dirty = ContentDirty::None;
        let mut mark = |module: Module| {
            dirty = dirty.merge(ContentDirty::Rect(self.tile_px(module).0.inflate(pad)));
        };
        for module in Module::ALL {
            if a.modules[module as usize] != b.modules[module as usize] {
                mark(module);
            }
        }
        if a.night != b.night {
            mark(Module::Appearance);
        }
        if a.buttons[..3] != b.buttons[..3] {
            mark(Module::Media);
        }
        if a.buttons[3..] != b.buttons[3..] || a.volume != b.volume {
            mark(Module::Sound);
        }
        if a.bright != b.bright {
            mark(Module::Display);
        }
        dirty
    }

    pub(super) fn draw_all(&mut self, c: &mut PanelCanvas<'_>) {
        let (base_ox, base_oy) = (c.ox, c.oy);
        let cull_pad = 10.0 * self.scale;
        for module in Module::ALL {
            // A module's content rides with its glass as it pours out, gathers back or melts into
            // a list, and fades in, rising into place, as the glass parts around it.
            let shape = self.module_shape(module);
            if shape.ink <= 0.003 {
                continue;
            }
            let rest = self.rest_shape(module);
            c.ox = base_ox + shape.center[0] - rest.center[0];
            c.oy = base_oy + shape.center[1] - rest.center[1] + shape.rise;
            if let Some(clip) = c.clip
                && !self
                    .tile_px(module)
                    .0
                    .inflate(cull_pad)
                    .intersects_clip(c.ox, c.oy, clip)
            {
                continue;
            }
            c.ink = shape.ink;
            if self.plain {
                self.draw_plain_card(c, module);
            }
            self.draw_module(c, module);
        }
        (c.ox, c.oy, c.ink) = (base_ox, base_oy, 1.0);
        let ink = self.detail_ink();
        if ink > 0.003 {
            c.ink = ink;
            self.draw_detail(c);
            c.ink = 1.0;
        }
        if let Some((r, radius)) = self.focus_rect() {
            let s = self.scale;
            c.stroke_rounded_rect(r.inflate(3.0 * s), radius + 3.0 * s, 3.0 * s, c.accent_rgb(), 0.85);
        }
    }

    /// With no glass shader, a module's own card under its content.
    fn draw_plain_card(&self, c: &mut PanelCanvas<'_>, module: Module) {
        let (r, radius) = self.tile_px(module);
        let (rgb, alpha) = if c.dark {
            ((40, 42, 48), 0.92)
        } else {
            ((246, 247, 250), 0.94)
        };
        c.fill_rounded_rect(r, radius, rgb, alpha);
    }

    fn draw_module(&mut self, c: &mut PanelCanvas<'_>, module: Module) {
        let t = ui_strings(self.lang);
        let on_off = |on: bool| if on { t.on_label } else { t.off_label };
        match module {
            Module::Wifi if !self.state.wifi_supported => {
                let sub = if self.state.ethernet_connected {
                    t.connected_label
                } else {
                    t.disconnected
                };
                self.draw_capsule(c, module, PanelGlyph::Ethernet, t.ethernet_title, sub);
            }
            Module::Wifi => {
                let sub = if !self.state.wifi_enabled && self.state.ethernet_connected {
                    t.ethernet_connected
                } else if !self.state.wifi_enabled {
                    t.off_label
                } else if self.state.wifi_label.is_empty() {
                    t.on_label
                } else {
                    self.state.wifi_label.as_str()
                };
                let sub = sub.to_string();
                self.draw_capsule(c, module, PanelGlyph::Wifi, t.wifi_title, &sub);
            }
            Module::Bluetooth => self.draw_capsule(
                c,
                module,
                PanelGlyph::Bluetooth,
                t.bluetooth,
                on_off(self.state.bluetooth_enabled),
            ),
            Module::Nearby => {
                let sub = match self.state.nearby_sharing {
                    NearbySharing::Unavailable | NearbySharing::Off => t.off_label,
                    NearbySharing::MyDevices => t.cc_nearby_my_devices,
                    NearbySharing::Everyone => t.cc_nearby_everyone,
                };
                self.draw_capsule(c, module, PanelGlyph::Nearby, t.cc_nearby_title, sub);
            }
            Module::Focus => {
                let sub = if self.state.dnd_enabled { t.dnd_on } else { "" };
                self.draw_capsule(c, module, PanelGlyph::Moon, t.focus_dnd, sub);
            }
            Module::Media => self.draw_media(c, t.nothing_playing),
            Module::Stage => self.draw_circle(c, module, PanelGlyph::Stage),
            Module::Mirror => self.draw_circle(c, module, PanelGlyph::Mirror),
            Module::Appearance => self.draw_circle(c, module, PanelGlyph::Contrast),
            Module::Capture => self.draw_circle(c, module, PanelGlyph::Capture),
            Module::Display => self.draw_display(c, t.display_brightness),
            Module::Sound => self.draw_sound(c, t.sound_volume),
            Module::Edit => {
                let (r, _) = self.tile_px(module);
                // Not working yet: drawn quiet, and it takes no clicks.
                c.draw_text(
                    t.cc_edit_controls,
                    r,
                    FontRole::Regular,
                    TextAlign::Center,
                    c.text_rgb(),
                    0.45,
                );
            }
        }
    }

    /// A disc: translucent when off, solid white when on, with `glyph` in `tint` on it then.
    #[allow(clippy::too_many_arguments)]
    fn draw_disc(
        &self,
        c: &mut PanelCanvas<'_>,
        (cx, cy, radius): (f32, f32, f32),
        on: f32,
        pop: f32,
        glyph: PanelGlyph,
        tint: (u8, u8, u8),
        size: f32,
    ) {
        let off_a = if c.dark { 0.18 } else { 0.50 };
        let r = radius * (1.0 + 0.12 * pop);
        c.fill_circle(cx, cy, r, (255, 255, 255), off_a + (1.0 - off_a) * on.clamp(0.0, 1.0));
        let ink = mix_rgb(c.text_rgb(), tint, on);
        c.draw_glyph(glyph, cx, cy, size * (1.0 + 0.12 * pop), ink, 1.0);
    }

    /// A capsule: its disc, then a title and a quieter line under it (or the title alone).
    fn draw_capsule(
        &self,
        c: &mut PanelCanvas<'_>,
        module: Module,
        glyph: PanelGlyph,
        title: &str,
        sub: &str,
    ) {
        let s = self.scale;
        let (r, _) = self.tile_px(module);
        let m = self.modules[module as usize];
        let disc = self.disc(module);
        let tint = if module == Module::Focus {
            FOCUS_TINT
        } else {
            c.accent_rgb()
        };
        let press = 1.0 - 0.06 * m.press.value;
        self.draw_disc(
            c,
            (disc.0, disc.1, disc.2 * press),
            m.on.value,
            m.pop.value,
            glyph,
            tint,
            21.0 * s,
        );
        let text_x = disc.0 + disc.2 + 6.75 * s;
        let text = UiRect::new(text_x, r.y, r.right() - text_x - 10.0 * s, r.h);
        if sub.is_empty() {
            c.draw_text(
                title,
                UiRect::new(text.x, text.cy() - 9.0 * s, text.w, 18.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                c.text_rgb(),
                1.0,
            );
        } else {
            c.draw_two_lines(text, title, sub);
        }
    }

    /// A round module of one glyph; when on, the whole of it is white, with a dark glyph, as macOS
    /// 27's: no ring of glass is left round it.
    fn draw_circle(&self, c: &mut PanelCanvas<'_>, module: Module, glyph: PanelGlyph) {
        let s = self.scale;
        let (r, _) = self.tile_px(module);
        let m = self.modules[module as usize];
        let on = m.on.value.clamp(0.0, 1.0);
        let squish = 1.0 + 0.10 * m.pop.value - 0.06 * m.press.value;
        if on > 0.0 {
            // As large as the glass grows under the pointer and a pixel more, so the glass's own
            // edge, which cuts everything drawn on it, is the white's edge too.
            c.fill_circle(r.cx(), r.cy(), r.w * 0.5 * 1.014 + 1.0, (255, 255, 255), on);
        }
        let ink = mix_rgb(c.text_rgb(), ON_WHITE_INK, on);
        // As large across as macOS 27's (measured): the stack of windows is wider than it is tall.
        let fit = match glyph {
            PanelGlyph::Stage => 0.76,
            PanelGlyph::Capture => 0.92,
            _ => 1.0,
        };
        let size = 27.0 * s * squish * fit;
        if module == Module::Appearance {
            // Its half turns with the look: the sun's side lit by day, the other at night.
            let side = size.round().max(6.0) as u32;
            let mask = panel_glyphs::own_mask(PanelGlyph::Contrast, side);
            c.draw_mask(&mask, side, r.cx(), r.cy(), ink, 1.0);
        } else {
            c.draw_glyph(glyph, r.cx(), r.cy(), size, ink, 1.0);
        }
    }

    fn draw_media(&mut self, c: &mut PanelCanvas<'_>, nothing_playing: &str) {
        let s = self.scale;
        let (r, _) = self.tile_px(Module::Media);
        let art = self.snap(UiRect::new(
            r.x / s + 13.5,
            r.y / s + 13.5,
            38.0,
            38.0,
        ));
        let active = self.state.media.active;
        let radius = 8.0 * s;
        match self.state.media.thumbnail.as_ref().filter(|_| active) {
            Some(bitmap) => {
                let (dw, dh) = (art.w.max(1.0) as usize, art.h.max(1.0) as usize);
                let key = (
                    bitmap.width,
                    bitmap.height,
                    bitmap.bgra_premul.as_ptr() as usize,
                    dw as u32,
                    dh as u32,
                    radius.to_bits(),
                );
                if self.cover_cache.as_ref().is_none_or(|cached| cached.key != key) {
                    let pixels = prebake_rounded_bitmap(bitmap, dw, dh, radius);
                    self.cover_cache = Some(CachedCoverArt {
                        key,
                        w: dw,
                        h: dh,
                        pixels,
                    });
                }
                if let Some(cached) = &self.cover_cache {
                    c.blit_premul_rect(&cached.pixels, cached.w, cached.h, art);
                }
            }
            None => {
                let a = if c.dark { 0.14 } else { 0.45 };
                c.fill_rounded_rect(art, radius, (255, 255, 255), a);
            }
        }
        let text_w = r.w - 27.0 * s;
        if active && !self.state.media.title.is_empty() {
            c.draw_text(
                &self.state.media.title,
                UiRect::new(r.x + 13.5 * s, r.y + 62.0 * s, text_w, 17.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                c.text_rgb(),
                1.0,
            );
            c.draw_text(
                &self.state.media.artist,
                UiRect::new(r.x + 13.5 * s, r.y + 79.0 * s, text_w, 15.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                1.0,
            );
        } else {
            c.draw_text(
                nothing_playing,
                UiRect::new(r.x + 13.5 * s, r.y + 69.5 * s, text_w, 17.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                c.text_rgb(),
                1.0,
            );
        }
        let play = if self.state.media.playing {
            PanelGlyph::Pause
        } else {
            PanelGlyph::Play
        };
        for (button, glyph, size) in [
            (Button::Previous, PanelGlyph::Backward, 22.0),
            (Button::PlayPause, play, 26.0),
            (Button::Next, PanelGlyph::Forward, 22.0),
        ] {
            let b = self.button_rect(button);
            let m = self.buttons[button as usize];
            let squish = 1.0 - 0.12 * m.press.value;
            if active && m.hover.value > 0.0 {
                c.fill_circle(
                    b.cx(),
                    b.cy(),
                    b.w * 0.5 * squish,
                    c.hover_rgb(),
                    c.hover_alpha() * 1.4 * m.hover.value,
                );
            }
            // With nothing playing they are faint, the middle one less so, as macOS 27's are
            // (about 0.3 and 0.6 of white over the glass, measured).
            let alpha = match (active, button) {
                (true, _) => 1.0,
                (false, Button::PlayPause) => 0.60,
                (false, _) => 0.30,
            };
            c.draw_glyph(glyph, b.cx(), b.cy(), size * s * squish, c.text_rgb(), alpha);
        }
    }

    /// A slider's bar along `line`: the rest of it faint, filled up to `value` (`0..=1`), no knob.
    pub(super) fn draw_bar(&self, c: &mut PanelCanvas<'_>, line: UiRect, value: f32, grow: f32, enabled: bool) {
        let th = self.track_thickness(grow);
        let ink = c.text_rgb();
        let track = UiRect::new(line.x, line.y - th * 0.5, line.w, th);
        c.fill_rounded_rect(track, th * 0.5, ink, if c.dark { 0.16 } else { 0.14 });
        let filled = (line.w * value.clamp(0.0, 1.0)).max(th);
        if enabled && value > 0.0 {
            c.fill_rounded_rect(
                UiRect::new(line.x, track.y, filled, th),
                th * 0.5,
                ink,
                1.0,
            );
        }
    }

    fn draw_title(&self, c: &mut PanelCanvas<'_>, r: UiRect, title: &str) {
        let s = self.scale;
        c.draw_text(
            title,
            UiRect::new(r.x + 16.5 * s, r.y + 10.0 * s, r.w - 33.0 * s, 18.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            1.0,
        );
    }

    fn draw_display(&self, c: &mut PanelCanvas<'_>, title: &str) {
        let s = self.scale;
        let (r, _) = self.tile_px(Module::Display);
        self.draw_title(c, r, title);
        let enabled = self.state.brightness.is_some();
        let line = self.bright_line();
        let alpha = if enabled { 1.0 } else { 0.4 };
        let ink = c.text_rgb();
        c.draw_glyph(PanelGlyph::Sun, r.x + 23.0 * s, line.y, 13.5 * s, ink, alpha);
        c.draw_glyph(PanelGlyph::Sun, r.right() - 26.0 * s, line.y, 18.5 * s, ink, alpha);
        self.draw_bar(
            c,
            line,
            self.brightness_shown.value,
            self.brightness_grow.value,
            enabled,
        );
    }

    fn draw_sound(&self, c: &mut PanelCanvas<'_>, title: &str) {
        let s = self.scale;
        let (r, _) = self.tile_px(Module::Sound);
        self.draw_title(c, r, title);
        let ink = c.text_rgb();
        let mute = self.button_rect(Button::Mute);
        let m = self.buttons[Button::Mute as usize];
        // Headphones while sound goes to a pair, as macOS 27 has it.
        let on_headphones = self.state.bluetooth_devices.iter().any(|device| {
            device.connected && device.kind == shell_core::BluetoothKind::Headphones
        });
        let speaker = if self.state.muted {
            PanelGlyph::SpeakerMuted
        } else if on_headphones {
            PanelGlyph::Headphones
        } else {
            PanelGlyph::Speaker
        };
        let across = if speaker == PanelGlyph::Headphones { 14.0 } else { 16.0 };
        let size = across * s * (1.0 - 0.12 * m.press.value);
        if m.hover.value > 0.0 {
            c.fill_circle(mute.cx(), mute.cy(), mute.w * 0.5, c.hover_rgb(), c.hover_alpha() * m.hover.value);
        }
        c.draw_glyph(speaker, mute.cx(), mute.cy(), size, ink, 1.0);
        self.draw_bar(
            c,
            self.vol_line(),
            self.volume_shown.value,
            self.volume_grow.value,
            true,
        );
        // Output: a white disc with the output glyph in the accent, which opens the outputs.
        let out = self.button_rect(Button::Output);
        let m = self.buttons[Button::Output as usize];
        let squish = 1.0 - 0.08 * m.press.value + 0.04 * m.hover.value;
        c.fill_circle(out.cx(), out.cy(), out.w * 0.5 * squish, (255, 255, 255), 1.0);
        c.draw_glyph(
            PanelGlyph::Output,
            out.cx(),
            out.cy(),
            15.0 * s * squish,
            c.accent_rgb(),
            1.0,
        );
    }

    /// The open list: its title (and switch), then its lines.
    fn draw_detail(&self, c: &mut PanelCanvas<'_>) {
        let Some(detail) = self.detail else {
            return;
        };
        let s = self.scale;
        let sheet = self.sheet_px();
        let (title, switch) = self.header(detail);
        c.draw_text(
            title,
            UiRect::new(sheet.x + 14.0 * s, sheet.y + 12.0 * s, sheet.w - 80.0 * s, 22.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            1.0,
        );
        if let (Some(on), Some(r)) = (switch, self.switch_rect()) {
            c.draw_toggle_switch(r, on);
        }
        for (i, row) in self.detail_rows().iter().enumerate() {
            let Some(r) = self.row_rect(i) else {
                continue;
            };
            self.draw_row(c, i, row, r);
        }
    }

    fn draw_row(&self, c: &mut PanelCanvas<'_>, index: usize, row: &Row, r: UiRect) {
        let s = self.scale;
        let ink = c.text_rgb();
        if self.row_hover == Some(index) && self.rows_hover.value > 0.0 {
            c.fill_rounded_rect(
                r,
                8.0 * s,
                c.hover_rgb(),
                c.hover_alpha() * 1.3 * self.rows_hover.value,
            );
        }
        let text = |x: f32| UiRect::new(x, r.y, r.right() - x - 10.0 * s, r.h);
        match row.look {
            RowLook::Section => c.draw_text(
                &row.text,
                UiRect::new(r.x + 7.0 * s, r.y + 4.0 * s, r.w - 14.0 * s, r.h - 4.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                1.0,
            ),
            RowLook::Note => c.draw_text(
                &row.text,
                text(r.x + 7.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                1.0,
            ),
            RowLook::Item { glyph, on } => {
                let (cx, cy, radius) = (r.x + 20.0 * s, r.cy(), 13.0 * s);
                let (fill, alpha, glyph_ink) = if on {
                    (c.accent_rgb(), 1.0, (255, 255, 255))
                } else if c.dark {
                    ((255, 255, 255), 0.18, ink)
                } else {
                    ((255, 255, 255), 0.55, ink)
                };
                c.fill_circle(cx, cy, radius, fill, alpha);
                c.draw_glyph(glyph, cx, cy, 15.0 * s, glyph_ink, 1.0);
                let trailing_w = if row.trailing.is_empty() {
                    0.0
                } else {
                    c.measure_text_w(&row.trailing, FontRole::Small) + 8.0 * s
                };
                let t = text(r.x + 40.0 * s);
                c.draw_text(
                    &row.text,
                    UiRect::new(t.x, t.y, t.w - trailing_w, t.h),
                    FontRole::Regular,
                    TextAlign::Left,
                    ink,
                    1.0,
                );
                if !row.trailing.is_empty() {
                    c.draw_text(&row.trailing, t, FontRole::Small, TextAlign::Right, c.muted_rgb(), 1.0);
                }
            }
            RowLook::Choice { picked } => {
                if picked {
                    c.draw_glyph(PanelGlyph::Check, r.x + 15.0 * s, r.cy(), 13.0 * s, ink, 1.0);
                }
                c.draw_text(&row.text, text(r.x + 30.0 * s), FontRole::Regular, TextAlign::Left, ink, 1.0);
            }
            RowLook::Switch { on } => {
                c.draw_text(&row.text, text(r.x + 7.0 * s), FontRole::Regular, TextAlign::Left, ink, 1.0);
                c.draw_toggle_switch(self.row_switch(r), on);
            }
            RowLook::Slider => {
                let line = self.detail_slider_line();
                let (value, grow, low, high, enabled) = match self.detail {
                    Some(Detail::Display) => (
                        self.brightness_shown.value,
                        self.brightness_grow.value,
                        (PanelGlyph::Sun, 14.0),
                        (PanelGlyph::Sun, 19.0),
                        self.state.brightness.is_some(),
                    ),
                    _ => (
                        self.volume_shown.value,
                        self.volume_grow.value,
                        (
                            if self.state.muted {
                                PanelGlyph::SpeakerMuted
                            } else {
                                PanelGlyph::Speaker
                            },
                            15.0,
                        ),
                        (PanelGlyph::Speaker, 19.0),
                        true,
                    ),
                };
                c.draw_glyph(low.0, r.x + 17.0 * s, line.y, low.1 * s, ink, 1.0);
                c.draw_glyph(high.0, r.right() - 17.0 * s, line.y, high.1 * s, ink, 1.0);
                self.draw_bar(c, line, value, grow, enabled);
            }
            RowLook::Footer => {
                c.draw_divider(r.x + 7.0 * s, r.right() - 7.0 * s, r.y - 5.0 * s);
                c.draw_text(&row.text, text(r.x + 7.0 * s), FontRole::Regular, TextAlign::Left, ink, 1.0);
            }
        }
    }
}
