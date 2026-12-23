---
name: complete-system
description: >-
  Makes every change to a Mako system complete, not just its happy path. Activate whenever
  adding or changing a screen, pane, page, control, window, menu, Dock behaviour, setting or
  animation (Settings, Finder, Dock, menus, win_anim). It is a checklist of navigation, every
  control state, keyboard, pointer, persistence, live apply, both themes, DPI, motion, idle
  cost and tests, walked before the work is called done.
---

# Complete System

A feature is done when **everything the system around it already promises still works and
reaches the new part too**. A new pane has to sit in the sidebar and in Back/Forward history.
A new switch needs hover, pressed, focus, disabled, keyboard and animation. A new setting has
to persist, apply live and survive an old config file.

Use this skill before writing code, to list the work, and again before reporting, to check it.

## 1. Inventory first

Before editing, list what the system already has, and therefore what the change must join:

- **Surfaces:** every window, pane, page and popup the change touches, and how each is opened
  and closed.
- **Controls:** every control kind on them (buttons, switches, sliders, segmented controls,
  swatches, tiles, sidebar rows, toolbar items, marbles) and the states each one draws.
- **Inputs:** mouse, side buttons, wheel, keyboard, focus traversal and drag.
- **Data paths:** where a value is read, where it is saved, and who else reacts to it.
  - Settings → `FinderMessage::AppearancePreview` → Dock.
  - The `dock.json` fallback.

Read the code that does each of these: never assume a part is missing or present.

## 2. Checklist

Walk every line. For each item, implement it or state plainly why it does not apply.

### Navigation
- [ ] Reachable from where users expect it: sidebar row, menu, Dock, shortcut.
- [ ] **Back / Forward history.**
  - The toolbar `< >` pill works.
  - Each button is disabled when there is nowhere to go.
  - The visited page is restored where it was scrolled.
  - Picking a new page clears the Forward history.
- [ ] Other ways back: mouse side buttons (XBUTTON1/2), Alt+Left/Right, Ctrl+[ / Ctrl+], and the
      browser Back/Forward keys.
- [ ] Switching page resets hover, pressed, focus, drags and in-flight motion.
- [ ] The title, the active sidebar row and the window state follow the page.

### Every control state
- [ ] Rest, **hover**, **pressed**, selected/on, **keyboard focus** ring, **disabled** and
      **dependent-dimmed** (for example Top-to-bottom scale while animations are off).
- [ ] Hover is visible on **both light and dark** surfaces. Never hover to a colour equal to
      the card (`control_hover == card` made the switch vanish on white).
- [ ] Disabled and unavailable options are drawn dimmed, never interactive, and say why
      ("Not available in Mako yet").
- [ ] Every control in the pane is in the hit list and the Tab order (`Layout::controls`).

### Keyboard
- [ ] Tab / Shift+Tab move focus and scroll it into view.
- [ ] Enter / Space activate.
- [ ] Arrow keys step sliders and segments.
- [ ] Page Up/Down scroll.
- [ ] Navigation shortcuts work (see above).
- [ ] Escape closes popups.
- [ ] System keys keep their defaults (Alt+F4, Alt+Space).

### Pointer
- [ ] Press-and-release on the same control activates. Releasing elsewhere cancels.
- [ ] Drags capture the pointer, then survive leaving the window, `CaptureLost` and focus loss.
- [ ] Wheel scrolls only the area under the pointer, and not mid-drag.
- [ ] Drag areas (title bar) exclude interactive items.

### Motion (Mako's Liquid Glass feel)
- [ ] State changes animate with springs: no jumps between states. Keyboard changes animate
      too, not only clicks.
- [ ] Liquid elements follow `tidal-glass-liquid-ui`: a knob swells into a lens, stretches with
      speed and settles solid.
- [ ] Animation stops when settled: **0% GPU at idle**, no frame requested after settling, and
      a test proves it.

### Appearance and DPI
- [ ] Light, Dark and Auto (OS theme change while open).
- [ ] Accent colour and wallpaper-adaptive surfaces.
- [ ] 100%, 150% and 200% scale: geometry in DIPs, snapped to pixels.
- [ ] Text is legible: body 13 pt, secondary 11 pt, section titles 13 pt semibold.
      Rows are tall enough for their text.
- [ ] Sliders say what their ends mean (captions under the track), not just the current value.

### Data
- [ ] Persisted, with `#[serde(default)]` so old config files load. A round-trip test covers it.
- [ ] Applied **live** to whatever consumes it (the Dock over IPC) with **no flicker, jump,
      relayout or icon reload**.
  - Size windows and caches for the full range up front.
  - Change only what the setting changes.
- [ ] Values clamped and sanitised at the boundary (`DockPreferences::sanitize`).
- [ ] External changes (another process, the Dock) update the UI.

### Standing constraints
- [ ] Do not regress `dwm_capture`.
- [ ] The Dock and menus stay `WDA_NONE`.
- [ ] No DWM or app injection.
- [ ] Tests are not intrusive (no real windows or focus stealing in unit tests).

### Tests and evidence
- [ ] Unit tests for the logic: history, state machines, mapping and persistence.
- [ ] Snapshot every new state, in **light and dark** and at **2x**, and look at it.
  - Run: `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows settings_snapshot -- --ignored`
  - Include hover, pressed or in-motion frames, not only rest.
- [ ] `scripts/check.ps1` passes: the tests of what changed, and Clippy. Not the whole suite (see
  *Checks* in `AGENTS.md`). Never run `cargo fmt --all`.

## 3. Before reporting

Re-read the user's request and this checklist side by side. List anything not done or not
verified (for example "not tested on a real 150% display") in the report. Do not drop it
silently.
