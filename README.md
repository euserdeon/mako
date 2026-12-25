<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/mako-glass-escuro.svg">
    <img src="assets/brand/mako-glass-padrao.svg" alt="Mako" width="128">
  </picture>
</p>

# mako

[![CI](https://github.com/trymakos/mako/actions/workflows/ci.yml/badge.svg)](https://github.com/trymakos/mako/actions/workflows/ci.yml)
[![Security Audit](https://github.com/trymakos/mako/actions/workflows/security.yml/badge.svg)](https://github.com/trymakos/mako/actions/workflows/security.yml)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

Lightweight, native desktop shell for Windows 11 written in Rust. Built to run smoothly with **0% GPU/CPU at idle** and zero Electron, WebView2, or heavy runtime overhead.

Mako ships as a cohesive ten-binary Liquid Glass suite:

- **`mako-shell.exe`** — Liquid Glass Dock (parabolic magnification, folder Stacks, live Trash, recent apps, multi-display support), launcher poured out of the Dock by the Windows key, macOS-style Top Menu Bar (Control Center, System Tray proxy, live Timer/Agenda pill, interactive Now Playing media pill), Spotlight Pro (`Alt+Space` — apps, math, unit/currency converter, open windows, clipboard history, quick timers/alarms/events), Liquid Glass `Alt+Tab` Window Switcher, `Ctrl+Alt` Window Tiling with snap preview, floating Volume/Brightness/Media HUD, and first-run Welcome guide.
- **`mako-finder.exe`** — Native macOS-inspired file manager with live Tidal Glass sidebar/toolbar, List/Icon/Miller Column views, clickable breadcrumb Path Bar (with drag-and-drop), Go to Folder (`Ctrl+Shift+G`/`Ctrl+L`), Undo/Redo (`Ctrl+Z`/`Ctrl+Y`), Duplicate (`Ctrl+D`), Batch Rename (`F2`), collapsible Preview/Inspector pane (`Ctrl+Shift+I`), Quick Look Pro (`Space` with syntax highlighting + multi-page PDF navigation), color tags, pinned Favorites, and external OLE drag-and-drop.
- **`mako-settings.exe`** — Native Liquid Glass Settings app with live sidebar search (`Ctrl+F`), Appearance & Liquid Glass tuning, Desktop & Dock, Menu Bar, Spotlight hotkey & category controls, Wallpaper & dynamic Light/Dark wallpaper pairs, and General (startup, taskbar replacement, JSON profile export/import, recovery watchdog status).
- **`mako-calendar.exe`** — Native Calendar, Timers, Alarms, Stopwatch, and World Clock companion synchronized live with the Menu Bar and Spotlight.
- **`mako-activity.exe`** — Activity Monitor: CPU, memory, energy, disk and network by program, and ending one that hangs
- **`mako-desktop.exe`** — The macOS-style desktop (*Settings → Desktop*, off by default): icons from the top right, Stacks, Sort By, Clean Up, rename in place, Quick Look, drag and drop, and the Finder's menus, in place of Explorer's icons, which come back when it is turned off, on exit and after a crash.
- **`mako-space.exe`** — Space launches, countdowns, filtering, and history backed by Launch Library 2 (`space-core`).
- **`mako-sonari.exe`** — Sonari, Mako's WebView2 web browser.
- **`mako-ctl.exe`** — Asks the running Mako, from a terminal or a script, for its state, to quit or restart, and to open what a click opens (*Settings → General → Let tools control Mako*, off by default). `mako-ctl help` lists it all.
- **`shell-recovery.exe`** — Standalone emergency recovery utility and zero-CPU kernel-wait (`WaitForSingleObject`) crash failsafe watchdog.

## Version

The first version, `0.1.0`, is named **MakoOS Carina**. What is in it is in the [changelog](CHANGELOG.md).

## Workspace Layout

```text
crates/
  mako-chrome/        The marbles (close, minimize, zoom), 8-edge resize chrome, press/release state machine
  mako-ui/            Unified Golden Gate UI tokens, widgets, spring motion, and SDF primitives
  tidal-glass/        CPU optical glass renderer (Snell meniscus refraction, Gaussian blur, springs, SDF AA)
shell/
  shell-core/         Pure domain state (Dock, Menu Bar, Spotlight, Converter, Clipboard, Switcher, Tiling, HUD, Calendar, i18n)
  shell-ipc/          Newline-delimited JSON IPC contract over Windows named pipes (Dock <-> Finder <-> Settings <-> Calendar)
  shell-ports/        OS abstraction traits (WindowTracker, IconProvider, BackdropProvider, FilesystemPort, ...)
  shell-ui/           Dock layout, parabolic magnification curve, Menu Bar layout, glass menu placement
  shell-render/       SceneRenderer trait and TidalGlass-backed Dock renderer
  finder-core/        Pure Finder domain state (navigation, scroll history, Undo/Redo, Batch Rename, tags, config)
  finder-ui/          Finder controller, layout geometry, hit-testing, smooth scrolling
  finder-render/      Finder CPU renderer, procedural icons, syntax highlighter, thumbnail framing, icon LRU cache
  desktop-ui/         The desktop: grid, Stacks, selection, menus, and its CPU scene
  space-core/         Pure domain model, Launch Library 2 parser, countdowns, filtering, and cache for Mako Space
  platform-windows/   Win32/DComp/DXGI/WIC/WinRT/OLE adapters, HLSL glass shaders, hooks, Settings & Finder hosts
  platform-linux/     Wayland stub + portable FS adapter (enforces platform-agnostic core boundaries)
  shell-bin/          mako-shell.exe (Dock, Menu Bar, Spotlight, HUD, Switcher, Tiling)
  finder-bin/         mako-finder.exe (Finder Pro + async FS/icon/thumbnail/Quick Look workers)
  settings-bin/       mako-settings.exe (Mako Settings)
  calendar-bin/       mako-calendar.exe (Mako Calendar, Timers & Alarms)
  activity-bin/       mako-activity.exe (Activity Monitor)
  desktop-bin/        mako-desktop.exe (the desktop in place of Explorer's)
  space-bin/          mako-space.exe (Mako Space)
  sonari-bin/         mako-sonari.exe (Sonari web browser)
  ctl-bin/            mako-ctl.exe (control of the running Mako from a terminal)
tools/
  shell-recovery/     shell-recovery.exe (standalone recovery utility and kernel-wait crash failsafe)
```

All 23 pure/non-FFI crates enforce `#![forbid(unsafe_code)]` (verified in CI). All Win32 FFI lives inside `platform-windows` and `shell-recovery`.

## Building & Packaging

Requires Rust **1.85+** (edition 2024) on Windows `x86_64` MSVC.

```powershell
# Run lints and tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Build all ten core release binaries
cargo build --release -p shell-bin -p finder-bin -p settings-bin -p calendar-bin -p activity-bin -p desktop-bin -p space-bin -p sonari-bin -p ctl-bin -p shell-recovery
```

To build a portable standalone ZIP release (static CRT, no VC++ redistributable needed) with `SHA256SUMS.txt`:

```powershell
.\scripts\package-release.ps1 -StaticCrt
```

Optional Windows installer (Inno Setup 6):

```powershell
iscc /DMyAppVersion=0.1.0 installer\mako.iss
```

Sonari alone, with its installer (NSIS 3) and what it updates itself with:

```powershell
.\scripts\package-sonari.ps1 -Unsigned
```

Its version is its own, in `shell/sonari-bin/Cargo.toml`. Its releases are in [trymakos/sonari](https://github.com/trymakos/sonari/releases), where Sonari looks for newer ones. For a release, leave `-Unsigned` out: Sonari only takes updates signed with the private half of its key, which `scripts/sonari-update-key.ps1` made once and is not in this repository.

Keep all ten executables (`mako-shell.exe`, `mako-finder.exe`, `mako-settings.exe`, `mako-calendar.exe`, `mako-activity.exe`, `mako-desktop.exe`, `mako-space.exe`, `mako-sonari.exe`, `mako-ctl.exe`, `shell-recovery.exe`) in the same directory so the Dock, Menu Bar, Settings, and Recovery watchdog discover one another automatically.

## Running & Essential Shortcuts

Double-click `mako-shell.exe` or launch it from PowerShell:

```powershell
.\target\release\mako-shell.exe
```

| Shortcut | Action |
| --- | --- |
| `Alt + Space` | Spotlight Search (customizable in *Settings → Spotlight*) |
| `Alt + Tab` | Liquid Glass Window Switcher |
| `Ctrl + Alt + ←/→/↑/C` | Window Tiling (Left/Right/Maximize/Center; `Enter` restores) |
| `Ctrl + Shift + G` / `Ctrl + L` | Finder: Go to Folder (supports `~`, `%ENV%`, Tab completion) |
| `Ctrl + Shift + P` / `Ctrl + Shift + I` | Finder: Toggle Path Bar / Toggle Preview Inspector |
| `Space` / `F2` | Finder: Quick Look Pro / Rename (or Batch Rename on 2+ items) |
| `Ctrl + Z` / `Ctrl + Y` / `Ctrl + D` | Finder: Undo / Redo / Duplicate |
| `Ctrl + Alt + Shift + F11` | **Emergency Exit & Restore Windows Taskbar** |

See [docs/configuration.md](docs/configuration.md) for all CLI flags (`--replace-taskbar`, `--keep-taskbar`, `--welcome`, `--config`, etc.) and JSON schemas.

### Recovery & Safety

- Press `Ctrl+Alt+Shift+F11` at any time to quit and immediately restore the Windows taskbar and work area.
- While taskbar replacement is active, `mako-shell.exe` spawns `shell-recovery.exe --watch-pid <pid>` sleeping in `WaitForSingleObject` (0% CPU). If `mako-shell.exe` crashes or is terminated in Task Manager, the taskbar and work area restore immediately.
- Running `shell-recovery.exe` manually terminates any lingering `mako-shell.exe`, restores `Shell_TrayWnd` and secondary taskbars, restores the work area, and relaunches `explorer.exe` if needed.

## Standalone Glass Demo

```powershell
cargo run --release -p tidal-glass --features demo-app
```

## Documentation

| Document | Description |
| --- | --- |
| [docs/architecture.md](docs/architecture.md) | Crate map, hexagonal port boundaries, `unsafe` isolation, rendering pipelines, and IPC |
| [docs/configuration.md](docs/configuration.md) | Complete CLI flags, JSON config schemas (`dock.json`, `finder.json`, `finder_tags.json`), and env vars |
| [docs/troubleshooting.md](docs/troubleshooting.md) | Emergency recovery, multi-monitor/DPI notes, DWM/DXGI fallback, and log locations |
| [PERFORMANCE.md](PERFORMANCE.md) | Criterion microbenchmarks, SSE2 stress tests, and runtime memory/CPU measurements |
| [docs/perf.md](docs/perf.md) | Opt-in Finder performance tracing (`MAKO_PERF_TRACE`) |
| [docs/manual-tests.md](docs/manual-tests.md) | Manual Win32/OLE/UI verification procedures across the full suite |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Development setup, coding standards, commit conventions, and PR workflow |
| [SECURITY.md](SECURITY.md) | Private vulnerability reporting policy and security boundaries |
| [CHANGELOG.md](CHANGELOG.md) | Release history and unreleased changes |

## License

Licensed under the [GNU General Public License v3.0](LICENSE).

The interface's icons are [Cupertino Icons](https://pub.dev/packages/cupertino_icons), © 2016 Vladimir Kharlampidi, under the [MIT License](crates/mako-ui/assets/cupertino/LICENSE).

Mako's typeface is Mako iPanema, made from [Inter](https://github.com/rsms/inter), © 2016 The Inter Project Authors, under the [SIL Open Font License 1.1](crates/mako-ui/assets/ipanema/OFL.txt).

The emojis' list, names and search words are from the [Unicode CLDR](https://cldr.unicode.org), © Unicode, Inc., under the [Unicode License v3](shell/shell-core/src/i18n/emoji/LICENSE). The emojis themselves are the ones in Windows. The 3D ones offered in their place are Google's [Noto Emoji](https://github.com/googlefonts/noto-emoji), under the [SIL Open Font License 1.1](https://github.com/googlefonts/noto-emoji/blob/3f09871afd5de7289104b2feb6192f5c196af32a/3D/fonts/LICENSE): they are not part of Mako, which downloads them from Google's repository when asked to.

Sonari recognizes trackers with [EasyPrivacy](shell/platform-windows/src/sonari/easyprivacy.txt), by [the EasyList authors](https://easylist.to), under the [GNU General Public License v3.0 or later](https://easylist.to/pages/licence.html). It recognizes ads with [EasyList](shell/platform-windows/src/sonari/blocklists/easylist.txt), by the same authors; with [uBlock filters](https://github.com/uBlockOrigin/uAssets), by Raymond Hill and the uBlock Origin contributors (GPL-3.0); and with the [AdGuard Spanish/Portuguese filter](https://github.com/AdguardTeam/AdguardFilters), by AdGuard (GPL-3.0). The page scripts and stand-ins those lists name are [uBlock Origin](https://github.com/gorhill/uBlock)'s (GPL-3.0-or-later).

Sonari's downloads in several parts follow the engine of [AB Download Manager](https://github.com/amir1376/ab-download-manager), by amir1376 and its contributors ([Apache-2.0](https://github.com/amir1376/ab-download-manager/blob/master/LICENSE)), written anew in Rust.

Sonari translates pages with [the translator of Firefox](https://github.com/mozilla/translations) (`shell/platform-windows/src/sonari/translator/bergamot.*`) and its languages, by Mozilla and the [Bergamot Project](https://browser.mt), under the [Mozilla Public License 2.0](https://www.mozilla.org/MPL/2.0/). The languages are downloaded from Mozilla when they are asked for.

Sonari's Web Inspector is [WebKit](https://webkit.org)'s, by Apple Inc. and WebKit's contributors, under BSD licenses, with CodeMirror, three.js, Esprima and the CSS documentation of Visual Studio Code ([their notices](shell/platform-windows/src/sonari/inspector/NOTICES.txt)). Its icons are Mako's own.

The photographs in the pictures that tell what is new in Sonari (`shell/platform-windows/src/sonari/news/`) are from [Unsplash](https://unsplash.com), under the [Unsplash License](https://unsplash.com/license).
