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

## Why Mako May Run as Administrator, and `mako-ctl`

1. **Why it does**: only by the user's own choice, *Settings → General → Run Mako as administrator* (`run_as_admin`, off by default). Windows' UIPI keeps a normal program from acting on the windows of an administrator's. Without the rights Mako cannot place, snap or maximize those windows, give them marbles or bars, or send them keys; its keyboard hooks (`Alt+Tab`, the Windows key) hear nothing while one of them is in front; and Activity Monitor has no network by program. It still minimizes, restores and closes them. With the rights it loses files dropped on the Dock, UAC asks at each start, and no normal program can control it.
   - The way out, not done: a normal Mako and a small elevated helper with a closed list of its own (place and show a window, the keyboard hooks). It has to be installed where only an administrator writes.

2. **`mako-ctl`**: the contract is `shell-ipc/src/control.rs`, the server `platform-windows/src/control/`, the tool `shell/ctl-bin`.
   - *Threat*: any program of the user's can reach the pipe. So each command is one a click already does, takes only numbers and names from a list, and a window must be one the Dock lists. There is no command to close a window or to change a setting.
   - *Who*: the pipe's rights let in the user (and not its owner beyond reading them, nor the network, nor anything below medium integrity); the token of each client is read by impersonation; one instance, first of its name, or none at all.
   - *Consent*: `dock.json` can be written by any program, and the Dock's pipe by one that goes out of its way to, so an elevated Mako does not go by the switch alone. It asks in its own glass dialog, which UIPI keeps those programs from clicking, and keeps the yes in `HKLM\SOFTWARE\Mako\ToolControl`, by user SID. Turning the switch off takes it back, at the next start as administrator if Mako was not one.
   - *Restart*: goes through Explorer, as the user. Carrying the rights over would let a program swap `mako-shell.exe` in a folder it can write to and have it started as administrator.
   - *Stuck Dock*: `status`, `threads` and `trace` do not wait for the Dock's thread. A command it does not take in 3 s is refused as busy and dropped; `quit` ends the process 5 s later all the same.
   - *Left behind*: a held Dock goes back after 60 s, a switcher a tool opened closes after 10 s.

3. **The Dock's own pipe** (`mako-dock-<user>`): the server is `DockIpcServer` in `platform-windows/src/finder_ipc.rs`, on the same `Listener` as `mako-ctl`'s (`control/pipe.rs`).
   - *Who*: only programs in the folder `mako-shell.exe` is in, looked at by process id as they connect and before anything is read, so that a stranger that says nothing keeps nobody waiting. Then the token, as for `mako-ctl`. A Settings built somewhere else is not heard by the installed Dock: `capture.log` says a message was refused.
   - *What it is worth*: it keeps out programs that were not made to get in. The usual install is in `%LOCALAPPDATA%`, where the user's programs can write, and they can go into one of Mako's too. So a message must never hand over the rights of an elevated Mako by itself.
   - *The sender waits*: `send_finder_message` returns once the Dock let go of it. One that closed right after writing would have no process left to look at, and its last change would be lost.
   - *The others* (Finder, Settings, Calendar and so on) still have the plain `PipeServer`: those apps run with the user's rights.
