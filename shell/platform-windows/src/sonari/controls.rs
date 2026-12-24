//! The Settings page's live controls, Mako's own: the Liquid Glass switch that rides its spring,
//! the pop-up list that opens over its button, and the glass slider.

use std::time::Instant;

use mako_ui::geom::RectF;
use mako_ui::widgets::popup::{self, PopupItem, PopupList, Release};
use mako_ui::widgets::slider::{KnobPhysics, SliderMotion};
use mako_ui::widgets::switch::{SwitchMotion, SwitchPhysics};
use shell_core::sonari::settings::ZOOM_STEPS;

use super::prefs::{self, Control, Key, PrefHit};
use super::{Damage, SonariApp, Surface};
use crate::app_window::{MakoAppWindow, vk};

#[derive(Default)]
pub(super) struct Controls {
    switches: SwitchPhysics<Key>,
    pub switch: Option<SwitchMotion<Key>>,
    pub list: Option<PopupList<Key>>,
    knob: KnobPhysics<Key>,
    pub slider: Option<SliderMotion<Key>>,
    /// The slider whose knob is held.
    dragging: Option<Key>,
}

impl Controls {
    pub(super) fn moving(&self) -> bool {
        self.switches.is_moving()
            || self.list.as_ref().is_some_and(PopupList::is_moving)
            || self.knob.is_moving()
    }

    /// Whether a list is open over the page.
    pub(super) fn listing(&self) -> bool {
        self.list.as_ref().is_some_and(PopupList::is_open)
    }

    /// The open list goes, with nothing chosen.
    pub(super) fn close_list(&mut self, now: Instant) {
        if let Some(list) = self.list.as_mut() {
            list.close(now);
        }
    }

    /// The line of the page's list whose control is held or open.
    pub(super) fn of_line(&self) -> Option<usize> {
        let held = self.switches.control.filter(|_| self.switches.pressed);
        match self.list.as_ref().map(|list| list.id).or(held) {
            Some(Key::Line(n)) => Some(n),
            _ => None,
        }
    }

    /// Leaving the page: nothing stays held or open.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The slider's rail within its control, past the value it shows.
pub(super) fn rail(control: RectF, s: f32) -> RectF {
    let value = 46.0 * s;
    let h = (4.0 * s).round();
    RectF::new(
        control.x + value,
        (control.center_y() - h * 0.5).round(),
        (control.width - value - 10.0 * s).max(8.0),
        h,
    )
}

/// The step of `count` nearest `x` along `rail`.
pub(super) fn step_at(rail: RectF, x: f32, count: usize) -> usize {
    let t = ((x - rail.x) / rail.width.max(1.0)).clamp(0.0, 1.0);
    (t * count.saturating_sub(1) as f32).round() as usize
}

impl SonariApp {
    /// Turns a switch of the settings, wherever it is. One that puts a widget on the Start Page, or
    /// takes it from there, can be undone there.
    pub(super) fn turn_switch(&mut self, key: Key, on: bool) {
        if self.turn_line(key, on) {
            return;
        }
        let before = self.prefs.settings.start_pages.clone();
        prefs::set_toggle(&mut self.prefs.settings, key, on);
        self.page_steps.done(before, &self.prefs.settings.start_pages);
    }

    /// The row of the settings page showing `key`.
    fn pref_row(&mut self, key: Key) -> Option<prefs::Row> {
        let t = self.strings();
        self.prefs_page().row(key, t)
    }

    fn pref_rect(&mut self, key: Key) -> Option<RectF> {
        let page = self.prefs_page();
        self.prefs_geom(&page).control(key)
    }

    fn redraw_controls(&mut self) {
        self.damage.mark(Damage::Redraw);
    }

