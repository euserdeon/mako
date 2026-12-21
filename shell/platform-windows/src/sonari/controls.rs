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
fn step_at(rail: RectF, x: f32, count: usize) -> usize {
    let t = ((x - rail.x) / rail.width.max(1.0)).clamp(0.0, 1.0);
    (t * count.saturating_sub(1) as f32).round() as usize
}

impl SonariApp {
    /// The row of the settings page showing `key`.
    fn pref_row(&self, key: Key) -> Option<prefs::Row> {
        self.prefs_groups().into_iter().flat_map(|g| g.rows).find(|r| r.key == key)
    }

    fn pref_rect(&mut self, key: Key) -> Option<RectF> {
        let groups = self.prefs_groups();
        self.prefs_geom(&groups).control(key)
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
        let groups = self.prefs_groups();
        let geom = self.prefs_geom(&groups);
        let Some(PrefHit::Control(key)) = geom.hit(x, y) else {
            return false;
        };
        let (Some(row), Some(rect)) = (
            groups.iter().flat_map(|g| &g.rows).find(|r| r.key == key),
            geom.control(key),
        ) else {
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
                let widest = choices
                    .iter()
                    .map(|c| popup::label_width(&mut self.scene.text, c, self.scale))
                    .fold(0.0, f32::max);
                let items: Vec<PopupItem> = choices.iter().map(|c| PopupItem::label(c.clone())).collect();
                let mut list = PopupList::open(key, rect, items, Some(*current), widest, self.layout.page, self.scale, now);
                list.set_reduced_motion(reduced);
                list.press(x, y, true, now);
                self.controls.list = Some(list);
                self.redraw_controls();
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
                    prefs::set_choice(&mut self.prefs.settings, key, index);
                    self.settings_changed(window);
                }
                Release::Dismiss => list.close(now),
                Release::Keep => {}
            }
            self.redraw_controls();
            return true;
        }
        if self.controls.dragging.take().is_some() {
            self.controls.knob.pointer = None;
            self.persist(window);
            self.redraw_controls();
            return true;
        }
        if self.controls.switches.pressed {
            let key = self.controls.switches.control;
            let dragged = self.controls.switches.release();
            self.redraw_controls();
            if let (Some(key), Some(on)) = (key, dragged) {
                match key {
                    Key::ExtEnabled(n) => self.set_extension_enabled(n, on),
                    _ => {
                        prefs::set_toggle(&mut self.prefs.settings, key, on);
                        self.settings_changed(window);
                    }
                }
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
        prefs::set_choice(&mut self.prefs.settings, key, index);
        self.web.set_settings(&self.prefs.settings);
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
            vk::ENTER => {
                let chosen = list.highlighted().map(|i| (list.id, i));
                list.close(now);
                if let Some((id, index)) = chosen {
                    prefs::set_choice(&mut self.prefs.settings, id, index);
                    self.settings_changed(window);
                }
            }
            vk::ESCAPE => list.close(now),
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
}
