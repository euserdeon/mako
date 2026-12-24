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
| `--welcome` | Open the Liquid Glass Welcome dialog on launch even if onboarding was already completed. |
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
| `--restore-desktop-icons` | Show Explorer's desktop icons again (hidden while `mako-desktop.exe` runs), unless the user hid them in Explorer itself. |

---

## Configuration Files

All persistent user configuration is stored in `%APPDATA%\MakoShell\` and created automatically with defaults on first launch.

### `%APPDATA%\MakoShell\dock.json`

Persists Dock pins, Stacks, Menu Bar, Spotlight, HUD, Switcher, Tiling, Wallpaper, and Liquid Glass appearance preferences (current schema version: `7`). Every newly added field uses `#[serde(default)]` so older config files load seamlessly.

| Field | Type | Default | Description |
| --- | --- | --- | --- |
| `version` | `u32` | `7` | Schema version (older versions are migrated automatically on load). |
| `pinned` | `PinnedApp[]` | Finder, Edge, Calendar, Notepad, PowerShell, Calculator | Ordered list of pinned applications (`{ id, name, exec, args }`). |
| `stacks` | `PinnedStack[]` | `[]` | User-pinned folder Stacks shown before Trash (`{ id, path, label, sort_by, display_as, view_as }`). |
| `show_trash` | `bool` | `true` | Show the Recycle Bin icon in the right-hand Dock section. |
| `theme` | `string` | `"light"` | One of `"light"`, `"dark"`, `"dynamic_light"`, `"dynamic_dark"`. |
| `system_appearance` | `string \| null` | `"auto"` | Interface theme (`"light"`, `"dark"`, `"auto"`). |
| `accent_color` | `string` | `"multicolor"` | Accent tint (`"multicolor"`, `"blue"`, `"purple"`, `"pink"`, `"red"`, `"orange"`, `"yellow"`, `"green"`, `"graphite"`). |
| `liquid_glass` | `GlassProfile \| null` | Tahoe preset | Live optical parameters (tint, blur, saturation, refraction, bevel, dispersion, rim, shadow). |
| `icon_size` | `f32` | `48.0` | Base Dock icon size in DIPs. |
| `max_magnification` | `f32` | `1.75` | Peak hover magnification multiplier. |
| `edge_gap` | `f32` | `8.0` | How far from its edge of the screen the Dock floats, `0` to `72` points. |
| `replace_taskbar` | `bool` | `true` | Hide the native Windows taskbar while Mako Dock is running. |
| `menu_bar` | `MenuBarConfig` | enabled | Top menu bar visibility, its `look` (`style`, `shape`, `background`, `tone`, `opacity`, `blur`, `tint`), when it hides (`auto_hide_fullscreen`, `hide`, `reveal_delay_ms`), language (`en_us`/`pt_br`/`auto`), live pill, Now Playing pill, tray display mode, Spotlight hotkey & categories (`quick_actions`, `open_windows`, `clipboard_history`). |
| `desktop` | `object` | off | The macOS-style desktop (*Settings → Desktop*): `enabled`, `use_stacks`, `stack_by`, `sort_by`, `icon_size` (16 to 128), `grid_spacing` (0 to 1), `text_size` (10 to 16), `label_right`, `item_info`, `icon_preview`, `show_hard_disks`, `show_external_disks`, `show_optical_disks`, `show_servers`, `click_reveals`. |
| `pinned_tray_items` | `string[]` | `[]` | Normalized tray app keys pinned directly onto the Menu Bar. |
| `show_system_hud` | `bool` | `true` | Floating Liquid Glass Volume/Mute/Brightness HUD. |
| `show_media_hud` | `bool` | `true` | Floating Liquid Glass Media Track change HUD. |
| `show_window_switcher` | `bool` | `true` | Replace `Alt+Tab` with Mako's Liquid Glass Window Switcher. |
| `defaults` | `object` | see below | Which Windows apps and shortcuts Mako takes the place of (*Settings → Default Apps*). |
| `clipboard` | `object` | see below | The clipboard history of `Win+V` (*Settings → Default Apps → Clipboard*). |
| `launcher_key` | `bool` | `true` | A tap of the Windows key opens Mako's launcher out of the Dock in place of Start (`Ctrl+Esc` still opens Start). |
| `launcher` | `object` | see below | What the launcher shows (*Settings → Launcher*). |
| `island` | `object` | see below | The island at the top of the display (*Settings → Dynamic Island*). |
| `show_window_tiling` | `bool` | `true` | Global `Ctrl+Alt` window tiling hotkeys & glass snap preview. |
| `dynamic_wallpaper` | `bool` | `false` | Automatically swap desktop wallpaper on Light/Dark changes (`light_wallpaper` / `dark_wallpaper`). |
| `onboarding_completed` | `bool` | `false` (fresh) / `true` (legacy) | Whether the first-run Liquid Glass Welcome dialog has been completed. |

The `defaults` object:

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `finder_win_e` | `bool` | `false` | `Win+E` opens Mako Finder. |
| `finder_for_mako_folders` | `bool` | `true` | Folders opened from Mako open in Mako Finder. |
| `activity_ctrl_shift_esc` | `bool` | `false` | `Ctrl+Shift+Esc` opens Mako's Activity Monitor. |
| `emoji_win_dot` | `bool` | `true` | `Win+.` opens Mako's emojis. Windows' own stay at `Win+;`. |
| `emoji_noto` | `bool` | `true` | The emojis are Google's 3D ones, once they are downloaded. |

The `clipboard` object:

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `win_v` | `bool` | `true` | `Win+V` opens Mako's clipboard history. Off, the key is Windows' again and Mako keeps nothing. |
| `keep` | `string` | `week` | For how long a copy is kept: `half_hour`, `eight_hours`, `day`, `week` or `month`. What is pinned stays. |
| `across_restarts` | `bool` | `true` | The history outlives a restart, in encrypted files. Off, it is only in memory. |

