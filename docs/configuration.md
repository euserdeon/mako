# Configuration & CLI Reference

This document is the complete reference for Mako's command-line flags, persistent JSON configuration files, environment variables, and log paths.

---

## Command-Line Flags

### `mako-shell.exe` (Dock)

```powershell
mako-shell.exe [OPTIONS]
```

| Flag | Description |
| --- | --- |
| `--replace-taskbar` | Hide the native Windows taskbar while Mako is running (overrides `dock.json`). |
| `--keep-taskbar` | Keep the native Windows taskbar visible (overrides `dock.json`). |
| `--light` | Override initial Dock glass theme to `light`. |
| `--dark` | Override initial Dock glass theme to `dark`. |
| `--dynamic-light` | Override initial Dock glass theme to adaptive `dynamic_light`. |
| `--dynamic-dark` | Override initial Dock glass theme to adaptive `dynamic_dark`. |
| `--reserve-appbar` | Reserve bottom work area via `SHAppBarMessage` (primarily used alongside `--keep-taskbar`). |
| `--config <path>` | Load and save Dock configuration from `<path>` instead of `%APPDATA%\MakoShell\dock.json`. |
| `--probe-dwm-visual` | Run the DWM shared backdrop visual probe and log diagnostic output. |
| `--smoke-test-ms <ms>` | Automatically exit cleanly after `<ms>` milliseconds (clamped to `50..=30000`), useful for automated smoke checks. |

### `mako-finder.exe` (Finder)

```powershell
mako-finder.exe [OPTIONS] [INITIAL_PATH]
```

| Argument / Flag | Description |
| --- | --- |
| `[INITIAL_PATH]` | Optional existing directory path to open on launch (first non-flag argument). |
| `--dark` | Override initial Finder theme to `dark`. |
| `--light` | Override initial Finder theme to `light`. |
| `--perf-trace` | Enable phase-level monotonic performance tracing (see [docs/perf.md](perf.md)). |
| `--perf-trace-file <path>` | Enable performance tracing and write trace lines directly to `<path>`. |
| `--smoke-test-ms <ms>` | Automatically exit cleanly after `<ms>` milliseconds (clamped to `50..=30000`). |

### `shell-recovery.exe` (Recovery & Watchdog)

```powershell
# Interactive emergency recovery (no arguments):
# Gracefully closes/terminates mako-shell.exe, restores primary & secondary taskbars,
# restores desktop work area, and relaunches explorer.exe if not running.
shell-recovery.exe

# Kernel-wait watchdog mode (normally spawned automatically by mako-shell.exe):
shell-recovery.exe --watch-pid <PID> [--restore-workarea <left>,<top>,<right>,<bottom>]
```

| Flag | Description |
| --- | --- |
| `--watch-pid <pid>` | Block in `WaitForSingleObject` until `<pid>` exits, then immediately restore all taskbars and work area. |
| `--restore-workarea <l,t,r,b>` | Explicit `RECT` (comma-separated screen coordinates) to pass to `SPI_SETWORKAREA` on restore. If omitted, derived automatically from `Shell_TrayWnd`. |

---

## Configuration Files

