---
name: tidal-glass-liquid-ui
description: >-
  Guides the design, physics, optics, and 120 Hz implementation of real Liquid Glass UI
  elements in Mako (Dock, context menus, popups, HUDs, panels). Activate whenever creating,
  modifying, or polishing any TidalGlass surface, liquid morph animation, hover lens, anchor
  positioning, or adaptive text contrast in the Mako workspace.
---

# Tidal Glass Liquid UI Craft Skill

Use this skill whenever editing Mako's visual surfaces (`crates/tidal-glass`, `shell/shell-render`,
`shell/shell-ui`, or `shell/platform-windows/src/glass_menu.rs`).

## Core Visual & Physics Principles

### 1. Real Liquid Morphing — Never Fake Slide+Fade
- **Do NOT** fake a liquid animation by translating a static bitmap (`pt_dst.y += offset`) and fading
  `SourceConstantAlpha` alone.
- **DO** morph the actual `TidalGlass` SDF geometry (`GlassShape::rounded` width, height, corner
  radius, and `smin_poly` `blob_smoothness`) across frames using `Spring1D` physics paced by
  hardware `DwmFlush()` (120/144 Hz exact VSync):
  - Precompute the backdrop Gaussian blur **once** (`prepare_full_backdrop_blur` or band blur)
    when the surface opens or the backdrop changes.
  - During the morph (~260–340 ms at locked 120 Hz), avoid symmetric uniform scaling:
    - **Phase-lag width behind height** (~30 ms) so the droplet first pulls vertically into a
      teardrop with a visible `smin_poly` bridge (`blob_smoothness ~ 36 px`), then expands
      horizontally with underdamped area-conserving jelly oscillation (`cur_h -= w_overshoot * 0.28`).
    - **Swell optical refraction thickness** (`30 -> 52 -> 30`) and **sweep `glare_angle_deg`**
      with the liquid wave so glossy reflections travel across the curving meniscus.
    - **Make interior content ride the liquid wave**: never freeze labels/icons at final pixel
      coordinates while the glass expands behind them—map each row's live Y/X proportionally inside
      the stretching droplet with a bottom-to-top cascade ripple (`row_delay`), and pre-rasterize
      vector icons & checkmarks once into tiny `u8` alpha masks so morph frames run `< 1.5 ms`.
    - **Crisp morph settle threshold**: settle open morphs at `< 0.28 px` error & `< 2.2 px/s`
      velocity (~340 ms / ~41 frames) instead of trailing 150 invisible sub-pixel frames, and
      unlock hover interaction as soon as `progress > 0.74`.
  - Keep `render_alpha_layer_with_prepared_blur` fast (`< 1.8 ms`) using **8×8 tile coarse
    rejection + pure-interior fast path** so even multi-shape `smin_poly` morphs stay locked at
    120.00 Hz alongside Dock animations.
  - **VSync pacing rule (120.00 Hz locked)**:
    - **NEVER** call `DwmFlush()` immediately after `UpdateLayeredWindow` on the same UI thread!
      On Windows 11, calling `DwmFlush()` after a 2–3 ms render + `UpdateLayeredWindow` misses
      DWM's internal composition cutoff and skips every alternate VSync (halving 120 Hz → 60 FPS!).
    - For modal popups/menus, pace animating frames at the exact display refresh period
      (`EnumDisplaySettingsW`) using **`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` +
      `MsgWaitForMultipleObjectsEx(QS_ALLINPUT)`** (wakes instantaneously on mouse/keyboard input
      AND delivers locked 119.9–120.0 FPS with zero busy-spin!), dropping back to blocking
      `GetMessageW` (`0.00%` CPU) the instant springs settle.
    - Prefer viscous liquid damping (`zeta ~= 0.85–0.88`) rather than rubbery low-damping Jell-O
      bounce (`zeta ~= 0.50`) so the droplet feels like heavy, refined molten Apple glass.
    - For frosted popups/menus, prefer `blur_radius >= 8.0` so `lip_clarity == 0.0` (single-tap
      blurred sampling on rim pixels instead of double sharp+blur bilinear sampling).

### 2. Volume-Conserving Liquid Hover Lenses
- Selection highlights inside Liquid Glass surfaces must behave like tactile liquid droplets:
  - Drive position (`pill_y`), visibility (`pill_alpha`), and semantic color morph
    (`pill_destructive`) with underdamped `Spring1D` springs at hardware VSync (`DwmFlush()`).
  - Apply **volume-conserving squash-and-stretch** proportional to velocity (`+stretch_y`,
    `-stretch_x * 0.35`) and subtle **optical magnification / refraction** of the underlying glass
    pixels plus a sculpted top specular meniscus rim.
  - Smoothly blend row foreground text/icon colors by exact geometric vertical overlap with the
    gliding liquid pill.

### 3. Stable, Non-Jumping Spatial Anchoring
- Popups anchored to the Dock **must** anchor to a fixed constant height above the **Dock pill's
  resting top (`pill_rect.y`)**, never to the instantaneous top of a magnified (`1.75x`) icon.
- When opening a Dock popup/menu, immediately clear Dock hover (`ui.set_hover(None)`) so magnified
  icons settle smoothly back into the pill while the liquid droplet unfurls above it—zero overlap
  and zero glass-on-glass stacking.

### 4. Exact-Region, Jitter-Free Adaptive Contrast & Material Cohesion
- Floating glass chrome must inherit the Dock's base material (`theme.tint_rgba`, achromatic
  `dispersion = 0.0`, `ior = 1.56`) so the Dock and popups look carved from the same physical glass.
- Always sample backdrop luminance strictly inside the **exact final screen rectangle where the
  text will live**, using a **median (50th percentile)** rather than raw mean so a single bright
  window border or icon never flips polarity erratically between adjacent icons.
- Never allow the rendered glass surface to land in the low-contrast mid-gray band (`0.43..0.58`):
  - Keep genuinely dark glass cleanly `<= 0.42` with luminous white text + subtle dark backing.
  - Lift light-mode mid/bright glass cleanly `>= 0.62` with deep ink text + subtle light lift.

## Performance & Safety Checklist

Before finishing any Liquid Glass UI edit:
1. Keep `#![forbid(unsafe_code)]` intact in every crate except `platform-windows` and `shell-recovery`.
2. Ensure zero heap allocations inside 120 Hz per-frame loops (reuse `frame_buf`, `DIBSection`, and
   `TidalGlass` blur scratch buffers).
3. Verify `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`.
4. Stop any running `mako-shell.exe` cleanly via `dist\shell-recovery.exe` before updating
   `dist\mako-shell.exe`, and never leave background processes running in the tool runner.