The `launcher` object:

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `style` | `string` | `classic` | How it looks: `classic`, `bar` (everything in one row on top), `sidebar`, or by itself in the middle of the display, away from the Dock: `spotlight` (a bar that grows with what it finds) and `tahoe` (opens on the apps). These two have no column, account or power button, and one size. |
| `tabs` | 5 × `string` or `null` | `home`, `apps`, `files`, `actions`, `null` | Its tabs in order (also `clipboard`); it opens on the first. |
| `cards` | 5 × `string` or `null` | `clock`, `music`, `controls` | The side column's cards from the top (also `upcoming`, `levels`). Those with no room are left out, from the last. |
| `show_column` | `bool` | `true` | Whether there is a side column. |
| `show_most_used`, `show_recent_files` | `bool` | `true` | The two halves of the `home` tab; one always stays. |
| `show_power` | `bool` | `true` | The power button. |
| `size` | `string` | `standard` | `compact`, `standard` or `large`. |
| `blur_dynamic` | `bool` | `true` | Blur what is behind its glass as the Dock's does, and more the busier it is. |
| `blur` | `number` | `0.2` | With `blur_dynamic` off: how blurred it is, `0` (clear) to `1`. |
| `blur_around` | `bool` | `false` | Blur the rest of the display too while it is open, behind the Dock included. |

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

The `island` object:

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | `bool` | `false` | Whether it is there at all. |
| `look` | `string` | `"black"` | `"black"` or `"glass"` (the Dock's Liquid Glass). |
| `shape` | `string` | `"notch"` | `"notch"` (out of the top edge) or `"pill"` (on its own, below it). |
| `idle` | `string` | `"hidden"` | With nothing going on: `"hidden"`, `"small"`, `"clock"` or `"system"`. |
| `hide` | `string` | `"full_screen"` | When it is away: `"never"`, `"full_screen"`, `"with_window"` (with a window under it too) or `"always"`. It comes with news and, but for full screen, with the pointer at the edge. |
| `display` | `string` | `"main"` | `"main"` or `"pointer"` (the display the pointer is on). |
| `opening` | `string` | `"click"` | What opens it all the way: `"click"` or `"hover"`. |
| `size` | `number` | `100` | In hundredths of its own size, `85` to `135`. |
| `corners` | `number` | `100` | How round it is, `30` to `130`. |
| `bounce` | `number` | `60` | How much it overshoots as it moves, `0` to `100`. |
| `cover_color` | `bool` | `true` | Its moving bars take the colour of the cover of what plays. |
| `over_full_screen` | `bool` | `true` | Volume and brightness show over an app in full screen too. |
| `lyrics` | `bool` | `false` | The words of the song under what plays. Mako then asks [lrclib.net](https://lrclib.net) for them, which gets the name and the artist of what plays; nothing is asked while it is off. |
| `lyrics_small` | `bool` | `false` | The line that is sung shows in the small island too. |
| `lyrics_sooner` | `number` | `20` | How much sooner the words are sung, in tenths of a second, `0` (2 s later) to `40` (2 s sooner). |
| `music`, `notices`, `levels`, `timers`, `clipboard`, `files`, `system` | `bool` | `true` | What it shows. |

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
| `show_path_bar` | `bool` | `true` | Display the clickable breadcrumb Path Bar above the status bar (`Ctrl+Shift+P`). |
| `show_preview_pane` | `bool` | `false` | Display the collapsible right-hand Preview / Inspector pane (`Ctrl+Shift+I`). |
| `pinned_favorites` | `PathBuf[]` | `[]` | Custom user-pinned folders shown in the Sidebar Favorites section. |
| `sidebar_width` | `f32` | `214.0` | Clamped to `168.0..=340.0`. |
| `list_column_widths` | `[f32; 4]` | `[420.0, 96.0, 148.0, 210.0]` | `[Name (160..=1200), Size (64..=240), Kind (84..=320), Date Modified (130..=360)]`. |
| `miller_column_width` | `f32` | `244.0` | Clamped to `180.0..=420.0`. |
| `user_zoom_scale` | `f32` | `1.0` | Clamped to `0.75..=2.0`. |
| `window_rect` | `ScreenRect \| null` | `null` | Last saved `{ x, y, width, height }` in screen coordinates. |

### `%APPDATA%\MakoShell\finder_tags.json`

Stores macOS-style color tags assigned to files and folders (current schema version: `1`). Supported tag colors: `red`, `orange`, `yellow`, `green`, `blue`, `purple`, `gray`.

---

### `%APPDATA%\MakoShell\emoji.json`

What the emoji picker remembers: the last emojis used (`recent`, up to 30) and the skin tone last chosen for each (`tones`). Google's 3D ones, when downloaded, are one file in `%LOCALAPPDATA%\MakoShell\emoji\`.

### `%LOCALAPPDATA%\MakoShell\clipboard\`

What was copied, for `Win+V`: one list and the files of each copy, all encrypted by Windows (DPAPI) for this account, 256 MB at most. What a password manager marks as secret is never in it. The folder is emptied when `win_v` or `across_restarts` is turned off.

### `%APPDATA%\MakoShell\desktop.json`

Where each item of the desktop was put, by its path: the display, and how far it is from the top right corner of what the display leaves free. Explorer's own icon positions are never read or changed.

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
| `%APPDATA%\MakoShell\capture.log` | What the desktop captures, the glass surfaces and the window animations do. |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | Registry key toggled when enabling or disabling **Start with Windows** from the Dock context menu. |

A log that reaches 1 MB is renamed to `<name>.log.old`, replacing the one before, and starts again.
