//! Pure-Rust MRU window order tracker and Liquid Glass `Alt+Tab` Window Switcher state machine.
//!
//! Tracks Most Recently Used application order from live window snapshots, groups eligible
//! windows per application (matching the Dock's `should_show_in_dock` policy), and drives viscous
//! Liquid Glass open/close morphing, gliding selection lens, horizontal scrolling, and `Q`/`H`
//! actions with guaranteed `0.00%` idle animation cost once settled.

use std::collections::HashMap;

use crate::policy::should_show_in_dock;
use crate::window::{WindowId, WindowInfo, display_name_from_exe, normalize_app_id};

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
        let mut focused_app: Option<String> = None;

        for win in windows {
            if !should_show_in_dock(win, shell_pid) {
                continue;
            }
            let key = if !win.app_id.trim().is_empty() {
                win.app_id.to_ascii_lowercase()
            } else {
                normalize_app_id(&win.exe_path, &win.title)
            };
            if win.is_focused {
                focused_app = Some(key.clone());
            }
            grouped.entry(key).or_default().push(win);
        }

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
                let all_min = wins.iter().all(|w| w.is_minimized);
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
            let first = wins[0];
            let primary = wins
                .iter()
                .find(|w| w.is_focused)
                .or_else(|| wins.iter().find(|w| !w.is_minimized))
                .copied()
                .unwrap_or(first);
            let is_focused = wins.iter().any(|w| w.is_focused);
            let is_minimized = wins.iter().all(|w| w.is_minimized);
            let window_ids = wins.iter().map(|w| w.id).collect();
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

const MORPH_STIFFNESS: f32 = 460.0;
const MORPH_DAMPING: f32 = 37.0;

const LENS_STIFFNESS: f32 = 560.0;
const LENS_DAMPING: f32 = 38.0;

const SCROLL_STIFFNESS: f32 = 420.0;
const SCROLL_DAMPING: f32 = 36.0;

/// Pure UI/motion state machine for the floating Liquid Glass `Alt+Tab` Window Switcher.
#[derive(Debug, Clone)]
pub struct WindowSwitcherState {
    phase: SwitcherPhase,
    entries: Vec<SwitcherAppEntry>,
    selected: usize,
    hovered: Option<usize>,
    morph: SwitcherSpring,
    /// Smoothly tracks the selected slot index in slot-index units (`0.0..entries.len()-1`).
    lens_slot: SwitcherSpring,
    /// Smooth horizontal scroll offset in slot-index units when apps overflow the visible strip.
    scroll_slot: SwitcherSpring,
    /// Number of visible slots in the horizontal strip (set by layout for scroll clamping).
    visible_slots: usize,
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
            hovered: None,
            morph: SwitcherSpring::settled(0.0),
            lens_slot: SwitcherSpring::settled(0.0),
            scroll_slot: SwitcherSpring::settled(0.0),
            visible_slots: 9,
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

    pub const fn hovered_index(&self) -> Option<usize> {
        self.hovered
    }

    pub fn morph_progress(&self) -> f32 {
        self.morph.value.clamp(0.0, 1.05)
    }

