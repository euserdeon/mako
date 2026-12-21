# Mako landing page: design

> **Reduced on 2026-12-15:** the page is now a single dark screen in English: Mako's face and
> "View on GitHub" in the Dock's glass over a night sea, with no Dock and no light theme. The other sections below were built and then removed.

Status: approved in conversation on 2026-12-15.

## Intent

A landing page for Mako, hosted on Vercel, where a visitor feels the real Liquid Glass in the
browser and goes on to the project. The primary button is **View on GitHub**
(`https://github.com/euserdeon/mako`). There is no published release yet, so the page must not
promise a download.

## Goals

- The glass is visually identical to the app's: same formulas, same parameters, same presets.
- Extremely light: no framework, one canvas per scene, zero frames requested at idle.
- English and Portuguese, light and dark, keyboard and touch, reduced motion.

## Non-goals and anti-goals

- No download button, sign-up, analytics or backend.
- No Apple wallpapers, icons or logos. All scene art is original.
- Failure, even if everything works: a CSS blur passed off as Mako's glass, or a page that keeps
  the GPU busy while nothing moves.

## Constraints

- A WebGL shader cannot sample the HTML behind it. Glass therefore sits only over scenes the page
  draws itself (wallpaper, windows, icons), never over ordinary page text.
- The sources of truth are `shell/platform-windows/src/dock_glass.hlsl` and `menu_glass.hlsl`,
  with parameters from `dock_glass.rs`, `menu_glass_gpu.rs` and `shell-core/src/appearance.rs`.
- Existing Rust code is not changed, except for a test-only reference render if one is needed.

## Approaches

1. **Port the HLSL to WebGL2 (picked).** The same maths per pixel, so it can be checked against the
   app. Cost: the scenes behind the glass must be drawn by the page.
2. **CSS `backdrop-filter` with an SVG displacement map.** Works over any HTML, but the refraction
   only renders in Chromium and cannot match the app's bevel, dispersion or rim.
3. **Pre-rendered video.** Identical by definition, but heavy and not interactive.

## The page

1. **Hero:** a live Mako desktop with an original wallpaper, menu bar and a glass Dock that
   magnifies and follows the pointer; a short headline and the GitHub button.
2. **Play with the glass:** a draggable lens with the app's own controls and presets.
3. **Features:** Spotlight, Finder, Alt+Tab and Control Center, each in a short scene.
4. **Closing:** 0% GPU at idle, open source (GPLv3), and the GitHub button again.

## How it is built

- `site/`, a static Vite + TypeScript project with no UI framework; Vercel's root directory.
- `<mako-glass>`, a reusable custom element.
- Scenes redraw only when something changes, and stop off screen or in a hidden tab.
- Without WebGL2, glass falls back to a plain CSS blur.

## Proof

Render the same background and parameters through the app's HLSL and through the site's GLSL, then
compare pixel by pixel and report the measured difference.

## Left to the builder

Copy, exact layout, typography, scene art, file structure inside `site/`.
