# Mako landing page implementation plan

**Goal:** a static landing page in `site/` whose Liquid Glass matches the app's shaders.

**Architecture:** one shared WebGL2 context renders only the pixels around each piece of glass and
composites them onto a per-scene 2D canvas. Scenes are painted procedurally; text over glass is
real HTML. Nothing runs between interactions.

**Tech stack:** Vite, TypeScript, Gabarito (self-hosted), no UI framework, no runtime dependency.

**Spec:** `docs/superpowers/specs/2026-12-15-mako-landing-design.md`

## Global constraints

- Glass maths and parameters come from `dock_glass.hlsl`, `menu_glass.hlsl`, `appearance.rs`,
  `theme.rs` and `menu_glass_gpu.rs`; no eyeballed values.
- Zero frames requested at idle, off screen or in a hidden tab.
- All text in `site/src/i18n/`, one file per language, same keys (enforced by types).
- Primary action is "View on GitHub". No download promise.
- No commits until the user asks.

## Files

| File | Responsibility |
| --- | --- |
| `site/src/glass/shaders/*.glsl` | GLSL ports of the two HLSL pixel shaders |
| `site/src/glass/params.ts` | Profiles, presets, theme values, uniform builders (pure) |
| `site/src/glass/spring.ts` | The app's spring integrator and Dock hover droplet |
| `site/src/glass/renderer.ts` | Shared WebGL2 context, programs, backdrop textures |
| `site/src/glass/mako-glass.ts` | `<mako-glass>`: measures glass children, dirty-rect compositing |
| `site/src/scenes/*.ts` | Wallpaper, app icons, window and poster painting, Dock layout |
| `site/src/page/*.ts`, `styles.css` | Hero, playground, feature scenes, theme |
| `site/src/i18n/{en,pt}.ts`, `site/src/page.html`, `site/vite.config.ts` | Static pages `/` and `/pt/` |
| `site/parity/` | Standalone Rust tool that runs the app's HLSL on the parity cases |
| `site/tests/` | Unit tests for params, springs, Dock layout and calculator |

## Tasks

1. **Glass maths:** port shaders and uniform builders. Test: defaults and the four presets give the
   same uniforms as the Rust code.
2. **Parity:** run identical cases through D3D11 and WebGL2. Done when the measured difference is
   reported for every case and explained if it exceeds rounding.
3. **Element and renderer:** dirty-rect rendering, resize, DPR, context loss, CSS fallback.
4. **Scenes and page:** hero, playground, four feature scenes, closing, both languages.
5. **Verification:** idle frame count, bundle size, light and dark, mobile, keyboard, reduced
   motion, production build, Vercel config.

## Review focus

- WebGL2 missing or context lost: glass becomes a CSS blur, the page still works.
- Zoom or DPR changes, and very large screens: glass stays sharp and aligned, memory bounded.
- Touch: the lens drags without trapping page scroll elsewhere; the Dock responds to taps.
- Calculator input that is not maths, or is malicious: never evaluated as code.
- Theme switched mid-animation: every scene repaints, with no stale glass.