    /// A press on the settings page. True when a control took it whole (a list, a slider); a
    /// switch answers when the button is let go.
    pub(super) fn control_press(&mut self, x: f32, y: f32) -> bool {
        if self.surface() != Surface::Settings {
            return false;
        }
        let now = Instant::now();
        if let Some(list) = self.controls.list.as_mut().filter(|l| l.is_open()) {
            if !list.press(x, y, false, now) {
                list.close(now);
            }
            self.redraw_controls();
            return true;
        }
        let page = self.prefs_page();
        let geom = self.prefs_geom(&page);
        let Some(PrefHit::Control(key)) = geom.hit_on(&page, self.prefs_nav.state.choosing, x, y) else {
            return false;
        };
        let (Some(row), Some(rect)) = (page.row(key, self.strings()), geom.control(key)) else {
            return false;
        };
        let reduced = self.reduced_motion();
        match &row.control {
            Control::Toggle(on) => {
                self.controls.switches.set_reduced_motion(reduced);
                self.controls.switches.press(key, *on, Some(x));
                self.redraw_controls();
                false
            }
            Control::Choice(choices, current) => {
                self.prefs_nav.leave_fields();
                self.prefs_search_focused = false;
                self.open_list_of(key, rect, choices, *current);
                if let Some(list) = self.controls.list.as_mut() {
                    list.press(x, y, true, now);
                }
                true
            }
            Control::Slider { count, .. } => {
                self.controls.knob.set_reduced_motion(reduced);
                self.controls.dragging = Some(key);
                self.controls.knob.track_pointer(now, x);
                self.slide_to(key, step_at(rail(rect, self.scale), x, *count));
                true
            }
            _ => false,
        }
    }

    fn open_list_of(&mut self, key: Key, rect: RectF, choices: &[String], current: usize) {
        let widest = choices.iter().map(|c| popup::label_width(&mut self.scene.text, c, self.scale)).fold(0.0, f32::max);
        let items: Vec<PopupItem> = choices.iter().map(|c| PopupItem::label(c.clone())).collect();
        let mut list = PopupList::open(key, rect, items, Some(current), widest, self.layout.page, self.scale, Instant::now());
        list.set_reduced_motion(self.reduced_motion());
        self.controls.list = Some(list);
        self.redraw_controls();
    }

    /// The keyboard opens the list of `key`, or has its switch start on its way. False when it is
    /// no list: what a click does is still to be done.
    pub(super) fn open_control(&mut self, key: Key) -> bool {
        match (self.pref_row(key).map(|row| row.control), self.pref_rect(key)) {
            (Some(Control::Choice(choices, current)), Some(rect)) => {
                self.open_list_of(key, rect, &choices, current);
                true
            }
            (Some(Control::Toggle(on)), _) => {
                let reduced = self.reduced_motion();
                self.controls.switches.set_reduced_motion(reduced);
                self.controls.switches.begin(key, on);
                false
            }
            _ => false,
        }
    }

    /// The arrows on a slider: a step up or down. False when `key` is none.
    pub(super) fn nudge_slider(&mut self, window: &mut MakoAppWindow, key: Key, up: bool) -> bool {
        let Some(Control::Slider { index, count, .. }) = self.pref_row(key).map(|row| row.control) else {
            return false;
        };
        let to = index.saturating_add_signed(if up { 1 } else { -1 }).min(count.saturating_sub(1));
        if to != index && self.choose_pref(key, to) {
            self.settings_changed(window);
        }
        self.damage.mark(Damage::Full);
        true
    }

    /// The pointer moved on the settings page.
    pub(super) fn control_move(&mut self, x: f32, y: f32) {
        if let Some(list) = self.controls.list.as_mut().filter(|l| l.is_open()) {
            if list.point_at(x, y) {
                self.redraw_controls();
            }
            return;
        }
        if let Some(key) = self.controls.dragging {
            self.controls.knob.track_pointer(Instant::now(), x);
            if let (Some(row), Some(rect)) = (self.pref_row(key), self.pref_rect(key))
                && let Control::Slider { count, .. } = row.control
            {
                self.slide_to(key, step_at(rail(rect, self.scale), x, count));
            }
            return;
        }
        if self.controls.switches.pressed {
            let travel = mako_ui::widgets::switch::TRAVEL * self.scale;
            if self.controls.switches.drag(x, travel, self.scale) {
                self.redraw_controls();
            }
        }
    }

    /// The button was let go. True when a control took it (the click is not the row's).
    pub(super) fn control_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let now = Instant::now();
        if let Some(list) = self.controls.list.as_mut().filter(|l| l.is_open()) {
            let key = list.id;
            match list.release(x, y, now) {
                Release::Choose(index) => {
                    list.close(now);
                    if self.choose_pref(key, index) {
                        self.settings_changed(window);
                    }
                }
                Release::Dismiss => list.close(now),
                Release::Keep => {}
            }
            self.redraw_controls();
            return true;
        }
        if self.controls.dragging.take().is_some() {
            self.controls.knob.pointer = None;
            self.follow_zooms();
            self.persist(window);
            self.redraw_controls();
            return true;
        }
        if self.controls.switches.pressed {
            let key = self.controls.switches.control;
            let dragged = self.controls.switches.release();
            self.redraw_controls();
            if let (Some(key), Some(on)) = (key, dragged) {
                self.prefs_nav.pressed = None;
                self.turn_switch(key, on);
                self.settings_changed(window);
                return true;
            }
        }
        false
    }

