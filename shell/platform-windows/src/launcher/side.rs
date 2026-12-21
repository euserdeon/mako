//! The launcher's side column: the clock and the week, what is playing, the quick controls, what
//! comes next, and the volume and brightness.

use std::sync::{Arc, Mutex, PoisonError};

use shell_core::calendar::{
    CalendarData, DateTime, LiveTimer, Runtime, Section, UpcomingEvent, active_timers,
    calendar_strings, format_timer_countdown, upcoming_events,
};
use shell_core::{
    ControlCenterState, DockThemeMode, Language, LauncherCard, MediaPlaybackState,
    SpotlightAction, format_calendar_heading, format_event_when, format_wall_time, ui_strings,
};

use super::cover::Dye;
use super::paint::{Baked, Rgb, WHITE, covering, width, write, write_two_lines};
use super::{
    MediaCommand, MediaWatcher, Motion, PanelAction, PanelCanvas, PanelGlyph, PanelOutcome,
    PanelWake, TextAlign, UiRect, mix_rgb, open_shell_target, panel_glyphs, rgb_from_u32,
    send_media_command, set_bluetooth_enabled, set_dnd_enabled, set_master_mute,
    set_master_volume, set_monitor_brightness, set_wifi_enabled,
};
use crate::recycle_bin::{TrashStatus, query_recycle_bin};
use crate::system_status::query_control_center_state;

/// Even with the panel's own corner, which it lies `INSET` in from.
pub(super) const CARD_RADIUS: f32 = super::CORNER - super::INSET;

