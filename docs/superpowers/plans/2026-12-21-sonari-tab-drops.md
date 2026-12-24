# Sonari tab Drops Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A third tab layout, Drops: a glass island of round drops with stacks by site,
Dock-style magnification, a hover card with page pictures, and drag to reorder or stack.

**Architecture:**
- The grouping into drops is pure logic in `shell-core` (`sonari/drops.rs`).
- `layout.rs` places the island and the drops in the existing tab row.
- A new `drops_view.rs` draws them and the hover card.
- `input.rs` and `mod.rs` wire hover, the lens spring, dragging, the card, and session marks.

**Tech Stack:** Rust; the CPU canvas (`mako_ui::canvas`); `tidal_glass::math::Spring1D`; and
`comp_backdrop::TopLayer` for the card.

**Spec:** `docs/superpowers/specs/2026-12-21-sonari-tab-drops-design.md`

## Global Constraints

- **Text:** all shown text comes from `shell-core/src/i18n` (`en_us.rs`, `pt_br.rs`, `mod.rs`), and
  `no_loose_text` passes.
- **Idle cost:** 0% GPU at idle. The lens and the card stop asking for frames once settled.
- **Formatting:** never `cargo fmt --all`.
- **Checks:** `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` stays clean.
- **No commits** unless the user asks.
- **Sizes (DIP):**
  - strip 40; island 32 tall; island padding 4;
  - drop 24 (crowded 18), gap 6 (crowded 3);
  - pill 220 (crowded 140);
  - magnification ×1.32, radius 3 slots;
  - card dwell 450 ms.

## Review Focus

1. **Closing the front tab of a stack.** The next tab comes forward, and the stack shrinks to a
   plain drop at one tab. Test: `closing_in_a_stack_regroups`.
2. **A tab navigating to another site** leaves its `Auto` stack for the new site's stack. Test:
   `a_tab_that_moves_site_moves_stack`.
3. **The card open while tabs close or move.** The card checks its tab still exists and closes
   if not, with no stale index. Test: `card_tab_gone_closes_card` (pure `Card::still_there`).
4. **A narrow window with many tabs.** It shows "+N", the front drop always shows, and no rect
   is negative or outside the strip. Test: `crowded_drops_overflow_keeps_front`.
5. **A drag cancelled by losing the pointer** (CaptureLost) leaves order and stacks unchanged.
   The existing `drag = None` on CaptureLost covers it; the drop is applied only on release.
   Test: `drop_target_only_applies_on_release` (pure target computation).

---

### Task 1: Model

**Files:** `shell/shell-core/src/sonari/drops.rs` (new), `sonari/mod.rs`, `sonari/settings.rs`,
`sonari.rs` (module), i18n.

**Produces:**
- `StackMark { Auto, Alone, With(u64) }`: serde, default `Auto`. `Tab.stack: StackMark`.
- `pub struct Drop { pub tabs: Vec<usize>, pub pinned: bool }`
- `pub fn drops(tabs: &[Tab]) -> Vec<Drop>`
  - Pinned tabs and own pages are alone.
  - `Auto` stacks by `site_key`, `Alone` is alone, `With(n)` stacks by `n`.
  - Drops are in the order of their first tab.
- `pub fn drop_of(drops: &[Drop], tab: usize) -> Option<usize>`
- `Tabs::stack_onto(&mut self, moving: &[u64], target: &[u64])`
  - Every tab of both becomes `With(k)`: `k` is the target's existing manual number, else its
    first tab's id.
  - The moving tabs are placed right after the target's last tab.
- `Tabs::take_out(&mut self, id: u64)` sets `Alone`.
- `TabLayout::Drops` is the default. Old settings move to Drops once: `drops_offered`, with a
  field-level `#[serde(default)]` = false; `SonariSettings::default()` sets it true. Applied in
  `SonariPreferences::from_json`.
- `SonariPreferences.session_stacks: Vec<StackMark>` (`serde(default)`), aligned with `session`.
- i18n:
  - `layout_drops` ("Gotas" / "Drops");
  - `tab_asleep` ("Dormindo · economizando memória" / "Asleep · saving memory");
  - `menu_unstack` ("Tirar da Pilha" / "Remove from Stack").