All persistent user configuration is stored in `%APPDATA%\MakoShell\` and created automatically with defaults on first launch.

### `%APPDATA%\MakoShell\dock.json`

Persists Dock pins, theme, magnification, and taskbar replacement preferences (current schema version: `4`).

| Field | Type | Default | Description |
| --- | --- | --- | --- |
| `version` | `u32` | `4` | Schema version (older versions `< 4` are migrated automatically on load). |
| `pinned` | `PinnedApp[]` | Finder, Edge, Notepad, PowerShell, Calculator | Ordered list of pinned applications (`{ id, name, exec, args }`). |
| `theme` | `string` | `"light"` | One of `"light"`, `"dark"`, `"dynamic_light"`, `"dynamic_dark"`. |
| `tint_level` | `f32 \| null` | `null` (omitted) | Optional custom glass tint intensity override. When omitted, uses the theme's default tint level (`0.12` light, `0.055` dark). |
| `icon_size` | `f32` | `48.0` | Base Dock icon size in DIPs. |
| `max_magnification` | `f32` | `1.75` | Peak hover magnification multiplier. |
| `reserve_appbar` | `bool` | `false` | Whether to reserve bottom work area via `SHAppBarMessage`. |
| `replace_taskbar` | `bool` | `true` | Whether to hide the native Windows taskbar while Mako Dock is running. |

Example `dock.json`:

```json
{
  "version": 4,
  "pinned": [
    {
      "id": "mako-finder",
      "name": "Finder",
      "exec": "mako-finder.exe",
      "args": []
    },
    {
      "id": "msedge",
      "name": "Microsoft Edge",
      "exec": "msedge.exe",
      "args": []
    }
  ],
  "theme": "dynamic_dark",
  "icon_size": 48.0,
  "max_magnification": 1.75,
  "reserve_appbar": false,
  "replace_taskbar": true
}
```

### `%APPDATA%\MakoShell\finder.json`

Persists Mako Finder preferences and window geometry (current schema version: `1`). Out-of-range geometry values are clamped automatically on load.

| Field | Type | Default | Valid Range / Values |
| --- | --- | --- | --- |
| `version` | `u32` | `1` | Schema version. |
| `theme` | `string` | `"dark"` | `"dark"` or `"light"` (also synced with `dock.json` via IPC). |
| `view_mode` | `string` | `"list"` | `"icons"`, `"list"`, or `"columns"` (Miller columns). |
| `sort_column` | `string` | `"name"` | `"name"`, `"size"`, `"kind"`, or `"modified"`. |
| `sort_order` | `string` | `"asc"` | `"asc"` or `"desc"`. |
| `folders_first` | `bool` | `true` | Keep directories sorted ahead of files. |
| `show_hidden` | `bool` | `false` | Display hidden files and folders. |
| `sidebar_width` | `f32` | `214.0` | Clamped to `168.0..=340.0`. |
| `list_column_widths` | `[f32; 4]` | `[420.0, 96.0, 148.0, 210.0]` | `[Name (160..=1200), Size (64..=240), Kind (84..=320), Date Modified (130..=360)]`. |
| `miller_column_width` | `f32` | `244.0` | Clamped to `180.0..=420.0`. |
| `user_zoom_scale` | `f32` | `1.0` | Clamped to `0.75..=2.0`. |
| `window_rect` | `ScreenRect \| null` | `null` | Last saved `{ x, y, width, height }` in screen coordinates. |

### `%APPDATA%\MakoShell\finder_tags.json`

Stores macOS-style color tags assigned to files and folders (current schema version: `1`). Supported tag colors: `red`, `orange`, `yellow`, `green`, `blue`, `purple`, `gray`.

---

## Environment Variables

| Variable | Component | Description |
| --- | --- | --- |
| `MAKO_PERF_TRACE` | `mako-finder.exe` | Set to `1` to enable monotonic phase performance tracing (see [docs/perf.md](perf.md)). |
| `MAKO_PERF_TRACE_FILE` | `mako-finder.exe` | Output file path for performance trace lines (recommended for release builds with `windows_subsystem = "windows"`). |
| `MAKO_DUMP_MENU_PREVIEW` | `platform-windows` tests | Optional directory path to dump rendered BMP preview strips when running offscreen GPU menu shader tests. |
| `RUSTFLAGS` | Build time | Set to `-C target-feature=+crt-static` for standalone portable Windows `.exe` builds with no VC++ redistributable dependency. |

---

## Logs & System Integration

| Location | Purpose |
| --- | --- |
| `%LOCALAPPDATA%\MakoShell\mako-shell.log` | Diagnostic lifecycle and capture backend logs from `mako-shell.exe`. |
| `%LOCALAPPDATA%\MakoShell\sentinel.log` | UI heartbeat stall warnings (`>= 250 ms`) recorded by `SentinelGuard`. |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | Registry key toggled when enabling or disabling **Start with Windows** from the Dock context menu. |
