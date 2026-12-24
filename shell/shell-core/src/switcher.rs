//! Pure-Rust MRU window order tracker and Liquid Glass `Alt+Tab` Window Switcher state machine.
//!
//! Tracks Most Recently Used application order from live window snapshots, groups eligible
//! windows per application (matching the Dock's `should_show_in_dock` policy), and drives viscous
//! Liquid Glass open/close morphing, gliding selection lens, horizontal scrolling, and `Q`/`H`
//! actions with guaranteed `0.00%` idle animation cost once settled.

use std::collections::HashMap;
use std::time::Duration;

use crate::policy::should_show_in_dock;
use crate::window::{
    WindowId, WindowInfo, app_windows_all_minimized, app_windows_focused, display_name_from_exe,
    normalize_app_id, order_app_window_ids, primary_app_window,
};

/// One application entry shown inside the Liquid Glass `Alt+Tab` switcher capsule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitcherAppEntry {
    pub app_id: String,
    pub display_name: String,
    pub exec_path: String,
    pub primary_window: WindowId,
    pub windows: Vec<WindowId>,
    pub is_minimized: bool,
    pub is_focused: bool,
}

/// Lifecycle phase of the `Alt+Tab` Window Switcher overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SwitcherPhase {
    #[default]
    Hidden,
    Opening,
    Active,
    Closing,
}

/// Maintains Most Recently Used (`MRU`) application order across live window snapshots.
#[derive(Debug, Clone, Default)]
pub struct MruWindowOrder {
    /// Lowercase `app_id`s ordered most-recently-focused first (index 0).
    order: Vec<String>,
}

impl MruWindowOrder {
    pub fn new() -> Self {
        Self { order: Vec::new() }
    }

    /// Updates MRU order from the latest window snapshot and returns grouped switcher entries
    /// ordered most-recently-used first.
    pub fn sync_and_build(
        &mut self,
        windows: &[WindowInfo],
        shell_pid: u32,
    ) -> Vec<SwitcherAppEntry> {
        let mut grouped: HashMap<String, Vec<&WindowInfo>> = HashMap::new();

        for win in windows {
            if !should_show_in_dock(win, shell_pid) {
                continue;
            }
            let key = if !win.app_id.trim().is_empty() {
                win.app_id.to_ascii_lowercase()
            } else {
                normalize_app_id(&win.exe_path, &win.title)
            };
            grouped.entry(key).or_default().push(win);
        }

        let focused_app = grouped
            .iter()
            .find(|(_, wins)| app_windows_focused(wins))
            .map(|(key, _)| key.clone());

        // Prune closed applications while preserving existing MRU order for surviving apps.
        self.order.retain(|id| grouped.contains_key(id));

        // Promote currently focused app to index 0.
        if let Some(active) = focused_app {
            if let Some(pos) = self.order.iter().position(|id| id == &active) {
                if pos > 0 {
                    let id = self.order.remove(pos);
                    self.order.insert(0, id);
                }
            } else {
                self.order.insert(0, active);
            }
        }

        // Append newly discovered apps deterministically (visible before minimized, then by name).
        let mut unseen: Vec<(bool, String)> = grouped
            .iter()
            .filter(|(k, _)| !self.order.iter().any(|existing| existing == *k))
            .map(|(k, wins)| {
                let all_min = app_windows_all_minimized(wins);
                (all_min, k.clone())
            })
            .collect();
        unseen.sort();
        for (_, key) in unseen {
            self.order.push(key);
        }

        let mut entries = Vec::with_capacity(self.order.len());
        for key in &self.order {
            let Some(wins) = grouped.remove(key) else {
                continue;
            };
            let primary = primary_app_window(&wins).unwrap_or(wins[0]);
            let is_focused = app_windows_focused(&wins);
            let is_minimized = app_windows_all_minimized(&wins);
            let window_ids = order_app_window_ids(&wins);
            entries.push(SwitcherAppEntry {
                app_id: key.clone(),
                display_name: display_name_from_exe(&primary.exe_path, &primary.title),
                exec_path: primary.exe_path.clone(),
                primary_window: primary.id,
                windows: window_ids,
                is_minimized,
                is_focused,
            });
        }

        entries
    }
}

/// Longest an app chosen with the switcher is taken to be still on its way to the front.
const ARRIVES_WITHIN: Duration = Duration::from_millis(1500);

/// The app the switcher last chose, until its window is in front. The user has moved on to it the
/// moment they let go of `Alt`, but its window comes tens of milliseconds later, a slow app's up
/// to a second. `Alt+Tab` pressed again meanwhile would take the app before it for the current
/// one, and choose the same app once more: pressed fast, the switcher seemed not to answer.
#[derive(Debug, Clone, Default)]
pub struct AppOnItsWay {
    app: Option<(String, Duration)>,
    /// Those that may still be seen in front before it: the one it was chosen from, and the ones
    /// chosen just before that had not arrived either.
    passing: Vec<String>,
}

impl AppOnItsWay {
    /// `app` was chosen at `now`, with `front` in front.
    pub fn set_off(&mut self, app: &str, front: Option<&str>, now: Duration) {
        let earlier = self.leading(front, now).map(str::to_owned);
        if earlier.is_none() {
            self.passing.clear();
        }
        self.passing.extend(earlier.into_iter().chain(front.map(str::to_owned)));
        self.app = Some((app.to_owned(), now));
    }

    /// The app that counts as the current one though `front` is in front, if it is still on its
    /// way. Any other app in front is the user's doing, and the current one from there on.
    pub fn leading(&self, front: Option<&str>, now: Duration) -> Option<&str> {
        let (app, since) = self.app.as_ref()?;
        let on_its_way = now.saturating_sub(*since) < ARRIVES_WITHIN
            && front.is_none_or(|front| front == app || self.passing.iter().any(|a| a == front));
        on_its_way.then_some(app.as_str())
    }
}

/// Lightweight 1D viscous spring (self-contained in `shell-core`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct SwitcherSpring {
    value: f32,
    velocity: f32,
    target: f32,
}

impl SwitcherSpring {
    const fn settled(v: f32) -> Self {
        Self {
            value: v,
            velocity: 0.0,
            target: v,
        }
    }

    fn snap(&mut self, v: f32) {
        let v = if v.is_finite() { v } else { 0.0 };
        self.value = v;
        self.target = v;
        self.velocity = 0.0;
    }

    fn set_target(&mut self, t: f32) {
        if t.is_finite() {
            self.target = t;
        }
    }

    fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < 0.003 && self.velocity.abs() < 0.02
    }

    fn step(&mut self, dt: f32, stiffness: f32, damping: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let h = dt.min(0.05) * 0.5;
        for _ in 0..2 {
            let accel = -stiffness * (self.value - self.target) - damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

/// Critically damped: the switcher fades with no bounce.
const MORPH_STIFFNESS: f32 = 300.0;
const MORPH_DAMPING: f32 = 34.6;

/// How the glass pours out, as Control Center's does: viscous springs, its height leading its
/// width, each a little past its size and back (damping ratio 0.72 at 23 rad/s, and 0.66 at
/// 17.5 rad/s: about 4% and 6% over). A little quicker than a panel: it is asked for by a key.
const POUR_TALL_STIFFNESS: f32 = 529.0;
const POUR_TALL_DAMPING: f32 = 33.1;
const POUR_WIDE_STIFFNESS: f32 = 306.0;
const POUR_WIDE_DAMPING: f32 = 23.1;
/// The width sets off this long after the height.
const POUR_WIDE_LAG: f32 = 0.045;
/// Gathering back (cancelled): quicker, and critically damped so it never passes the droplet.
const GATHER_STIFFNESS: f32 = 620.0;
const GATHER_DAMPING: f32 = 49.8;

/// The selection is a drop of liquid: its front goes to the chosen app quickly and a little past
/// it (damping ratio 0.78 at 34 rad/s), its back follows more slowly (0.90 at 22 rad/s), so it
/// draws out on the way and gathers up as it lands.
const DROP_LEAD_STIFFNESS: f32 = 1156.0;
const DROP_LEAD_DAMPING: f32 = 53.0;
const DROP_TAIL_STIFFNESS: f32 = 484.0;
const DROP_TAIL_DAMPING: f32 = 39.6;

/// Going several apps over (round the end, from the last to the first), the drop sweeps across
/// every icon on the way. The further it still has to go the softer it is pulled (`SWEEP_EASE` for
/// each app past the next), so it is seen passing them, and the firmer it is held (`SWEEP_HOLD`);
/// the last of the way is a step like any other, and lands like one.
const SWEEP_EASE: f32 = 0.16;
const SWEEP_HOLD: f32 = 0.05;
/// `Tab` pressed again within this long (seconds) of the last time is one of a run of them.
const RUN_OF_TABS: f32 = 0.25;
/// In a run the drop does not travel: it is on the app each `Tab` comes to in the very next frame,
/// its front and its back this far short of it (in apps), and only lands there. Were it to go all
/// the way each time, or round the end over every icon, it would be over some other app for most of
/// a quick run, and the switcher look stuck.
const RUN_LEAD_SHORT: f32 = 0.0;
const RUN_TAIL_SHORT: f32 = 0.3;
/// The most its back trails its front, in apps: one piece of liquid, never a thread over the row.
const DROP_DRAW: f32 = 1.3;

const SCROLL_STIFFNESS: f32 = 420.0;
const SCROLL_DAMPING: f32 = 36.0;

/// The name under the panel: the old one fades out, then the new one fades in (seconds). Only one
/// is ever there, so two names never show through each other.
const CAPTION_OUT: f32 = 0.06;
const CAPTION_IN: f32 = 0.14;
/// How wide the glass must have poured out before the name comes in under it: until then the
/// glass is still rising through the name's place.
const CAPTION_AFTER_POUR: f32 = 0.9;

/// Pure UI/motion state machine for the floating Liquid Glass `Alt+Tab` Window Switcher.
#[derive(Debug, Clone)]
pub struct WindowSwitcherState {
    phase: SwitcherPhase,
    entries: Vec<SwitcherAppEntry>,
    selected: usize,
    morph: SwitcherSpring,
    /// How far the glass has poured out (`0` a droplet, `1` its size): its height, and its
    /// width, which sets off `wide_lag` seconds later.
    pour_tall: SwitcherSpring,
    pour_wide: SwitcherSpring,
    wide_lag: f32,
    /// The selection's drop, its front and its back, in slot-index units (`0.0..entries.len()-1`).
    drop_lead: SwitcherSpring,
    drop_tail: SwitcherSpring,
    /// How much longer another `Tab` would be one of a run (`RUN_OF_TABS`).
    run_left: f32,
    /// Smooth horizontal scroll offset in slot-index units when apps overflow the visible strip.
    scroll_slot: SwitcherSpring,
    /// Number of visible slots in the horizontal strip (set by layout for scroll clamping).
    visible_slots: usize,
    /// The name shown under the panel and how far it has faded in (`0..=1`, linear in time). It
    /// is the chosen app's once the one before it has faded out.
    caption: String,
    caption_fade: f32,
}

impl Default for WindowSwitcherState {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowSwitcherState {
    pub const fn new() -> Self {
        Self {
            phase: SwitcherPhase::Hidden,
            entries: Vec::new(),
            selected: 0,
            morph: SwitcherSpring::settled(0.0),
            pour_tall: SwitcherSpring::settled(0.0),
            pour_wide: SwitcherSpring::settled(0.0),
            wide_lag: 0.0,
            drop_lead: SwitcherSpring::settled(0.0),
            drop_tail: SwitcherSpring::settled(0.0),
            run_left: 0.0,
            scroll_slot: SwitcherSpring::settled(0.0),
            visible_slots: 9,
            caption: String::new(),
            caption_fade: 0.0,
        }
    }

    pub const fn phase(&self) -> SwitcherPhase {
        self.phase
    }

    pub const fn is_visible(&self) -> bool {
        !matches!(self.phase, SwitcherPhase::Hidden)
    }

    pub const fn is_interactive(&self) -> bool {
        matches!(self.phase, SwitcherPhase::Opening | SwitcherPhase::Active)
    }

    pub fn entries(&self) -> &[SwitcherAppEntry] {
        &self.entries
    }

    pub const fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn selected_entry(&self) -> Option<&SwitcherAppEntry> {
        self.entries.get(self.selected)
    }

    pub fn morph_progress(&self) -> f32 {
        self.morph.value.clamp(0.0, 1.05)
    }

    /// How far the glass has poured out, as (height, width): `0` the droplet it starts as, `1`
    /// its size, a little past `1` while it lands.
    pub fn pour(&self) -> (f32, f32) {
        (self.pour_tall.value.max(0.0), self.pour_wide.value.max(0.0))
    }

    pub fn opacity(&self) -> f32 {
        // Fully there by half way: the rest of the motion is seen, not faded through.
        let t = (self.morph.value / 0.5).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Where the selection's drop is, in slot-index units: its front and its back. They are the
    /// same slot at rest, and apart while it flows to another app.
    pub fn drop_slots(&self) -> (f32, f32) {
        (self.drop_lead.value, self.drop_tail.value)
    }

    fn drop_settled(&self) -> bool {
        self.drop_lead.is_settled() && self.drop_tail.is_settled()
    }

    fn drop_rests_at(&mut self, slot: usize) {
        self.drop_lead.snap(slot as f32);
        self.drop_tail.snap(slot as f32);
    }

    fn drop_to(&mut self, slot: usize) {
        self.drop_lead.set_target(slot as f32);
        self.drop_tail.set_target(slot as f32);
    }

    fn step_drop(&mut self, dt: f32) {
        let to_go = (self.drop_lead.target - self.drop_lead.value).abs();
        let past = (to_go - 1.0).max(0.0);
        let pace = (1.0 + SWEEP_EASE * past).recip();
        let pull = pace * pace;
        let hold = pace * (1.0 + SWEEP_HOLD * past).min(1.25);
        self.drop_lead
            .step(dt, DROP_LEAD_STIFFNESS * pull, DROP_LEAD_DAMPING * hold);
        self.drop_tail
            .step(dt, DROP_TAIL_STIFFNESS * pull, DROP_TAIL_DAMPING * hold);
        // Drawn out as far as it goes, its back comes along with its front.
        let drawn = self.drop_lead.value - self.drop_tail.value;
        if drawn.abs() > DROP_DRAW {
            self.drop_tail.value = self.drop_lead.value - DROP_DRAW.copysign(drawn);
            self.drop_tail.velocity = self.drop_lead.velocity;
        }
    }

    /// The name under the panel and how opaque it is (`0..=1`).
    pub fn caption(&self) -> (&str, f32) {
        let t = self.caption_fade;
        (&self.caption, t * t * (3.0 - 2.0 * t))
    }

    /// The name that belongs under the panel now; none while the glass is still on its way.
    fn wanted_caption(&self) -> Option<&str> {
        let there = match self.phase {
            SwitcherPhase::Active => true,
            SwitcherPhase::Opening => self.pour_wide.value >= CAPTION_AFTER_POUR,
            SwitcherPhase::Closing | SwitcherPhase::Hidden => false,
        };
        self.selected_entry()
            .filter(|_| there)
            .map(|entry| entry.display_name.as_str())
    }

    fn caption_settled(&self) -> bool {
        match self.wanted_caption() {
            Some(name) => name == self.caption && self.caption_fade >= 1.0,
            None => self.caption_fade <= 0.0,
        }
    }

    fn step_caption(&mut self, dt: f32) {
        if self.wanted_caption() == Some(self.caption.as_str()) {
            self.caption_fade = (self.caption_fade + dt / CAPTION_IN).min(1.0);
            return;
        }
        self.caption_fade = (self.caption_fade - dt / CAPTION_OUT).max(0.0);
        if self.caption_fade <= 0.0
            && let Some(name) = self.wanted_caption().map(str::to_owned)
        {
            self.caption = name;
        }
    }

    /// Current smooth horizontal scroll offset in slot-index units.
    pub fn scroll_slot(&self) -> f32 {
        self.scroll_slot.value.max(0.0)
    }

    pub fn set_visible_slots(&mut self, slots: usize) {
        self.visible_slots = slots.max(1);
        self.update_scroll_target();
    }

    /// Opens the switcher with `entries` (MRU-ordered). Selects the second app (`index 1`) on
    /// forward `Alt+Tab` or wraps to the last app on `Alt+Shift+Tab` (`reverse == true`).
    pub fn open(&mut self, entries: Vec<SwitcherAppEntry>, reverse: bool) -> bool {
        if entries.is_empty() {
            return false;
        }
        let initial = if entries.len() == 1 {
            0
        } else if reverse {
            entries.len() - 1
        } else {
            1
        };
        self.entries = entries;
        self.selected = initial;
        self.drop_rests_at(initial);
        self.scroll_slot.snap(0.0);
        self.update_scroll_target();
        self.scroll_slot.snap(self.scroll_slot.target);

        // The `Tab` that opens it is the first of the run.
        self.run_left = RUN_OF_TABS;
        let was_hidden = self.phase == SwitcherPhase::Hidden;
        self.phase = SwitcherPhase::Opening;
        if was_hidden {
            self.morph = SwitcherSpring::settled(0.0);
            self.pour_tall = SwitcherSpring::settled(0.0);
            self.pour_wide = SwitcherSpring::settled(0.0);
            self.wide_lag = POUR_WIDE_LAG;
            self.caption_fade = 0.0;
        }
        self.morph.set_target(1.0);
        self.pour_tall.set_target(1.0);
        self.pour_wide.set_target(1.0);
        true
    }

    /// Advances selection cyclically by `delta` (`+1` for Tab/Right, `-1` for Shift+Tab/Left).
    pub fn step_selection(&mut self, delta: i32) {
        if !self.is_interactive() || self.entries.is_empty() {
            return;
        }
        let len = self.entries.len() as i32;
        let next = (self.selected as i32 + delta).rem_euclid(len) as usize;
        let round_the_end = (next as i32 - self.selected as i32).abs() > 1;
        self.selected = next;
        self.drop_to(next);
        self.update_scroll_target();
        if self.run_left > 0.0 {
            self.drop_lands(if round_the_end { 0.0 } else { delta.signum() as f32 });
        }
        self.run_left = RUN_OF_TABS;
    }

    /// Has the drop on the app it was just sent to, about to land there from the side it came from
    /// (`way`: the direction, 0 for none), and the row scrolled so far that the app is in it.
    fn drop_lands(&mut self, way: f32) {
        for (end, short) in
            [(&mut self.drop_lead, RUN_LEAD_SHORT), (&mut self.drop_tail, RUN_TAIL_SHORT)]
        {
            end.value = end.target - short * way;
            end.velocity = 0.0;
        }
        let scroll = &mut self.scroll_slot;
        scroll.value = scroll.target - (scroll.target - scroll.value).clamp(-0.5, 0.5) * way.abs();
        scroll.velocity = 0.0;
    }

    /// Moves selection directly to `idx`, the app the pointer is over: the drop keeps up with it.
    pub fn select_index(&mut self, idx: usize) {
        if !self.is_interactive() || idx >= self.entries.len() {
            return;
        }
        let way = (idx as f32 - self.selected as f32).clamp(-1.0, 1.0);
        self.selected = idx;
        self.drop_to(idx);
        self.update_scroll_target();
        if way != 0.0 {
            // The hand is there already: going after it, the drop would be under some other app.
            self.drop_lands(way);
        }
    }

    /// Removes the currently selected app (after pressing `Q` to quit/close it) while keeping the
    /// switcher open so the user can keep stepping or pressing `Q` on additional apps.
    pub fn remove_selected(&mut self) -> Option<SwitcherAppEntry> {
        if !self.is_interactive() || self.selected >= self.entries.len() {
            return None;
        }
        let removed = self.entries.remove(self.selected);
        if self.entries.is_empty() {
            self.gather();
        } else {
            self.selected = self.selected.min(self.entries.len() - 1);
            self.drop_to(self.selected);
            self.update_scroll_target();
        }
        Some(removed)
    }

    /// Marks the currently selected app as minimized (after pressing `H` to hide it).
    pub fn mark_selected_minimized(&mut self) -> Option<SwitcherAppEntry> {
        if !self.is_interactive() {
            return None;
        }
        let entry = self.entries.get_mut(self.selected)?;
        entry.is_minimized = true;
        entry.is_focused = false;
        Some(entry.clone())
    }

    /// Commits the current selection (when `Alt` is released or an icon is clicked); the switcher
    /// is `Hidden` at once.
    pub fn commit(&mut self) -> Option<SwitcherAppEntry> {
        if !self.is_interactive() {
            return None;
        }
        let chosen = self.entries.get(self.selected).cloned();
        // Gone at once, as macOS's switcher is when Command comes up: the chosen window comes
        // forward over a screen without it, and nothing of it lingers over that animation.
        self.hide_now();
        chosen
    }

    /// Cancels the switcher (`Esc` or right-click) without changing focus.
    pub fn cancel(&mut self) {
        if self.is_interactive() {
            if self.morph.value <= 0.003 && self.morph.velocity.abs() < 0.02 {
                self.hide_now();
            } else {
                self.gather();
            }
        }
    }

    /// Starts closing: the glass gathers back into its droplet as it fades.
    fn gather(&mut self) {
        self.phase = SwitcherPhase::Closing;
        self.morph.set_target(0.0);
        self.pour_tall.set_target(0.0);
        self.pour_wide.set_target(0.0);
        self.wide_lag = 0.0;
    }

    /// Hidden, with nothing left moving.
    fn hide_now(&mut self) {
        self.phase = SwitcherPhase::Hidden;
        self.morph = SwitcherSpring::settled(0.0);
        self.pour_tall = SwitcherSpring::settled(0.0);
        self.pour_wide = SwitcherSpring::settled(0.0);
        self.wide_lag = 0.0;
        self.caption_fade = 0.0;
        self.entries.clear();
    }

    /// Immediately hides and zeroes all springs.
    pub fn reset_hidden(&mut self) {
        self.phase = SwitcherPhase::Hidden;
        self.entries.clear();
        self.selected = 0;
        self.morph = SwitcherSpring::settled(0.0);
        self.pour_tall = SwitcherSpring::settled(0.0);
        self.pour_wide = SwitcherSpring::settled(0.0);
        self.wide_lag = 0.0;
        self.drop_rests_at(0);
        self.scroll_slot = SwitcherSpring::settled(0.0);
        self.caption.clear();
        self.caption_fade = 0.0;
    }

    fn update_scroll_target(&mut self) {
        let count = self.entries.len();
        let vis = self.visible_slots.max(1);
        if count <= vis {
            self.scroll_slot.set_target(0.0);
            return;
        }
        let max_scroll = (count - vis) as f32;
        let sel = self.selected as f32;
        let mut target = self.scroll_slot.target.clamp(0.0, max_scroll);
        if sel < target {
            target = sel;
        } else if sel >= target + vis as f32 {
            target = sel - vis as f32 + 1.0;
        }
        self.scroll_slot.set_target(target.clamp(0.0, max_scroll));
    }

    /// Returns `true` only while springs are moving (`false` once settled in `Active` or `Hidden`).
    pub fn is_animating(&self) -> bool {
        match self.phase {
            SwitcherPhase::Hidden => false,
            SwitcherPhase::Opening | SwitcherPhase::Closing => {
                !self.morph.is_settled()
                    || !self.pour_settled()
                    || !self.drop_settled()
                    || !self.scroll_slot.is_settled()
            }
            SwitcherPhase::Active => {
                // Until a run of `Tab`s is over too, as nothing else tells the time here.
                !self.drop_settled()
                    || !self.scroll_slot.is_settled()
                    || !self.caption_settled()
                    || self.run_left > 0.0
            }
        }
    }

    fn pour_settled(&self) -> bool {
        self.wide_lag <= 0.0 && self.pour_tall.is_settled() && self.pour_wide.is_settled()
    }

    /// Snaps every spring and caption transition immediately to its target (for reduced motion).
    pub fn snap_to_targets(&mut self) -> bool {
        if self.phase == SwitcherPhase::Hidden {
            return false;
        }
        self.run_left = 0.0;
        let prev_phase = self.phase;
        let prev_morph = self.morph.value;
        let prev_drop = self.drop_slots();
        let prev_scroll = self.scroll_slot.value;
        let prev_pour = (self.pour_tall.value, self.pour_wide.value);
        let prev_caption = self.caption_fade;

        self.morph.snap(self.morph.target);
        self.pour_tall.snap(self.pour_tall.target);
        self.pour_wide.snap(self.pour_wide.target);
        self.wide_lag = 0.0;
        self.drop_lead.snap(self.drop_lead.target);
        self.drop_tail.snap(self.drop_tail.target);
        self.scroll_slot.snap(self.scroll_slot.target);
        match self.phase {
            SwitcherPhase::Opening => self.phase = SwitcherPhase::Active,
            SwitcherPhase::Closing => self.hide_now(),
            SwitcherPhase::Active | SwitcherPhase::Hidden => {}
        }
        if self.phase != SwitcherPhase::Hidden {
            match self.wanted_caption().map(str::to_owned) {
                Some(name) => {
                    self.caption = name;
                    self.caption_fade = 1.0;
                }
                None => self.caption_fade = 0.0,
            }
        }
        prev_phase != self.phase
            || self.caption_fade != prev_caption
            || (self.morph.value - prev_morph).abs() > 1e-4
            || (self.pour_tall.value - prev_pour.0).abs() > 1e-4
            || (self.pour_wide.value - prev_pour.1).abs() > 1e-4
            || (self.drop_lead.value - prev_drop.0).abs() > 1e-4
            || (self.drop_tail.value - prev_drop.1).abs() > 1e-4
            || (self.scroll_slot.value - prev_scroll).abs() > 1e-4
    }

    /// Advances all springs by `dt` seconds. Returns `true` if a frame should be presented.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.phase == SwitcherPhase::Hidden || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let prev_phase = self.phase;
        let prev_morph = self.morph.value;
        let prev_drop = self.drop_slots();
        let prev_scroll = self.scroll_slot.value;
        let prev_pour = (self.pour_tall.value, self.pour_wide.value);
        let prev_caption = self.caption_fade;

        self.morph.step(dt, MORPH_STIFFNESS, MORPH_DAMPING);
        if self.phase == SwitcherPhase::Closing {
            self.pour_tall.step(dt, GATHER_STIFFNESS, GATHER_DAMPING);
            self.pour_wide.step(dt, GATHER_STIFFNESS, GATHER_DAMPING);
        } else {
            self.pour_tall.step(dt, POUR_TALL_STIFFNESS, POUR_TALL_DAMPING);
            // The width waits out its lag, then takes what is left of the step.
            let wide_dt = dt - self.wide_lag.max(0.0);
            self.wide_lag = (self.wide_lag - dt).max(0.0);
            if wide_dt > 0.0 {
                self.pour_wide.step(wide_dt, POUR_WIDE_STIFFNESS, POUR_WIDE_DAMPING);
            }
        }
        self.step_drop(dt);
        self.run_left = (self.run_left - dt).max(0.0);
        self.scroll_slot.step(dt, SCROLL_STIFFNESS, SCROLL_DAMPING);

        match self.phase {
            SwitcherPhase::Opening => {
                if self.morph.is_settled() && self.pour_settled() {
                    self.phase = SwitcherPhase::Active;
                    // Exactly its size at rest: no sub-pixel drift left in the shape.
                    self.morph = SwitcherSpring::settled(1.0);
                    self.pour_tall = SwitcherSpring::settled(1.0);
                    self.pour_wide = SwitcherSpring::settled(1.0);
                }
            }
            SwitcherPhase::Closing => {
                if self.morph.is_settled() && self.morph.value <= 0.003 {
                    self.hide_now();
                }
            }
            SwitcherPhase::Active | SwitcherPhase::Hidden => {}
        }
        self.step_caption(dt);

        prev_phase != self.phase
            || self.caption_fade != prev_caption
            || (self.morph.value - prev_morph).abs() > 1e-4
            || (self.pour_tall.value - prev_pour.0).abs() > 1e-4
            || (self.pour_wide.value - prev_pour.1).abs() > 1e-4
            || (self.drop_lead.value - prev_drop.0).abs() > 1e-4
            || (self.drop_tail.value - prev_drop.1).abs() > 1e-4
            || (self.scroll_slot.value - prev_scroll).abs() > 1e-4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 120.0;

    fn mk_win(id: u64, app: &str, focused: bool, minimized: bool) -> WindowInfo {
        WindowInfo {
            id: WindowId(id),
            title: format!("{app} Window {id}"),
            exe_path: format!(r"C:\Apps\{app}.exe"),
            app_id: app.to_string(),
            class_name: "AppClass".to_string(),
            pid: 1000 + id as u32,
            is_visible: true,
            is_minimized: minimized,
            is_focused: focused,
            is_tool_window: false,
            is_app_window: true,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        }
    }

    #[test]
    fn mru_order_promotes_focused_app_groups_windows_and_prunes_closed() {
        let mut mru = MruWindowOrder::new();
        let w1 = vec![
            mk_win(1, "alpha", true, false),
            mk_win(2, "beta", false, false),
            mk_win(3, "beta", false, true),
            mk_win(4, "gamma", false, true),
        ];
        let e1 = mru.sync_and_build(&w1, 999);
        assert_eq!(e1.len(), 3);
        assert_eq!(e1[0].app_id, "alpha");
        assert_eq!(e1[1].app_id, "beta");
        assert_eq!(e1[1].windows.len(), 2);
        assert!(!e1[1].is_minimized);
        assert_eq!(e1[2].app_id, "gamma");
        assert!(e1[2].is_minimized);

        // Focus shifts to gamma -> gamma jumps to index 0, alpha stays at index 1.
        let w2 = vec![
            mk_win(1, "alpha", false, false),
            mk_win(2, "beta", false, false),
            mk_win(4, "gamma", true, false),
        ];
        let e2 = mru.sync_and_build(&w2, 999);
        assert_eq!(
            e2.iter().map(|e| e.app_id.as_str()).collect::<Vec<_>>(),
            vec!["gamma", "alpha", "beta"]
        );

        // Beta closes -> pruned cleanly.
        let w3 = vec![
            mk_win(1, "alpha", false, false),
            mk_win(4, "gamma", true, false),
        ];
        let e3 = mru.sync_and_build(&w3, 999);
        assert_eq!(
            e3.iter().map(|e| e.app_id.as_str()).collect::<Vec<_>>(),
            vec!["gamma", "alpha"]
        );
    }

    /// `Alt+Tab` again before the chosen window is in front goes back to the app before, as it
    /// does once it is, and not to the same one again.
    #[test]
    fn an_app_just_chosen_is_the_current_one_before_its_window_arrives() {
        let ms = Duration::from_millis;
        let mut way = AppOnItsWay::default();
        assert_eq!(way.leading(Some("a"), ms(0)), None, "none was chosen");
        way.set_off("b", Some("a"), ms(1000));
        for front in [Some("a"), Some("b"), None] {
            assert_eq!(way.leading(front, ms(1010)), Some("b"), "{front:?} in front");
        }
        // Back to `a` at once: `b` may still come up on the way, and is not where the user is.
        way.set_off("a", Some("a"), ms(1100));
        for front in [Some("a"), Some("b"), None] {
            assert_eq!(way.leading(front, ms(1150)), Some("a"), "{front:?} in front");
        }
        // The user went to another app meanwhile.
        assert_eq!(way.leading(Some("c"), ms(1150)), None);
        // It never came.
        assert_eq!(way.leading(Some("b"), ms(1100) + ARRIVES_WITHIN), None);
        // What was passing then says nothing about a later choice.
        way.set_off("d", Some("c"), ms(9000));
        assert_eq!(way.leading(Some("b"), ms(9010)), None);
        assert_eq!(way.leading(Some("c"), ms(9010)), Some("d"));
    }

    #[test]
    fn switcher_cycles_wraps_handles_q_h_commit_cancel_and_settles_to_zero_idle() {
        let mut mru = MruWindowOrder::new();
        let entries = mru.sync_and_build(
            &[
                mk_win(1, "code", true, false),
                mk_win(2, "edge", false, false),
                mk_win(3, "finder", false, false),
            ],
            999,
        );

        let mut sw = WindowSwitcherState::new();
        assert!(!sw.is_animating());
        assert!(sw.open(entries.clone(), false));
        // Forward Alt+Tab selects the 2nd MRU app (index 1).
        assert_eq!(sw.selected_index(), 1);
        assert!(sw.is_animating());

        // Settle open morph -> 0% idle in Active state.
        for _ in 0..180 {
            sw.step(FRAME);
            if !sw.is_animating() {
                break;
            }
        }
        assert_eq!(sw.phase(), SwitcherPhase::Active);
        assert!(!sw.is_animating());

        // Tab forward wraps around; Shift+Tab wraps backward.
        sw.step_selection(1);
        assert_eq!(sw.selected_index(), 2);
        sw.step_selection(1);
        assert_eq!(sw.selected_index(), 0);
        sw.step_selection(-1);
        assert_eq!(sw.selected_index(), 2);

        // H marks selected app minimized while staying open.
        let hidden = sw.mark_selected_minimized().unwrap();
        assert!(hidden.is_minimized);
        assert!(sw.is_interactive());

        // Q removes selected app and clamps selection.
        let closed = sw.remove_selected().unwrap();
        assert_eq!(closed.app_id, entries[2].app_id);
        assert_eq!(sw.entries().len(), 2);
        assert_eq!(sw.selected_index(), 1);

        // Commit returns selected app and is gone at once (0% idle).
        let chosen = sw.commit().unwrap();
        assert_eq!(chosen.app_id, entries[1].app_id);
        assert_eq!(sw.phase(), SwitcherPhase::Hidden);
        assert!(!sw.is_animating());
        assert!(sw.entries().is_empty());

        // Reverse Alt+Shift+Tab selects last entry; Esc cancels without returning an app.
        assert!(sw.open(entries.clone(), true));
        assert_eq!(sw.selected_index(), 2);
        sw.step(FRAME);
        sw.cancel();
        assert_eq!(sw.phase(), SwitcherPhase::Closing);

        // Quick Alt+Tab committed before the first animation frame returns the chosen app and
        // settles immediately to Hidden (0% idle).
        let expected_second = entries[1].app_id.clone();
        let mut quick = WindowSwitcherState::new();
        assert!(quick.open(entries, false));
        let chosen = quick.commit().expect("quick commit returns previous app");
        assert_eq!(chosen.app_id, expected_second);
        assert_eq!(quick.phase(), SwitcherPhase::Hidden);
        assert!(!quick.is_animating());
    }

    /// `Alt` held and `Tab` pressed again and again, or held too: the drop is on the chosen app in
    /// each frame, round the end as well. It went after it instead, over some other app for more
    /// than half of a quick run and up to five of six apps away.
    #[test]
    fn in_a_run_of_tabs_the_drop_is_always_on_the_chosen_app() {
        for count in [2usize, 4, 6, 9, 14] {
            for frames_apart in [4, 7, 11, 14, 19, 26] {
                for delta in [1, -1] {
                    let windows: Vec<_> = (0..count)
                        .map(|i| mk_win(i as u64 + 1, &format!("app{i}"), i == 0, false))
                        .collect();
                    let mut sw = WindowSwitcherState::new();
                    assert!(sw.open(MruWindowOrder::new().sync_and_build(&windows, 999), delta < 0));
                    for tab in 0..3 * count {
                        for frame in 0..frames_apart {
                            sw.step(FRAME);
                            let (lead, tail) = sw.drop_slots();
                            let (middle, chosen) = ((lead + tail) * 0.5, sw.selected_index() as f32);
                            assert!(
                                (middle - chosen).abs() < if tab == 0 { 0.5 } else { 0.16 },
                                "{count} apps, {frames_apart} frames apart, tab {tab}, frame {frame}: \
                                 {middle} for {chosen}"
                            );
                            let shown = sw.scroll_slot()..=sw.scroll_slot() + 8.0;
                            assert!(shown.contains(&(chosen - 0.51)) || shown.contains(&(chosen + 0.51)));
                        }
                        sw.step_selection(delta);
                    }
                    while sw.is_animating() {
                        sw.step(FRAME);
                    }
                    assert_eq!(sw.drop_slots(), (sw.selected_index() as f32, sw.selected_index() as f32));
                    // By itself again, it travels as ever.
                    let from = sw.drop_slots().0;
                    sw.step_selection(delta);
                    sw.step(FRAME);
                    assert!((sw.drop_slots().0 - from).abs() < 0.5);
                }
            }
        }
    }

    /// The mouse going to and fro over the apps, at any speed: the drop is under it in each frame.
    #[test]
    fn the_drop_is_always_under_the_mouse() {
        let windows: Vec<_> =
            (0..6).map(|i| mk_win(i + 1, &format!("app{i}"), i == 0, false)).collect();
        for frames_an_app in [1.0_f32, 3.6, 6.0, 10.0, 24.0, 40.0] {
            let mut sw = WindowSwitcherState::new();
            assert!(sw.open(MruWindowOrder::new().sync_and_build(&windows, 999), false));
            for frame in 0..400 {
                let along = (frame as f32 / frames_an_app) % 10.0;
                let over = if along < 5.0 { along } else { 10.0 - along }.round() as usize;
                if over != sw.selected_index() {
                    sw.select_index(over);
                }
                sw.step(FRAME);
                let (lead, tail) = sw.drop_slots();
                let off = (lead + tail) * 0.5 - over as f32;
                assert!(off.abs() < 0.16 || frame < 40, "{frames_an_app}, frame {frame}: {off} off");
            }
        }
    }

    #[test]
    fn round_the_end_the_drop_sweeps_over_every_app_in_one_piece() {
        let mut mru = MruWindowOrder::new();
        for count in [3usize, 6, 9] {
            let windows: Vec<_> = (0..count)
                .map(|i| mk_win(i as u64 + 1, &format!("app{i}"), i == 0, false))
                .collect();
            let entries = mru.sync_and_build(&windows, 999);
            let last = (count - 1) as f32;
            let mut sw = WindowSwitcherState::new();
            assert!(sw.open(entries, true));
            while sw.is_animating() {
                sw.step(FRAME);
            }
            // From the last app on to the first, then from it back to the last.
            for (delta, from, to) in [(1, last, 0.0), (-1, 0.0, last)] {
                let way = (to - from).signum();
                sw.step_selection(delta);
                let (mut before, mut frames, mut fastest) = (from, 0, 0.0f32);
                let mut there = None;
                while !sw.drop_settled() {
                    sw.step(FRAME);
                    let (lead, tail) = sw.drop_slots();
                    // Its front goes on to the end without a stop, its back never far behind.
                    let moved = (lead - before) * way;
                    assert!(moved > -0.02, "{count} apps, frame {frames}: back {moved}");
                    assert!((lead - tail).abs() <= DROP_DRAW + 1e-4);
                    let past = (lead - to) * way;
                    assert!(past.max((tail - to) * way) < 0.06, "{past} past the end");
                    fastest = fastest.max(moved);
                    before = lead;
                    frames += 1;
                    if there.is_none() && (lead - to).abs() < 0.1 {
                        there = Some(frames);
                    }
                }
                assert_eq!(sw.drop_slots(), (to, to));
                // Over every icon, not skipping any, and quickly all the same.
                assert!(fastest < 0.5, "{count} apps: {fastest} of an app in a frame");
                assert!(there.unwrap() < 36 && frames < 72, "{count} apps: {there:?}, {frames}");
                while sw.is_animating() {
                    sw.step(FRAME);
                }
                assert!(!sw.step(FRAME), "a frame after it has settled");
            }
        }
    }

    /// When (in frames) the drop's front, its back and all of the switcher are where they go, after
    /// `to` was chosen. `steps` chooses the app for each frame, until it returns `to`.
    fn arrival(
        sw: &mut WindowSwitcherState,
        dt: f32,
        to: usize,
        mut steps: impl FnMut(&mut WindowSwitcherState, u32),
    ) -> (u32, u32, u32) {
        let (mut frame, mut chosen) = (0, None);
        let (mut front, mut back) = (None, None);
        loop {
            steps(sw, frame);
            if sw.selected_index() == to {
                chosen.get_or_insert(frame);
            }
            sw.step(dt);
            frame += 1;
            assert!(frame < 1000, "the drop never settles");
            let Some(chosen) = chosen else { continue };
            let (lead, tail) = sw.drop_slots();
            if (lead - to as f32).abs() < 0.1 {
                front.get_or_insert(frame - chosen);
            }
            if (tail - to as f32).abs() < 0.1 {
                back.get_or_insert(frame - chosen);
            }
            if !sw.is_animating() {
                assert_eq!(sw.drop_slots(), (to as f32, to as f32));
                assert!(!sw.step(dt), "a frame after it has settled");
                return (front.unwrap(), back.unwrap(), frame - chosen);
            }
        }
    }

    #[test]
    fn the_drop_is_where_the_mouse_is_as_soon_as_where_tab_goes() {
        let mut mru = MruWindowOrder::new();
        let windows: Vec<_> = (0..9)
            .map(|i| mk_win(i + 1, &format!("app{i}"), i == 0, false))
            .collect();
        let entries = mru.sync_and_build(&windows, 999);
        // At rest under the first app.
        let opened = |dt: f32| {
            let mut sw = WindowSwitcherState::new();
            assert!(sw.open(entries.clone(), false));
            sw.step_selection(-1);
            while sw.is_animating() {
                sw.step(dt);
            }
            sw
        };
        for hz in [60.0_f32, 120.0, 144.0] {
            let dt = hz.recip();
            // Tab, to the next app.
            let tab = arrival(&mut opened(dt), dt, 1, |sw, frame| {
                if frame == 0 {
                    sw.step_selection(1);
                }
            });
            // The same step by mouse, then across more apps, from slowly to in one go.
            for to in [1usize, 2, 3, 5, 8] {
                for ms_an_app in [100.0_f32, 25.0, 12.0, 6.0, 1.0] {
                    let mouse = arrival(&mut opened(dt), dt, to, |sw, frame| {
                        let at = frame as f32 * dt * 1000.0 / ms_an_app + 0.5;
                        let over = (at as usize).min(to);
                        if over != sw.selected_index() {
                            sw.select_index(over);
                        }
                    });
                    let case = format!("{hz} Hz, {to} apps at {ms_an_app} ms: {mouse:?}, Tab {tab:?}");
                    assert!(mouse.0 <= tab.0 + 1, "its front is late: {case}");
                    assert!(mouse.1 <= tab.1 + 1, "its back is late: {case}");
                    assert!(mouse.2 <= tab.2 + 1, "it rests late: {case}");
                }
            }
        }
    }

    #[test]
    fn the_name_fades_out_before_the_next_one_fades_in_and_rests_without_frames() {
        let mut mru = MruWindowOrder::new();
        let entries = mru.sync_and_build(
            &[
                mk_win(1, "alpha", true, false),
                mk_win(2, "beta", false, false),
                mk_win(3, "gamma", false, false),
            ],
            999,
        );
        let name = |i: usize| entries[i].display_name.clone();
        let settle = |sw: &mut WindowSwitcherState| {
            let mut frames = 0;
            while sw.is_animating() {
                sw.step(FRAME);
                frames += 1;
                assert!(frames < 240, "the name never settles");
            }
            assert!(!sw.step(FRAME), "a frame after it has settled");
        };
        let mut sw = WindowSwitcherState::new();
        assert!(sw.open(entries.clone(), false));
        // Not there while the glass is still on its way up through its place.
        while sw.pour().1 < 0.8 {
            sw.step(FRAME);
            assert_eq!(sw.caption().1, 0.0);
        }
        settle(&mut sw);
        assert_eq!(sw.caption(), (name(1).as_str(), 1.0));

        // The old name goes all the way out before the new one is there.
        sw.step_selection(1);
        let (mut last, mut gone) = (1.0, false);
        while !gone {
            sw.step(FRAME);
            let (shown, alpha) = sw.caption();
            gone = alpha == 0.0;
            assert!(alpha < last && (gone || shown == name(1)), "{shown} at {alpha}");
            last = alpha;
        }
        settle(&mut sw);
        assert_eq!(sw.caption(), (name(2).as_str(), 1.0));

        // Passed over quickly, a name is skipped: the one chosen last comes in. Back to the name
        // still there, it only comes back.
        sw.step_selection(1);
        sw.step(FRAME);
        sw.step_selection(1);
        settle(&mut sw);
        assert_eq!(sw.caption().0, name(1));
        sw.step_selection(1);
        sw.step(FRAME);
        sw.step_selection(-1);
        while sw.is_animating() {
            sw.step(FRAME);
            assert_eq!(sw.caption().0, name(1));
            assert!(sw.caption().1 > 0.5);
        }

        // Cancelled, it is out before the glass is; committed, it is gone at once.
        sw.cancel();
        while sw.phase() == SwitcherPhase::Closing {
            sw.step(FRAME);
        }
        assert_eq!(sw.caption().1, 0.0);
        assert!(sw.open(entries, false));
        settle(&mut sw);
        assert!(sw.commit().is_some());
        assert_eq!(sw.caption().1, 0.0);
        assert!(!sw.is_animating());
    }

    #[test]
    fn the_glass_pours_out_tall_before_wide_past_its_size_and_rests_exactly() {
        let mut mru = MruWindowOrder::new();
        let entries = mru.sync_and_build(
            &[mk_win(1, "code", true, false), mk_win(2, "edge", false, false)],
            999,
        );
        let mut sw = WindowSwitcherState::new();
        assert_eq!(sw.pour(), (0.0, 0.0));
        assert!(sw.open(entries.clone(), false));

        let (mut peak_tall, mut peak_wide) = (0.0f32, 0.0f32);
        let mut frames = 0;
        while sw.is_animating() {
            sw.step(FRAME);
            let (tall, wide) = sw.pour();
            // The height leads until both have arrived.
            assert!(tall >= wide - 0.02 || wide > 0.9, "frame {frames}: {tall} {wide}");
            peak_tall = peak_tall.max(tall);
            peak_wide = peak_wide.max(wide);
            frames += 1;
            assert!(frames < 240, "the pour never settles");
        }
        // A little past its size and back, the width more than the height; never far.
        assert!(peak_tall > 1.01 && peak_tall < 1.08, "{peak_tall}");
        assert!(peak_wide > 1.03 && peak_wide < 1.10, "{peak_wide}");
        assert!(peak_wide > peak_tall);
        // At rest: exactly its size, in well under a second, and nothing asks for frames.
        assert_eq!(sw.phase(), SwitcherPhase::Active);
        assert_eq!(sw.pour(), (1.0, 1.0));
        assert!(frames < 120, "{frames} frames");
        assert!(!sw.step(FRAME));

        // Cancelled, it gathers back without passing the droplet, and is gone.
        sw.cancel();
        let mut last = sw.pour();
        frames = 0;
        while sw.is_visible() {
            sw.step(FRAME);
            let now = sw.pour();
            assert!(now.0 <= last.0 + 1e-4 && now.1 <= last.1 + 1e-4);
            last = now;
            frames += 1;
            assert!(frames < 120);
        }
        assert_eq!(sw.pour(), (0.0, 0.0));
        assert!(!sw.is_animating());
    }

    #[test]
    fn the_selection_flows_as_a_drop_front_first_and_gathers_up_exactly_where_it_lands() {
        let mut mru = MruWindowOrder::new();
        let windows: Vec<WindowInfo> = ["a", "b", "c", "d", "e"]
            .iter()
            .enumerate()
            .map(|(i, app)| mk_win(i as u64 + 1, app, i == 0, false))
            .collect();
        let mut sw = WindowSwitcherState::new();
        assert!(sw.open(mru.sync_and_build(&windows, 999), false));
        while sw.is_animating() {
            sw.step(FRAME);
        }
        assert_eq!(sw.drop_slots(), (1.0, 1.0));

        sw.step_selection(1);
        let (mut longest, mut past) = (0.0f32, 0.0f32);
        let mut frames = 0;
        while sw.is_animating() {
            sw.step(FRAME);
            let (lead, tail) = sw.drop_slots();
            // The front never falls behind the back on its way.
            if lead < 2.0 {
                assert!(lead >= tail - 1e-4, "frame {frames}: {lead} {tail}");
            }
            longest = longest.max(lead - tail);
            past = past.max(lead - 2.0);
            frames += 1;
            assert!(frames < 240, "the drop never settles");
        }
        assert!((0.15..0.6).contains(&longest), "drawn out {longest} slots");
        assert!((0.005..0.06).contains(&past), "past its place by {past}");
        assert_eq!(sw.drop_slots(), (2.0, 2.0));
        assert!(!sw.step(FRAME), "no frames once it has landed");

        // Wrapping round from the last app to the first, it flows all the way back.
        sw.step_selection(2);
        sw.step_selection(1);
        assert_eq!(sw.selected_index(), 0);
        while sw.is_animating() {
            sw.step(FRAME);
        }
        assert_eq!(sw.drop_slots(), (0.0, 0.0));
    }

    #[test]
    fn switcher_selects_minimized_main_window_instead_of_topmost_pip_overlay() {
        let mut mru = MruWindowOrder::new();

        // VS Code is focused, Chrome has a visible topmost PiP + a minimized main window.
        let code = mk_win(1, "code", true, false);
        let mut chrome_pip = mk_win(10, "chrome", false, false);
        chrome_pip.title = "Picture in picture".into();
        chrome_pip.is_topmost = true;
        let chrome_main = mk_win(11, "chrome", false, true);

        let entries = mru.sync_and_build(&[chrome_pip.clone(), code.clone(), chrome_main.clone()], 999);
        assert_eq!(entries[0].app_id, "code");
        assert_eq!(entries[1].app_id, "chrome");
        assert_eq!(entries[1].primary_window, WindowId(11));
        assert!(entries[1].is_minimized);
        assert!(!entries[1].is_focused);
        assert_eq!(entries[1].windows, vec![WindowId(11), WindowId(10)]);

        // Focusing the PiP window does not promote Chrome over VS Code or mark it as open.
        let mut code_unfocused = code;
        code_unfocused.is_focused = false;
        let mut pip_focused = chrome_pip;
        pip_focused.is_focused = true;

        let after_pip_click = mru.sync_and_build(&[pip_focused, code_unfocused, chrome_main], 999);
        assert_eq!(after_pip_click[0].app_id, "code");
        assert_eq!(after_pip_click[1].app_id, "chrome");
        assert_eq!(after_pip_click[1].primary_window, WindowId(11));
        assert!(after_pip_click[1].is_minimized);
        assert!(!after_pip_click[1].is_focused);

        // Alt+Tab selects Chrome (index 1) and commits its minimized main window (11).
        let mut sw = WindowSwitcherState::new();
        assert!(sw.open(after_pip_click, false));
        let chosen = sw.commit().expect("selects Chrome");
        assert_eq!(chosen.app_id, "chrome");
        assert_eq!(chosen.primary_window, WindowId(11));
    }
}