**Tests (shell-core):**
- `same_site_tabs_share_a_drop_at_the_first_ones_place`
- `pinned_and_own_pages_never_stack`
- `alone_stays_apart_and_with_joins_any_site`
- `a_tab_that_moves_site_moves_stack`
- `closing_in_a_stack_regroups`
- `stack_onto_numbers_and_gathers`
- `old_settings_move_to_drops_once_and_a_later_choice_stays`
- `session_stacks_round_trip_and_old_files_load`

### Task 2: Geometry

**Files:** `shell/platform-windows/src/sonari/layout.rs`.

**Produces:**
- `LayoutInput.drops: &'a [Drop]`
- `Layout.island: Option<RectF>`
- `Layout.drops: Vec<DropRect { rect, tab, count, pill, pinned }>`
- `Layout.more: Option<(RectF, usize)>`
- `Hit::MoreTabs`
- `Layout::drop_target(&self, x, dragged: usize) -> Option<DropTarget>`, where
  `DropTarget { Onto(usize), Before(usize) }`. Onto applies when x is in the middle half of
  another drop.

**Rules:**
- `layout.tabs` keeps one rect per tab: a stack's tabs share their drop's rect.
- `tab_close` and `tab_audio` exist only on the pill.
- `hit_test` gives `Hit::Tab(drop.tab)`. For the pill, `drop.tab` is the active tab.
- The strip is open from 2 tabs.

**Tests:**
- `drops_island_is_centred_and_fits`
- `crowded_drops_overflow_keeps_front`
- `drop_target_only_applies_on_release`
- `pill_has_close_and_drops_do_not`

### Task 3: Drawing

**Files:** `shell/platform-windows/src/sonari/drops_view.rs` (new) and `scene.rs`, which calls
it in Drops mode.

**Produces:** `Scene::draw_drops`.
- The island's glass is cached by key (rect, colours, glass, theme) while the lens is still.
- The pill shows face, favicon, title, ×, audio and the count badge.
- Drops show a circle, the favicon, the count badge and an audio mark. A sleeping tab's icon is
  drawn at 0.4 alpha.
- Also: the pinned divider, "+N", the drag ghost and the Onto ring.

**View additions:**
- `asleep: &HashSet<u64>`
- `drops: &[Drop]`
- `lens: Option<(f32, f32)>`
- `drop_drag: Option<(usize, f32, Option<DropTarget>)>`

**Check:** extend `sonari_chrome_bench` / a snapshot. Look at it in light, dark and private, at
1x and 2x.

### Task 4: Lens and dragging

**Files:** `mod.rs`, `input.rs`, `menus.rs`.

**Produces:**
- `lens: Spring1D` and `lens_x: f32`, stepped in the animation tick. `needs_animation` stays true
  while the lens is not settled.
- Magnification uses `shell_ui::dock_layout` cos²: drops push apart symmetrically, and the
  island widens while the lens is up.
- On release: a click selects. On a stack, it selects its last seen tab (`last_front`).
- A drag applies `Onto` (`Tabs::stack_onto`) or `Before` (the whole drop moves).
- `Action::Unstack(id)` appears in `tab_menu` when the tab's drop has more than one tab.
- "+N" opens the overview.
- Session marks are saved and restored.

**Tests:** `lens_settles_and_stops_frames` (pure lens stepping helper).

### Task 5: Hover card

**Files:** `drops_view.rs` (card geometry and drawing), `mod.rs`, `input.rs`.

**Produces:**
- `Card { tab: u64, since: Instant, open: bool }` and `Card::still_there(&Tabs) -> bool`.
- Its own `TopLayer` with glass.
- **Opening:** it opens after 450 ms on a drop, and moves at once to another drop while open.
  It closes on leaving both the island and the card.
- **One tab:** the page picture (`previews`), title, host and the sleep line.
- **A stack:** one row per tab (picture, title, host).
  - A click on a row selects that tab.
  - Pressing a row and releasing outside the card takes that tab out of the stack.
- **Page pictures:** the tab leaving the front gets `web.capture`.

**Tests:** `card_tab_gone_closes_card`.

### Task 6: Verify

- Clippy as CI runs it; all tests.
- Live on the second monitor: the island, hover, the card, a stack, dragging, and sleeping tabs.
- Idle CPU with `idle.ps1`.
- Light release build to `dist`.
