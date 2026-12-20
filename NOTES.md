# Mako Engineering Notes

## Window Chrome & Marbles Architecture

1. **Native Mako Apps (`crates/mako-chrome` + `platform-windows::MakoAppWindow`)**:
   - Canonical marble visual tokens, DPI-scaled geometry, 8-edge resize borders, press/release state machine, and zero-allocation SDF rasterizer live in `crates/mako-chrome` (`#![forbid(unsafe_code)]`, zero OS dependencies).
   - Native borderless Win32 framing (`WM_NCCALCSIZE -> 0`, `DWMWCP_ROUND`, `WM_NCHITTEST` mapped from `ChromeHitTarget`, DirectComposition Tidal Glass `HostBackdrop` + dirty-rect GDI fallback, and 120 Hz VSync pacing) lives in `platform-windows::MakoAppWindow`.
   - `mako-finder`, `mako-settings`, `mako-calendar`, `mako-activity`, and Desktop Quick Look compose `mako-chrome` + `MakoAppWindow` directly with zero injection.

2. **Unified `mako-ui` Widgets, Motion & Modular `glass_panels/`**:
   - `crates/mako-ui::widgets` is the single source of truth for Liquid Glass controls (`TextField`, `PopupList`, buttons, segmented controls, cards, vertical/horizontal overlay scrollbars), `DampedSpring` / `SmoothScroller` (with `MotionPreference::Reduced`), and bounded glyph caches (`SymbolAtlas`, `ToolbarIconAtlas`).
   - `platform-windows::glass_panels` is split into SRP submodules (`mod`, `battery`, `network`, `clock`, `agenda`, `now_playing`, `spotlight`, `dialogs`, `tray`, `tests`) with focus rings, release-to-confirm, Cupertino vector symbols, and `shell-core/tests/no_loose_text.rs` guarding user-facing strings across all UI surfaces.

3. **Optional Third-Party Win32 Titlebar Decorator (`decorator/`)**:
   - Isolated completely from the Mako core (`mako-shell.exe`, `mako-finder.exe`, `platform-windows`) and disabled by default.
   - `decorator/decorator-policy`: pure `#![forbid(unsafe_code)]` 7-layer safety policy (immutable anti-cheat/game/launcher/system denylist, user allowlist/denylist, session quarantine).
   - `decorator/mako-decorator-host` (`mako-decorator.exe`): out-of-context `SetWinEventHook` observer, read-only external filtering, targeted per-thread attach (never global), and real-time named-pipe control.
   - `decorator/mako-decorator-hook` (`mako_decorator_hook.dll`): panic-free `cdylib` (`panic = "unwind"` profile), `SetWindowSubclass` + frame-locked layered titlebar band rendering `mako-chrome` marbles, per-HWND circuit-breaker, host-exit crash watchdog, and safe `FreeLibraryAndExitThread` self-unload.
