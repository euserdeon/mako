# mako

Lightweight desktop shell for Windows written in Rust. Built to run smoothly on low-end hardware without Electron, WebView, or heavy GPU frameworks.

Currently implements the core shell workspace and a custom refracting glass Dock (`mako-shell.exe`) with live desktop capture, spring-based magnification, high-DPI icon extraction, and crash-safe Windows taskbar replacement.

## Layout

```
crates/
  tidal-glass/        CPU optical glass renderer (Snell meniscus refraction, Gaussian blur, springs, SDF AA)
shell/
  shell-core/         Pure domain state (dock model, window eligibility policy, theme, JSON config)
  shell-ports/        OS abstraction traits (WindowTracker, IconProvider, BackdropProvider, AppBarHost)
  shell-ui/           Dock layout, parabolic magnification curve, spring state, hit-testing
  shell-render/       SceneRenderer trait and TidalGlass-backed Dock renderer
  platform-windows/   Win32 layered window, DXGI desktop duplication, WIC wallpaper, icons, hooks, taskbar guard
  platform-linux/     Wayland stub (enforces platform-agnostic core boundaries)
  shell-bin/          mako-shell binary (event-driven Win32 loop + stall watchdog)
tools/
  shell-recovery/     Standalone recovery utility and kernel-wait crash failsafe
```

`shell-core`, `shell-ports`, `shell-ui`, `shell-render`, `tidal-glass`, `platform-linux`, and `shell-bin` all use `#![forbid(unsafe_code)]`. All Win32 FFI lives inside `platform-windows` and `shell-recovery`.

## Building

Requires Rust 1.85+ (edition 2024) on Windows x86_64 MSVC.

```powershell
# Run tests and lints
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Build release binaries
cargo build --release -p shell-bin -p shell-recovery
```

For standalone portable `.exe` builds with no VC++ runtime dependency:

```powershell
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release -p shell-bin -p shell-recovery
```

Binaries are written to `target/release/mako-shell.exe` (~690 KB) and `target/release/shell-recovery.exe` (~320 KB). Keep both in the same directory so the crash-safe taskbar watcher can find `shell-recovery.exe`.

## Running

Double-click `mako-shell.exe` or launch it from a terminal:

```powershell
.\target\release\mako-shell.exe
```

Flags:

- `--replace-taskbar` / `--keep-taskbar`: override whether the Windows taskbar is hidden while running
- `--dark` / `--light`: override initial glass theme
- `--reserve-appbar`: reserve bottom work area via `SHAppBarMessage` (when keeping the taskbar)
- `--config <path>`: use a custom `dock.json` path (default: `%APPDATA%\MakoShell\dock.json`)

Right-clicking the Dock opens a native menu to pin/unpin apps, close windows, switch themes, toggle taskbar replacement, or toggle `Start with Windows` (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).

On supported Windows 11 systems, the Dock uses the live desktop backdrop from DWM and appears in display captures by default. It follows the Windows transparency setting. Systems without this compositor path use the desktop capture fallback.

### Recovery & Safety

- Press `Ctrl+Alt+Shift+F11` at any time to quit and immediately restore the Windows taskbar and work area.
- While taskbar replacement is active, `mako-shell.exe` spawns `shell-recovery.exe --watch-pid <pid>` sleeping on `WaitForSingleObject` (0% CPU). If `mako-shell.exe` crashes or is killed in Task Manager, the taskbar and original work area are restored immediately.
- Running `shell-recovery.exe` manually terminates any lingering `mako-shell.exe`, shows `Shell_TrayWnd`, restores the work area, and restarts `explorer.exe` if needed.

## Standalone Glass Demo

`crates/tidal-glass` also builds as a standalone interactive demo (drag-and-drop images/videos or press `U` to test live refraction over media; requires `ffmpeg` on `PATH` for video playback):

```powershell
cargo run --release -p tidal-glass --features demo-app
```

## Performance

See [PERFORMANCE.md](PERFORMANCE.md) for Criterion microbenchmarks, single-core SSE2 stress tests, and runtime memory/CPU measurements.

## License

Licensed under the [GNU General Public License v3.0](LICENSE).
