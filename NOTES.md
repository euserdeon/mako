# Mako Engineering Notes

## Window Chrome & Marbles Architecture

1. **Native Mako Apps (`crates/mako-chrome` + `platform-windows::MakoAppWindow`)**:
   - Canonical marble visual tokens, DPI-scaled geometry, 8-edge resize borders, press/release state machine, and zero-allocation SDF rasterizer live in `crates/mako-chrome` (`#![forbid(unsafe_code)]`, zero OS dependencies).
   - Native borderless Win32 framing (`WM_NCCALCSIZE -> 0`, `DWMWCP_ROUND`, `WM_NCHITTEST` mapped from `ChromeHitTarget`, DirectComposition Tidal Glass `HostBackdrop` + dirty-rect GDI fallback, and 120 Hz VSync pacing) lives in `platform-windows::MakoAppWindow`.
   - `mako-finder`, `mako-settings`, `mako-calendar`, `mako-activity`, and Desktop Quick Look compose `mako-chrome` + `MakoAppWindow` directly with zero injection.

2. **Unified `mako-ui` Widgets, Motion & Modular `glass_panels/`**:
   - `crates/mako-ui::widgets` is the single source of truth for Liquid Glass controls (`TextField`, `PopupList`, buttons, segmented controls, cards, vertical/horizontal overlay scrollbars), `DampedSpring` / `SmoothScroller` (with `MotionPreference::Reduced`), and bounded glyph caches (`SymbolAtlas`, `ToolbarIconAtlas`).
   - `platform-windows::glass_panels` is split into SRP submodules (`mod`, `host`, `canvas`, `motion`, `battery`, `network`, `clock`, `agenda`, `now_playing`, `spotlight`, `dialogs`, `tray`, `tests`) with focus rings, release-to-confirm, Cupertino vector symbols, and centralized `current_ui_modifiers()`.
   - `shell-core/tests/no_loose_text.rs` guards user-facing strings across all UI surfaces, and `shell-core/tests/architecture_gates.rs` enforces non-injection, zero raw `MessageBoxW`, centralized `GetKeyState`, CI `#![forbid(unsafe_code)]` coverage, and CI binary build coverage.

3. **Strict Non-Injection Policy**:
   - Mako contains zero DWM/process injection, zero third-party window subclassing, and zero decorator DLLs. All window chrome and animations apply exclusively to Mako's own windows or run out-of-process with `WDA_NONE` for the Dock, menus, and overlays.