    pub fn opacity(&self) -> f32 {
        let t = self.morph.value.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Current smoothly interpolated lens position in slot-index units.
    pub fn lens_slot(&self) -> f32 {
        self.lens_slot.value
    }

    /// Current lens velocity in slots/sec (drives subtle volume-conserving liquid stretch).
    pub fn lens_velocity(&self) -> f32 {
        self.lens_slot.velocity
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
        self.hovered = None;
        self.lens_slot.snap(initial as f32);
        self.scroll_slot.snap(0.0);
        self.update_scroll_target();
        self.scroll_slot.snap(self.scroll_slot.target);

        let was_hidden = self.phase == SwitcherPhase::Hidden;
        self.phase = SwitcherPhase::Opening;
        if was_hidden {
            self.morph = SwitcherSpring::settled(0.0);
        }
        self.morph.set_target(1.0);
        true
    }

    /// Advances selection cyclically by `delta` (`+1` for Tab/Right, `-1` for Shift+Tab/Left).
    pub fn step_selection(&mut self, delta: i32) {
        if !self.is_interactive() || self.entries.is_empty() {
            return;
        }
        let len = self.entries.len() as i32;
        let next = (self.selected as i32 + delta).rem_euclid(len) as usize;
        self.selected = next;
        self.lens_slot.set_target(next as f32);
        self.update_scroll_target();
    }

    /// Moves selection directly to `idx` (e.g. via pointer hover or click).
    pub fn select_index(&mut self, idx: usize) {
        if !self.is_interactive() || idx >= self.entries.len() {
            return;
        }
        self.selected = idx;
        self.lens_slot.set_target(idx as f32);
        self.update_scroll_target();
    }

    pub fn set_hover(&mut self, idx: Option<usize>) {
        self.hovered = idx.filter(|&i| i < self.entries.len());
    }

    /// Removes the currently selected app (after pressing `Q` to quit/close it) while keeping the
    /// switcher open so the user can keep stepping or pressing `Q` on additional apps.
    pub fn remove_selected(&mut self) -> Option<SwitcherAppEntry> {
        if !self.is_interactive() || self.selected >= self.entries.len() {
            return None;
        }
        let removed = self.entries.remove(self.selected);
        self.hovered = None;
        if self.entries.is_empty() {
            self.phase = SwitcherPhase::Closing;
            self.morph.set_target(0.0);
        } else {
            self.selected = self.selected.min(self.entries.len() - 1);
            self.lens_slot.set_target(self.selected as f32);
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

    /// Commits the current selection (when `Alt` is released or an icon is clicked) and begins the
    /// smooth closing morph (or settles immediately to `Hidden` if committed before the first frame).
    pub fn commit(&mut self) -> Option<SwitcherAppEntry> {
        if !self.is_interactive() {
            return None;
        }
        let chosen = self.entries.get(self.selected).cloned();
        self.hovered = None;
        if self.morph.value <= 0.003 && self.morph.velocity.abs() < 0.02 {
            self.phase = SwitcherPhase::Hidden;
            self.morph = SwitcherSpring::settled(0.0);
            self.entries.clear();
        } else {
            self.phase = SwitcherPhase::Closing;
            self.morph.set_target(0.0);
        }
        chosen
    }

    /// Cancels the switcher (`Esc` or right-click) without changing focus.
    pub fn cancel(&mut self) {
        if self.is_interactive() {
            self.hovered = None;
            if self.morph.value <= 0.003 && self.morph.velocity.abs() < 0.02 {
                self.phase = SwitcherPhase::Hidden;
                self.morph = SwitcherSpring::settled(0.0);
                self.entries.clear();
            } else {
                self.phase = SwitcherPhase::Closing;
                self.morph.set_target(0.0);
            }
        }
    }

    /// Immediately hides and zeroes all springs.
    pub fn reset_hidden(&mut self) {
        self.phase = SwitcherPhase::Hidden;
        self.entries.clear();
        self.selected = 0;
        self.hovered = None;
        self.morph = SwitcherSpring::settled(0.0);
        self.lens_slot = SwitcherSpring::settled(0.0);
        self.scroll_slot = SwitcherSpring::settled(0.0);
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
                    || !self.lens_slot.is_settled()
                    || !self.scroll_slot.is_settled()
            }
            SwitcherPhase::Active => {
                !self.lens_slot.is_settled() || !self.scroll_slot.is_settled()
            }
        }
    }

    /// Advances all springs by `dt` seconds. Returns `true` if a frame should be presented.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.phase == SwitcherPhase::Hidden || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let prev_phase = self.phase;
        let prev_morph = self.morph.value;
        let prev_lens = self.lens_slot.value;
        let prev_scroll = self.scroll_slot.value;

        self.morph.step(dt, MORPH_STIFFNESS, MORPH_DAMPING);
        self.lens_slot.step(dt, LENS_STIFFNESS, LENS_DAMPING);
        self.scroll_slot.step(dt, SCROLL_STIFFNESS, SCROLL_DAMPING);

        match self.phase {
            SwitcherPhase::Opening => {
                if self.morph.is_settled() {
                    self.phase = SwitcherPhase::Active;
                }
            }
            SwitcherPhase::Closing => {
                if self.morph.is_settled() && self.morph.value <= 0.003 {
                    self.phase = SwitcherPhase::Hidden;
                    self.morph = SwitcherSpring::settled(0.0);
                    self.entries.clear();
                }
            }
            SwitcherPhase::Active | SwitcherPhase::Hidden => {}
        }

        prev_phase != self.phase
            || (self.morph.value - prev_morph).abs() > 1e-4
            || (self.lens_slot.value - prev_lens).abs() > 1e-4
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

        // Commit returns selected app and morphs cleanly back to Hidden (0% idle).
        let chosen = sw.commit().unwrap();
        assert_eq!(chosen.app_id, entries[1].app_id);
        assert_eq!(sw.phase(), SwitcherPhase::Closing);
        for _ in 0..180 {
            sw.step(FRAME);
            if sw.phase() == SwitcherPhase::Hidden {
                break;
            }
        }
        assert_eq!(sw.phase(), SwitcherPhase::Hidden);
        assert!(!sw.is_animating());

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
}
