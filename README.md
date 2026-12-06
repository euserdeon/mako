# mako

[![CI](https://github.com/euserdeon/mako/actions/workflows/ci.yml/badge.svg)](https://github.com/euserdeon/mako/actions/workflows/ci.yml)
[![Security Audit](https://github.com/euserdeon/mako/actions/workflows/security.yml/badge.svg)](https://github.com/euserdeon/mako/actions/workflows/security.yml)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)

Lightweight desktop shell for Windows written in Rust. Built to run smoothly on low-end hardware without Electron, WebView, or heavy GPU frameworks.

Currently implements the core shell workspace, a custom refracting glass Dock (`mako-shell.exe`), a native macOS-inspired file manager (`mako-finder.exe`) with live Tidal Glass surfaces and async thumbnails, and a zero-overhead crash-safe Windows taskbar recovery watchdog (`shell-recovery.exe`).

## Workspace Layout

```text
crates/
  tidal-glass/        CPU optical glass renderer (Snell meniscus refraction, Gaussian blur, springs, SDF AA)
shell/
  shell-core/         Pure Dock domain state (dock model, window eligibility policy, theme, JSON config)
  shell-ipc/          Newline-delimited JSON IPC contract over Windows named pipes (Dock <-> Finder)
  shell-ports/        OS abstraction traits (WindowTracker, IconProvider, BackdropProvider, FilesystemPort, ...)
  shell-ui/           Dock layout, parabolic magnification curve, spring state, glass menu positioning
  shell-render/       SceneRenderer trait and TidalGlass-backed Dock renderer
  finder-core/        Pure Finder domain state (navigation, sorting, color tags, JSON config)
  finder-ui/          Finder controller, layout geometry, hit-testing, smooth scrolling
  finder-render/      Finder CPU renderer, procedural icons, thumbnail framing, icon LRU cache
  platform-windows/   Win32/DComp/DXGI/WIC/OLE adapters, GPU glass shaders, hooks, taskbar guard
  platform-linux/     Wayland stub + portable FS adapter (enforces platform-agnostic core boundaries)
  shell-bin/          mako-shell.exe (event-driven Win32 Dock loop + stall watchdog)
  finder-bin/         mako-finder.exe (native Finder window + async FS/icon/thumbnail workers)
tools/
  shell-recovery/     shell-recovery.exe (standalone recovery utility and kernel-wait crash failsafe)
```

All 12 pure/non-FFI crates (`tidal-glass`, `shell-core`, `shell-ipc`, `shell-ports`, `shell-ui`, `shell-render`, `finder-core`, `finder-ui`, `finder-render`, `platform-linux`, `shell-bin`, and `finder-bin`) enforce `#![forbid(unsafe_code)]`. All Win32 FFI lives inside `platform-windows` and `shell-recovery`.

## Building

Requires Rust **1.85+** (edition 2024) on Windows `x86_64` MSVC.

```powershell
# Run lints and tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Build release binaries
cargo build --release -p shell-bin -p finder-bin -p shell-recovery
```

For standalone portable `.exe` builds with no VC++ runtime dependency:

```powershell
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release -p shell-bin -p finder-bin -p shell-recovery
```

Binaries are written to `target/release/`:

- `mako-shell.exe` — Tidal Glass Dock
- `mako-finder.exe` — Native Finder file manager
- `shell-recovery.exe` — Emergency recovery & kernel-wait crash watchdog

Keep all three executables in the same directory so the Dock can launch `mako-finder.exe` and spawn `shell-recovery.exe` automatically.

## Running

Double-click `mako-shell.exe` or launch it from a terminal:

```powershell
.\target\release\mako-shell.exe
```

Common `mako-shell.exe` flags:

- `--replace-taskbar` / `--keep-taskbar`: override whether the Windows taskbar is hidden while running
- `--dark` / `--light` / `--dynamic-light` / `--dynamic-dark`: override initial glass theme
- `--reserve-appbar`: reserve bottom work area via `SHAppBarMessage` (when keeping the taskbar)
- `--config <path>`: use a custom `dock.json` path (default: `%APPDATA%\MakoShell\dock.json`)

Launch Finder directly or from the Dock:

```powershell
.\target\release\mako-finder.exe "$env:USERPROFILE\Downloads"
```

See [docs/configuration.md](docs/configuration.md) for the full CLI flag, JSON config, and environment variable reference.

Right-clicking the Dock opens a native Liquid Glass menu to pin/unpin apps, close windows, switch themes (synced with Finder via IPC), toggle taskbar replacement, or toggle `Start with Windows` (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).

On supported Windows 11 systems, the Dock uses the live desktop backdrop from DWM and appears in display captures by default. It follows the Windows transparency setting. Systems without this compositor path automatically fall back to DXGI desktop duplication.

### Recovery & Safety

- Press `Ctrl+Alt+Shift+F11` at any time to quit and immediately restore the Windows taskbar and work area.
- While taskbar replacement is active, `mako-shell.exe` spawns `shell-recovery.exe --watch-pid <pid>` sleeping on `WaitForSingleObject` (0% CPU). If `mako-shell.exe` crashes or is terminated in Task Manager, the taskbar and original work area are restored immediately.
- Running `shell-recovery.exe` manually terminates any lingering `mako-shell.exe`, restores `Shell_TrayWnd` and secondary taskbars, restores the work area, and relaunches `explorer.exe` if needed.

## Standalone Glass Demo

`crates/tidal-glass` also builds as a standalone interactive demo (drag-and-drop images/videos or press `U` to test live refraction over media; requires `ffmpeg` on `PATH` for video playback):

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
| [docs/manual-tests.md](docs/manual-tests.md) | Manual Win32/OLE/UI verification procedures |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Development setup, coding standards, commit conventions, and PR workflow |
| [SECURITY.md](SECURITY.md) | Private vulnerability reporting policy and security boundaries |
| [CHANGELOG.md](CHANGELOG.md) | Release history and unreleased changes |

## License

Licensed under the [GNU General Public License v3.0](LICENSE).
