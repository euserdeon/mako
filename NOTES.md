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

## When the Graphics Driver Goes Away

1. **What happens**: an update or a reset of the driver takes every D3D11 device of every program (`DXGI_ERROR_DEVICE_REMOVED`), and with it each swap chain, texture and capture made with one. Seen on 2026-12-23 with an update of AMD's: the main Dock failed to present over 3000 times in four minutes, unseen, while it still took clicks.
2. **What Mako does**: `Gpu::when_lost` (`platform-windows/src/gpu.rs`) has Windows signal an event (`RegisterDeviceRemovedEvent`), on which a thread sleeps, so it costs nothing at rest. Then it looks for a real card every half a second until the same one was there for three, as an installer takes it away more than once, and the main Dock starts anew the way `mako-ctl restart` does.
   - *Why not made again in place*: the Docks, the bars, the island, `Alt+Tab`, the HUD, the alerts and the window animations each keep something of the old device, on threads of their own. One left out would be the same bug again, in a corner nobody looks at.
   - *Administrator rights* are asked for again, for the reason below. A Mako that did not have them does not ask, as nobody is there for it.
   - *Not for ever*: `--card-lost` counts the Makos in a row that lost the card within ten minutes. After three the next one leaves, and Windows' taskbar comes back.
3. **On their own**: the desktop makes its device again (`desktop/app.rs`), and a window of one of Mako's apps closes when it cannot present.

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
   - *The sender waits*: every `send_*_message` returns once whoever listens let go of it. One that closed right after writing would have no process left to look at, and its last change would be lost.
     It is a moment, and 5 s at most when something holds the pipe, so never on the thread of a window: the Dock and the menu bar tell the Finder through `spawn_*` in `tracker.rs`. An app that may only be starting is told again while its pipe is not there yet (`once_it_listens`), and for no other error.

4. **The apps' pipes** (`mako-<app>-<user>`): the same `Listener`, one for each app (`PipeListener` in `finder_ipc.rs`). None hears the network, a sandbox or another session of Windows; a client that says nothing is let go after 2 s, and at once when the app closes.
   - *Mako's folder only*: **Settings**, as it says whether tools may control Mako (`ToolControlChanged`), and a false answer would mislead the user; and the **desktop**, which only the Dock and the Finder have a word for, one of them being to go. A Dock in another folder does not bring an open Settings forward, nor does a second Settings from there.
   - *Any program of the user's*: **Finder**, **Calendar**, **Notes**, **Activity Monitor** and **Mako Space**. They have the user's rights and nothing a program could not do or read by itself. Being strict would cost what does work: with a copy of Mako in another folder (installed and in `dist`, say), Windows starts the Finder it has registered, which hands the folder to the one that is open; refused, nothing would open, and an alarm left by the other copy's launcher would be lost without a word.
   - *An elevated Dock and apps that are not*: the app reads the path of the elevated Dock, which its process lets the user do (`elevation::stay_within_reach`), and its token as Windows lets a lesser program impersonate it: to identify it and no more, which is all that is needed. Seen with a real one on 2026-12-23.
## Where the Menus of the App in Front Come From

Windows has no list of an app's menus for others to read, as macOS has. So
`platform-windows/src/app_menus/` tries what there is, in this order, and never shows a row that does
nothing in the app:

1. **A menu of Windows' own** (`classic.rs`): the window's, or the one in its property `Mako.AppMenu`
   (`publish.rs`), where Mako's apps leave theirs. Any program may read it. `WM_INITMENU` and
   `WM_INITMENUPOPUP` ask the app to bring it up to date, and `WM_COMMAND` runs a row.
2. **A list of ours** (`shell-core/src/app_menus/listed.rs`), for an app that tells no one. A row is a
   command of Chromium's, sent as `WM_COMMAND`; one of Office's, which also gives its name, its tick
   and whether it can be used; or the app's own shortcut, typed.
3. **Nothing known:** *Edit*, *Window* and *Help*, which are true of every app.

- The names are read without a word to the app. It is asked only as a menu opens, and waited for
  250 ms at most (600 ms for Office), away from the bar's thread.
- A row may not show a shortcut Mako takes for itself (`Ctrl+Alt` and the arrows, say): it would never
  reach the app.
- Office hands out its object only once a document's window has it, which in PowerPoint is a moment
  after it starts. While a dialog of its is open it answers nothing, and the menus have no rows.
- Do not look through a whole Chromium window with UI Automation: that turns on its accessibility,
  which costs it dearly for as long as it runs.
- `real_menus_of_an_app` (ignored) opens a program, prints its menus as the bar would show them and
  may run one row. It opens windows: run it on a desktop of its own.

   - *Versions do not mix*: a program from before this asks for `GENERIC_WRITE`, which these pipes refuse. Replace all of Mako's programs together, and start again those that run.