const INDIGO: Rgb = (94, 92, 230);
const RED: Rgb = (255, 69, 58);
const ORANGE: Rgb = (255, 159, 10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Quick {
    Network,
    Bluetooth,
    Focus,
    Look,
}

impl Quick {
    pub(super) const ALL: [Self; 4] = [Self::Network, Self::Bluetooth, Self::Focus, Self::Look];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Level {
    Volume,
    Brightness,
}

/// What can be pressed in the column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Clock,
    Previous,
    Play,
    Next,
    Quick(Quick),
    /// A line of what comes next, or the whole card when nothing does.
    Coming(usize),
    Mute,
    Level(Level),
}

enum Coming {
    Timer(LiveTimer),
    Event(UpcomingEvent),
}

pub(super) struct Side {
    pub(super) state: ControlCenterState,
    pub(super) mode: DockThemeMode,
    lang: Language,
    use_24h: bool,
    hmon: isize,
    /// Presses act on the PC; not in tests.
    live: bool,
    coming: Vec<Coming>,
    watch: Option<MediaWatcher>,
    /// What is in the Trash, once it was looked at.
    pub(super) trash: Option<TrashStatus>,
    bin: Arc<Mutex<Option<TrashStatus>>>,
    /// The PC's state read as the launcher opens, once it is.
    fresh: Arc<Mutex<Option<ControlCenterState>>>,
    quick: [Motion; 4],
    grow: [Motion; 2],
    dragging: Option<Level>,
    art: Option<Baked>,
    /// What the playing card's glass is coloured with.
    pub(super) dye: Dye,
}

impl Side {
    pub(super) fn new(
        state: ControlCenterState,
        mode: DockThemeMode,
        hmon: isize,
        lang: Language,
        use_24h: bool,
    ) -> Self {
        let mut side = Self {
            state,
            mode,
            lang,
            use_24h,
            hmon,
            live: false,
            coming: Vec::new(),
            watch: None,
            trash: None,
            bin: Arc::default(),
            fresh: Arc::default(),
            quick: [Motion::default(); 4],
            grow: [Motion::default(); 2],
            dragging: None,
            art: None,
            dye: Dye::none(),
        };
        side.follow_cover(true);
        side.quick = Quick::ALL.map(|quick| Motion::new(side.is_on(quick)));
        side
    }

    /// Keeps it current from now on, and has its presses act on the PC. It follows what `plays`,
    /// and looks into the Trash, only when they are shown.
    pub(super) fn go_live(&mut self, plays: bool, bins: bool, wake: PanelWake) {
        self.live = true;
        if plays {
            let watch = MediaWatcher::start(self.state.media.clone());
            watch.on_change(move || wake.wake());
            self.watch = Some(watch);
        }
        let (fresh, hmon, lang) = (Arc::clone(&self.fresh), self.hmon, self.lang);
        let bin = Arc::clone(&self.bin);
        let _ = std::thread::Builder::new()
            .name("mako-launcher-side".into())
            .spawn(move || {
                let state = query_control_center_state(hmon, lang);
                *fresh.lock().unwrap_or_else(PoisonError::into_inner) = Some(state);
                wake.wake();
                if bins {
                    let found = query_recycle_bin();
                    *bin.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
                    wake.wake();
                }
            });
    }

    /// Takes what came since; whether anything shown changed.
    pub(super) fn take_news(&mut self) -> bool {
        let mut changed = false;
        if self.dragging.is_none() {
            let fresh = self
                .fresh
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(fresh) = fresh {
                let media = std::mem::take(&mut self.state.media);
                let state = ControlCenterState { media, ..fresh };
                changed = state != self.state;
                self.state = state;
                self.follow_state();
            }
        }
        if let Some(media) = self.watch.as_ref().and_then(MediaWatcher::take) {
            changed |= self.play(media);
        }
        let bin = self.bin.lock().unwrap_or_else(PoisonError::into_inner).take();
        if bin.is_some() {
            changed |= bin != self.trash;
            self.trash = bin;
        }
        changed
    }

    pub(super) fn play(&mut self, media: MediaPlaybackState) -> bool {
        if media == self.state.media {
            return false;
        }
        if media.thumbnail != self.state.media.thumbnail {
            self.art = None;
        }
        self.state.media = media;
        self.follow_cover(false);
        true
    }

    /// Has the playing card take the colour of the cover there is now.
    fn follow_cover(&mut self, at_once: bool) {
        self.dye.take(self.state.media.cover(), at_once);
    }

    /// Reads what comes next afresh, as of `now`.
    pub(super) fn look_ahead(
        &mut self,
        calendar: &CalendarData,
        runtime: &Runtime,
        now: (DateTime, u64),
    ) {
        let timers = active_timers(calendar, runtime, now.1);
        let events = upcoming_events(calendar, now.0, 7, 3);
        self.coming = timers
            .into_iter()
            .map(Coming::Timer)
            .chain(events.into_iter().map(Coming::Event))
            .take(3)
            .collect();
    }

    /// Whether a timer counts down in it, a second at a time.
    pub(super) fn counts_down(&self) -> bool {
        let running = |next: &Coming| matches!(next, Coming::Timer(timer) if timer.is_running());
        self.coming.iter().any(running)
    }

    fn is_on(&self, quick: Quick) -> bool {
        match quick {
            Quick::Network if self.state.wifi_supported => self.state.wifi_enabled,
            Quick::Network => self.state.ethernet_connected,
            Quick::Bluetooth => self.state.bluetooth_enabled,
            Quick::Focus => self.state.dnd_enabled,
            Quick::Look => self.mode.is_dark(),
        }
    }

    /// Has the toggles where they stand at once.
    #[cfg(test)]
    pub(super) fn settle_quick(&mut self) {
        self.quick = Quick::ALL.map(|quick| Motion::new(self.is_on(quick)));
    }

    /// How far `quick` is on now, as it moves there.
    pub(super) fn shift(&self, quick: Quick) -> f32 {
        self.quick[quick as usize].on.value
    }

    /// Sends the toggles to what they stand for now.
    fn follow_state(&mut self) {
        for quick in Quick::ALL {
            let on = self.is_on(quick);
            let motion = &mut self.quick[quick as usize];
            if (motion.on.target > 0.5) != on {
                motion.set_on(on);
            }
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        self.quick.iter().chain(&self.grow).any(Motion::is_moving) || self.dye.is_moving()
    }

    pub(super) fn step(&mut self, dt: f32) {
        for motion in self.quick.iter_mut().chain(&mut self.grow) {
            motion.step(dt);
        }
        self.dye.step(dt);
    }

    /// Whether the column itself draws `part` as pointed at; the glass does it for the others.
    pub(super) fn paints(&self, part: Part) -> bool {
        match part {
            Part::Previous | Part::Play | Part::Next | Part::Level(_) => true,
            Part::Quick(quick) => self.is_on(quick),
            _ => false,
        }
    }

    /// Follows the pointer (or the keyboard) onto `part`.
    pub(super) fn point_at(&mut self, part: Option<Part>) {
        for (level, motion) in [Level::Volume, Level::Brightness].iter().zip(&mut self.grow) {
            let here = part == Some(Part::Level(*level)) || self.dragging == Some(*level);
            motion.hover.target = f32::from(u8::from(here));
        }
    }

    // ---- Where its parts are -------------------------------------------------------------

    fn quick_rect(card: UiRect, at: usize, s: f32) -> UiRect {
        let gap = 10.0 * s;
        let w = (card.w - 3.0 * gap) / 4.0;
        UiRect::new(card.x + at as f32 * (w + gap), card.y, w, (60.0 * s).min(card.h))
    }

    fn button_rect(card: UiRect, at: usize, s: f32) -> UiRect {
        let side = 34.0 * s;
        let (middle, up) = if card.h > 120.0 * s {
            (card.cx(), 27.0 * s)
        } else {
            // Beside the cover, under the names.
            (card.x + (card.h + card.w) * 0.5, 23.0 * s)
        };
        let x = middle + (at as f32 - 1.0) * 48.0 * s;
        UiRect::new(x - side * 0.5, card.bottom() - up - side * 0.5, side, side)
    }

    fn lines(&self, card: UiRect, s: f32) -> usize {
        let room = ((card.h - 12.0 * s) / (46.0 * s)).floor() as usize;
        room.clamp(1, 3).min(self.coming.len())
    }

    fn line_rect(&self, card: UiRect, at: usize, s: f32) -> UiRect {
        let count = self.lines(card, s) as f32;
        let h = 46.0 * s;
        let top = card.cy() - count * h * 0.5;
        UiRect::new(card.x + 6.0 * s, top + at as f32 * h, card.w - 12.0 * s, h)
    }

    /// A slider's row: half the card, or all of it when it is the only one.
    fn level_row(&self, card: UiRect, level: Level) -> Option<UiRect> {
        if self.state.brightness.is_none() {
            return (level == Level::Volume).then_some(card);
        }
        // A little off the card's edges, which are far rounder than they are tall.
        let h = card.h * 0.42;
        let y = match level {
            Level::Volume => card.cy() - h,
            Level::Brightness => card.cy(),
        };
        Some(UiRect::new(card.x, y, card.w, h))
    }

    pub(super) fn track(row: UiRect, s: f32) -> UiRect {
        let h = (30.0 * s).min(row.h);
        UiRect::new(row.x + 48.0 * s, row.cy() - h * 0.5, row.w - 70.0 * s, h)
    }

    /// Everything to press in `cards` (in pixels), from the top.
    pub(super) fn parts(&self, cards: &[(LauncherCard, UiRect)], s: f32) -> Vec<(Part, UiRect)> {
        let mut all = Vec::new();
        for &(card, r) in cards {
            match card {
                LauncherCard::Clock => all.push((Part::Clock, r)),
                LauncherCard::Music if self.state.media.active => {
                    let buttons = [Part::Previous, Part::Play, Part::Next].into_iter();
                    let placed = buttons.enumerate();
                    all.extend(placed.map(|(i, part)| (part, Self::button_rect(r, i, s))));
                }
                LauncherCard::Music => {}
                LauncherCard::Controls => {
                    let quicks = Quick::ALL.into_iter().enumerate();
                    all.extend(quicks.map(|(i, q)| (Part::Quick(q), Self::quick_rect(r, i, s))));
                }
                LauncherCard::Upcoming if self.coming.is_empty() => all.push((Part::Coming(0), r)),
                LauncherCard::Upcoming => {
                    let lines = 0..self.lines(r, s);
                    all.extend(lines.map(|i| (Part::Coming(i), self.line_rect(r, i, s))));
                }
                LauncherCard::Levels => {
                    for level in [Level::Volume, Level::Brightness] {
                        let Some(row) = self.level_row(r, level) else {
                            continue;
                        };
                        if level == Level::Volume {
                            let side = (34.0 * s).min(row.h);
                            let x = row.x + 27.0 * s - side * 0.5;
                            let mute = UiRect::new(x, row.cy() - side * 0.5, side, side);
                            all.push((Part::Mute, mute));
                        }
                        all.push((Part::Level(level), Self::track(row, s)));
                    }
                }
            }
        }
        all
    }

    /// The raised pieces of glass its cards are, with their corner radius and how much of the
    /// cover's colour each has.
    pub(super) fn glass(
        &self,
        cards: &[(LauncherCard, UiRect)],
        s: f32,
    ) -> Vec<(UiRect, f32, f32)> {
        let mut all = Vec::new();
        for &(card, r) in cards {
            match card {
                LauncherCard::Controls => {
                    all.extend((0..Quick::ALL.len()).map(|i| {
                        let r = Self::quick_rect(r, i, s);
                        (r, r.h * 0.5, 0.0)
                    }));
                }
                LauncherCard::Music => all.push((r, CARD_RADIUS * s, self.dye.now()[3])),
                _ => all.push((r, CARD_RADIUS * s, 0.0)),
            }
        }
        all
    }

    // ---- What its parts do ---------------------------------------------------------------

    pub(super) fn press(&mut self, part: Part) -> PanelAction {
        let calendar = |section| pick(SpotlightAction::OpenCalendarSection(section));
        match part {
            Part::Clock => calendar(Section::Calendar),
            Part::Previous => self.command(MediaCommand::Previous),
            Part::Next => self.command(MediaCommand::Next),
            Part::Play => {
                // Shown at once; the player confirms it once it has acted.
                self.state.media.playing = !self.state.media.playing;
                self.command(MediaCommand::PlayPause)
            }
            Part::Coming(at) => match self.coming.get(at) {
                Some(Coming::Timer(_)) => calendar(Section::Timer),
                Some(Coming::Event(event)) => pick(SpotlightAction::OpenCalendarEvent {
                    event_id: event.event_id,
                    date: event.start.date,
                }),
                None => calendar(Section::Calendar),
            },
            Part::Mute => {
                self.state.muted = !self.state.muted;
                if self.live {
                    set_master_mute(self.state.muted);
                }
                PanelAction::Redraw
            }
            Part::Quick(quick) => self.flip(quick),
            Part::Level(_) => PanelAction::None,
        }
    }

    fn command(&self, command: MediaCommand) -> PanelAction {
        if self.live {
            send_media_command(command);
        }
        if let Some(watch) = &self.watch {
            watch.kick();
        }
        PanelAction::Redraw
    }

    pub(super) fn flip(&mut self, quick: Quick) -> PanelAction {
        let state = &mut self.state;
        match quick {
            Quick::Look => {
                // Light for dark; whether it is dynamic stays as Settings has it.
                self.mode = match self.mode {
                    DockThemeMode::Light => DockThemeMode::Dark,
                    DockThemeMode::Dark => DockThemeMode::Light,
                    DockThemeMode::DynamicLight => DockThemeMode::DynamicDark,
                    DockThemeMode::DynamicDark => DockThemeMode::DynamicLight,
                };
                self.follow_state();
                return PanelAction::SetTheme(self.mode);
            }
            Quick::Network if !state.wifi_supported => {
                // Nothing to turn on or off on a PC with only a cable: its settings instead.
                return self.windows_settings("ms-settings:network-ethernet");
            }
            Quick::Bluetooth if !state.bluetooth_available => {
                return self.windows_settings("ms-settings:bluetooth");
            }
            Quick::Network => {
                state.wifi_enabled = !state.wifi_enabled;
                if self.live {
                    set_wifi_enabled(state.wifi_enabled);
                }
            }
            Quick::Bluetooth => {
                state.bluetooth_enabled = !state.bluetooth_enabled;
                if self.live {
                    set_bluetooth_enabled(state.bluetooth_enabled);
                }
            }
            Quick::Focus => {
                state.dnd_enabled = !state.dnd_enabled;
                if self.live {
                    set_dnd_enabled(state.dnd_enabled);
                }
            }
        }
        self.follow_state();
        PanelAction::Redraw
    }

    fn windows_settings(&self, page: &str) -> PanelAction {
        if self.live {
            open_shell_target(page);
        }
        PanelAction::Close(PanelOutcome::Closed)
    }

    /// Takes hold of a slider, or lets go of it.
    pub(super) fn hold(&mut self, level: Option<Level>) {
        self.dragging = level;
    }

    pub(super) fn held(&self) -> Option<Level> {
        self.dragging
    }

    /// Moves the slider held to `x` along its `track`; whether it changed.
    pub(super) fn drag_to(&mut self, x: f32, track: UiRect, s: f32) -> bool {
        let Some(level) = self.dragging else {
            return false;
        };
        let inset = 8.0 * s;
        let at = (x - track.x - inset) / (track.w - 2.0 * inset).max(1.0);
        self.set_level(level, (at.clamp(0.0, 1.0) * 100.0).round() as u8)
    }

    /// Moves a slider by `by` hundredths, as the arrow keys do.
    pub(super) fn nudge(&mut self, level: Level, by: i32) -> bool {
        let now = match level {
            Level::Volume if self.state.muted => 0,
            Level::Volume => self.state.volume,
            Level::Brightness => self.state.brightness.unwrap_or(0),
        };
        self.set_level(level, (i32::from(now) + by).clamp(0, 100) as u8)
    }

    fn set_level(&mut self, level: Level, to: u8) -> bool {
        match level {
            Level::Volume => {
                if self.state.volume == to && self.state.muted == (to == 0) {
                    return false;
                }
                self.state.volume = to;
                self.state.muted = to == 0;
                if self.live {
                    set_master_volume(to);
                }
            }
            Level::Brightness => {
                if self.state.brightness.is_none_or(|now| now == to) {
                    return false;
                }
                self.state.brightness = Some(to);
                if self.live {
                    set_monitor_brightness(self.hmon, to);
                }
            }
        }
        true
    }

    // ---- Drawing -------------------------------------------------------------------------

    pub(super) fn draw(
        &mut self,
        c: &mut PanelCanvas<'_>,
        cards: &[(LauncherCard, UiRect)],
        now: DateTime,
        active: Option<Part>,
    ) {
        for &(card, r) in cards {
            match card {
                LauncherCard::Clock => self.draw_clock(c, r, now),
                LauncherCard::Music => self.draw_music(c, r, active),
                LauncherCard::Controls => self.draw_controls(c, r, active),
                LauncherCard::Upcoming => self.draw_coming(c, r, now),
                LauncherCard::Levels => self.draw_levels(c, r),
            }
        }
    }

    fn draw_clock(&self, c: &mut PanelCanvas<'_>, card: UiRect, now: DateTime) {
        let s = c.scale;
        let ink = c.text_rgb();
        let (x, w) = (card.x + 20.0 * s, card.w - 40.0 * s);
        // The week shows where there is room for it.
        let week = card.h >= 168.0 * s;
        let (size, tall) = if week { (68.0, 178.0) } else { (52.0, 86.0) };
        let top = card.y + ((card.h - tall * s) * 0.5).max(4.0 * s);
        let time = format_wall_time(now.time, self.use_24h);
        // "9:41 PM": the hour large, the half of the day small beside it.
        let (hour, half) = time.split_once(' ').unwrap_or((&time, ""));
        let line = UiRect::new(x - 3.0 * s, top, w, size * 1.12 * s);
        write(c, hour, line, (false, size), TextAlign::Left, ink, 0.97);
        if !half.is_empty() {
            let after = width(hour, (false, size), s) + 8.0 * s;
            let beside = UiRect::new(line.x + after, line.bottom() - 34.0 * s, 60.0 * s, 24.0 * s);
            write(c, half, beside, (true, 15.0), TextAlign::Left, ink, 0.7);
        }
        let today = now.date.weekday().index();
        let date = format_calendar_heading(now.date.month, now.date.day, today, self.lang);
        let under = UiRect::new(x, line.bottom(), w, 20.0 * s);
        write(c, &date, under, (true, 14.0), TextAlign::Left, ink, 0.86);
        if !week {
            return;
        }
        let letters = ui_strings(self.lang).weekdays_letter;
        let cell = w / 7.0;
        let first = now.date.add_days(-i64::from(today));
        for (day, name) in letters.iter().enumerate() {
            let date = first.add_days(day as i64);
            let left = x + day as f32 * cell;
            let letter = UiRect::new(left, under.bottom() + 14.0 * s, cell, 13.0 * s);
            write(c, name, letter, (true, 10.5), TextAlign::Center, ink, 0.55);
            let number = UiRect::new(left, letter.bottom() + 4.0 * s, cell, 28.0 * s);
            let (rgb, alpha) = if date == now.date {
                c.fill_circle(number.cx(), number.cy(), 14.0 * s, RED, 1.0);
                (WHITE, 1.0)
            } else {
                (ink, if date < now.date { 0.5 } else { 0.9 })
            };
            let text = date.day.to_string();
            write(c, &text, number, (true, 13.0), TextAlign::Center, rgb, alpha);
        }
    }

    fn draw_music(&mut self, c: &mut PanelCanvas<'_>, card: UiRect, active: Option<Part>) {
        let s = c.scale;
        let tall = card.h > 120.0 * s;
        let pad = 14.0 * s;
        let media = &self.state.media;
        let side = if tall { 68.0 * s } else { card.h - 2.0 * pad };
        let art = UiRect::new(card.x + pad, card.y + pad, side, side);
        let names_y = if tall { art.cy() - 20.0 * s } else { card.y + 13.0 * s };
        let names_x = art.right() + 13.0 * s;
        let names = UiRect::new(names_x, names_y, card.right() - 14.0 * s - names_x, 20.0 * s);
        let (on_dye, dyed) = self.dye.ink();
        let ink = mix_rgb(c.text_rgb(), on_dye, dyed);
        if !media.active {
            c.fill_rounded_rect(art, 14.0 * s, c.hover_rgb(), 0.07);
            c.draw_glyph(PanelGlyph::Note, art.cx(), art.cy(), side * 0.42, ink, 0.5);
            let lines = UiRect::new(names.x, art.y, names.w, art.h);
            let text = ui_strings(self.lang).nothing_playing;
            write_two_lines(c, text, lines, (true, 13.0), ink, 0.7);
            if tall {
                let glyphs = [PanelGlyph::Backward, PanelGlyph::Play, PanelGlyph::Forward];
                for (i, glyph) in glyphs.into_iter().enumerate() {
                    let r = Self::button_rect(card, i, s);
                    c.draw_glyph(glyph, r.cx(), r.cy(), 18.0 * s, ink, 0.28);
                }
            }
            return;
        }

        match &media.thumbnail {
            Some(picture) => {
                let size = (art.w.round() as usize, art.h.round() as usize);
                let kept = self.art.take().filter(|kept| kept.size == size);
                let baked = kept.unwrap_or_else(|| covering(picture, size, 14.0 * s));
                c.blit_premul_rect(&baked.pixels, size.0, size.1, art);
                self.art = Some(baked);
            }
            None => {
                c.fill_rounded_rect(art, 14.0 * s, c.hover_rgb(), 0.07);
                c.draw_glyph(PanelGlyph::Note, art.cx(), art.cy(), side * 0.42, ink, 0.6);
            }
        }
        write(c, &media.title, names, (true, 15.0), TextAlign::Left, ink, 0.98);
        let artist = UiRect::new(names.x, names.bottom(), names.w, 18.0 * s);
        write(c, &media.artist, artist, (false, 12.5), TextAlign::Left, ink, 0.72);
        let play = if media.playing {
            PanelGlyph::Pause
        } else {
            PanelGlyph::Play
        };
        let buttons = [
            (Part::Previous, PanelGlyph::Backward, 19.0),
            (Part::Play, play, 22.0),
            (Part::Next, PanelGlyph::Forward, 19.0),
        ];
        for (i, (part, glyph, size)) in buttons.into_iter().enumerate() {
            let r = Self::button_rect(card, i, s);
            if active == Some(part) {
                c.fill_circle(r.cx(), r.cy(), r.w * 0.5, ink, 0.16);
            }
            c.draw_glyph(glyph, r.cx(), r.cy(), size * s, ink, 0.95);
        }
    }

    fn draw_controls(&self, c: &mut PanelCanvas<'_>, card: UiRect, active: Option<Part>) {
        let s = c.scale;
        let t = ui_strings(self.lang);
        let accent = c.accent_rgb();
        for (i, quick) in Quick::ALL.into_iter().enumerate() {
            let r = Self::quick_rect(card, i, s);
            let motion = self.quick[quick as usize];
            let on = motion.on.value.clamp(0.0, 1.0);
            let (glyph, name, tint) = match quick {
                Quick::Network if !self.state.wifi_supported => {
                    (PanelGlyph::Ethernet, t.ethernet_title, accent)
                }
                Quick::Network => (PanelGlyph::Wifi, t.wifi_title, accent),
                Quick::Bluetooth => (PanelGlyph::Bluetooth, t.bluetooth, accent),
                Quick::Focus => (PanelGlyph::BellSlash, t.focus_dnd, INDIGO),
                Quick::Look => (PanelGlyph::Sun, t.appearance, ORANGE),
            };
            // On, it is all of its own colour, with the glass's light along its edge.
            if on > 0.01 {
                c.fill_rounded_rect(r, r.h * 0.5, tint, on);
                let rim = r.inflate(-0.5 * s);
                c.stroke_rounded_rect(rim, rim.h * 0.5, s, WHITE, 0.26 * on);
                if active == Some(Part::Quick(quick)) {
                    c.fill_rounded_rect(r, r.h * 0.5, WHITE, 0.14 * on);
                }
            }
            let ink = mix_rgb(c.text_rgb(), WHITE, on);
            let size = 24.0 * s * (1.0 + 0.16 * motion.pop.value);
            if quick == Quick::Look {
                let side = size.round().max(6.0) as u32;
                let mask = panel_glyphs::appearance_mask(side, motion.on.value);
                c.draw_mask(&mask, side, r.cx(), r.cy(), ink, 0.95);
            } else {
                c.draw_glyph(glyph, r.cx(), r.cy(), size, ink, 0.95);
            }
            if card.h >= r.h + 16.0 * s {
                let (x, w) = (r.x - 5.0 * s, r.w + 10.0 * s);
                let under = UiRect::new(x, r.bottom() + 3.0 * s, w, 15.0 * s);
                let rgb = c.text_rgb();
                write(c, name, under, (true, 10.5), TextAlign::Center, rgb, 0.72);
            }
        }
    }

    fn draw_coming(&self, c: &mut PanelCanvas<'_>, card: UiRect, now: DateTime) {
        let s = c.scale;
        let ink = c.text_rgb();
        if self.coming.is_empty() {
            let x = card.x + 32.0 * s;
            c.draw_glyph(PanelGlyph::Calendar, x, card.cy(), 26.0 * s, ink, 0.6);
            let text = UiRect::new(card.x + 58.0 * s, card.y, card.w - 72.0 * s, card.h);
            let none = ui_strings(self.lang).menubar_live_no_events;
            write_two_lines(c, none, text, (true, 13.0), ink, 0.7);
            return;
        }
        for at in 0..self.lines(card, s) {
            let r = self.line_rect(card, at, s);
            let (rgb, title, when) = match &self.coming[at] {
                Coming::Timer(timer) => {
                    let own = timer.label.as_str();
                    let none = calendar_strings(self.lang).timer;
                    let title = if own.is_empty() { none } else { own };
                    (ORANGE, title, format_timer_countdown(timer.remaining_ms))
                }
                Coming::Event(event) => {
                    let when = format_event_when(event, now, self.lang, self.use_24h);
                    (rgb_from_u32(event.color), event.title.as_str(), when)
                }
            };
            let bar = UiRect::new(r.x + 12.0 * s, r.y + 8.0 * s, 4.0 * s, r.h - 16.0 * s);
            c.fill_rounded_rect(bar, 2.0 * s, rgb, 1.0);
            let text = UiRect::new(r.x + 26.0 * s, r.cy() - 18.0 * s, r.w - 38.0 * s, 18.0 * s);
            write(c, title, text, (true, 13.0), TextAlign::Left, ink, 0.96);
            let under = UiRect::new(text.x, text.bottom(), text.w, 17.0 * s);
            write(c, &when, under, (false, 12.0), TextAlign::Left, ink, 0.68);
        }
    }

    fn draw_levels(&self, c: &mut PanelCanvas<'_>, card: UiRect) {
        let s = c.scale;
        let ink = c.text_rgb();
        for level in [Level::Volume, Level::Brightness] {
            let Some(row) = self.level_row(card, level) else {
                continue;
            };
            let (glyph, value) = match level {
                Level::Volume if self.state.muted || self.state.volume == 0 => {
                    (PanelGlyph::SpeakerMuted, 0)
                }
                Level::Volume => (PanelGlyph::Speaker, self.state.volume),
                Level::Brightness => (PanelGlyph::Sun, self.state.brightness.unwrap_or(0)),
            };
            c.draw_glyph(glyph, row.x + 27.0 * s, row.cy(), 19.0 * s, ink, 0.86);
            let grow = self.grow[level as usize].hover.value;
            c.draw_thin_slider(Self::track(row, s), f32::from(value) / 100.0, grow, true);
        }
    }
}

fn pick(action: SpotlightAction) -> PanelAction {
    PanelAction::Close(PanelOutcome::SpotlightAction(action))
}

/// What a player would say is playing, with `cover`: for the pictures.
#[cfg(test)]
pub(super) fn playing(cover: Option<shell_core::IconBitmap>) -> MediaPlaybackState {
    MediaPlaybackState {
        active: true,
        playing: true,
        title: "Midnight City".into(),
        artist: "M83".into(),
        thumbnail: cover,
    }
}