    /// Sets the slider `key` to step `index`, when that is a change.
    fn slide_to(&mut self, key: Key, index: usize) {
        let before = self.prefs.settings.page_zoom;
        if key == Key::PageZoom && ZOOM_STEPS.get(index).is_some_and(|z| (z - before).abs() < 0.001) {
            return;
        }
        self.choose_pref(key, index);
        self.web.set_settings(&self.engine_settings());
        self.damage.mark(Damage::Full);
    }

    /// Keys while a list is open. False when there is none.
    pub(super) fn control_key(&mut self, window: &mut MakoAppWindow, key: u16) -> bool {
        let now = Instant::now();
        let Some(list) = self.controls.list.as_mut().filter(|l| l.is_open()) else {
            return false;
        };
        match key {
            vk::UP => {
                list.step_highlight(false);
            }
            vk::DOWN => {
                list.step_highlight(true);
            }
            vk::ENTER | vk::SPACE => {
                let chosen = list.highlighted().map(|i| (list.id, i));
                list.close(now);
                if let Some((id, index)) = chosen
                    && self.choose_pref(id, index)
                {
                    self.settings_changed(window);
                }
            }
            vk::HOME | vk::END => {
                list.step_to_edge(key == vk::END);
            }
            vk::ESCAPE | vk::TAB => list.close(now),
            _ => {}
        }
        self.redraw_controls();
        true
    }

    /// The wheel over an open list scrolls it. False when there is none.
    pub(super) fn control_wheel(&mut self, delta: f32) -> bool {
        let Some(list) = self.controls.list.as_mut().filter(|l| l.is_open()) else {
            return false;
        };
        if list.scroll_by(delta) {
            self.redraw_controls();
        }
        true
    }

    /// One animation frame of the controls.
    pub(super) fn step_controls(&mut self) {
        if self.surface() != Surface::Settings {
            self.controls.reset();
            return;
        }
        let now = Instant::now();
        if let Some(key) = self.controls.switches.control {
            let on = match self.pref_row(key).map(|r| r.control) {
                Some(Control::Toggle(on)) => Some(on),
                _ => None,
            };
            let moved = self.controls.switches.step(now, on);
            let motion = self.controls.switches.motion();
            if moved || motion != self.controls.switch {
                self.controls.switch = motion;
                self.redraw_controls();
            }
        }
        if let Some(list) = self.controls.list.as_mut() {
            let changed = list.step(now);
            if list.is_gone() {
                self.controls.list = None;
                self.redraw_controls();
            } else if changed {
                self.redraw_controls();
            }
        }
        if self.controls.dragging.is_some() || self.controls.knob.is_moving() {
            let scale = self.scale;
            if self.controls.knob.step(now, self.controls.dragging, scale) {
                self.redraw_controls();
            }
            self.controls.slider = self.controls.knob.motion();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slider_snaps_to_its_nearest_step() {
        let r = rail(RectF::new(0.0, 0.0, 200.0, 26.0), 1.0);
        assert_eq!(step_at(r, r.x - 50.0, 9), 0);
        assert_eq!(step_at(r, r.right() + 50.0, 9), 8);
        assert_eq!(step_at(r, r.x + r.width * 0.5, 9), 4);
    }

    #[test]
    fn a_list_closes_when_the_window_is_left() {
        let (now, page) = (Instant::now(), RectF::new(0.0, 0.0, 800.0, 600.0));
        let mut controls = Controls::default();
        controls.close_list(now);
        let items = vec![PopupItem::label("Google".to_string()), PopupItem::label("DuckDuckGo".to_string())];
        let list = PopupList::open(Key::SearchEngine, RectF::new(300.0, 200.0, 160.0, 24.0), items, Some(0), 120.0, page, 1.0, now);
        controls.list = Some(list);
        assert!(controls.listing());
        controls.close_list(now);
        assert!(!controls.listing());
    }
}
