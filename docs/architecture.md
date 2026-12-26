# Mako Architecture

Mako is structured as a modular Rust workspace following a **Hexagonal (Ports & Adapters)** architecture. The goal is to keep all domain state, UI physics, layout math, and optical rendering completely platform-agnostic and 100% safe Rust, while isolating Win32, DirectComposition, DXGI, WIC, and OLE interop behind strict crate boundaries.

## Design Principles

1. **Minimal footprint:** Direct Win32/DirectComposition/DXGI bindings via the official `windows` crate—no Electron, WebView2, Chromium, or heavy GPU runtime stacks.
2. **Strict `#![forbid(unsafe_code)]` boundary:** Every pure crate forbids `unsafe` at compile time (verified automatically in CI). Only `platform-windows` and `shell-recovery` contain FFI code, wrapped in RAII guards with `// SAFETY:` justifications.
3. **Event-driven zero-CPU idle:** When springs settle and no animations are running, timers stop and message loops block in `GetMessageW` (~0% idle CPU).
4. **Crash-safe desktop stewardship:** Replacing the Windows taskbar is paired with an out-of-process kernel-wait watchdog (`shell-recovery.exe`) and a global emergency exit hotkey (`Ctrl+Alt+Shift+F11`).

## Workspace Dependency Graph

```mermaid
flowchart TB
    subgraph Safe["Safe Rust (#![forbid(unsafe_code)])"]
        TG["crates/tidal-glass\nCPU optical glass & springs"]

        SC["shell-core\nDock model, policy, theme, config"]
        SI["shell-ipc\nNamed-pipe JSON protocol"]
        SP["shell-ports\nOS abstraction traits"]
        SU["shell-ui\nDock layout, springs, menus"]
        SR["shell-render\nCPU Dock renderer"]

        FC["finder-core\nNav, sort, tags, config"]
        FU["finder-ui\nController, layout, hit-test, scroll"]
        FR["finder-render\nCPU Finder renderer & icon LRU"]
        CC["calc-core\nCalcDecimal, PEMDAS, RPN, programmer, convert"]
        NC["notes-core\nNoteDoc, editor, math, markdown, drawing"]
        MC["media-core\nPlayback, clock, subtitles, prefs"]

        PL["platform-linux\nWayland stub & portable FS"]
        SB["shell-bin (mako-shell.exe)"]
        FB["finder-bin (mako-finder.exe)"]
        CB["calculator-bin (mako-calculator.exe)"]
        NB["notes-bin (mako-notes.exe)"]
        MB["media-bin (mako-media.exe)"]
    end

    subgraph FFI["Isolated Win32 FFI"]
        PW["platform-windows\nWin32, DComp, DXGI, HLSL, OLE, WIC"]
        REC["tools/shell-recovery\nshell-recovery.exe"]
    end

    SP --> SC
    SI --> SC
    SU --> SC
    SU --> TG
    SR --> SC
    SR --> SU
    SR --> TG

    FC --> SC
    FU --> FC
    FU --> SC
    FR --> FC
    FR --> FU
    FR --> SC

    PL --> SC
    PL --> SP
    PW --> SC
    PW --> SI
    PW --> SP
    PW --> SU
    PW --> TG

    SB --> SC
    SB --> SI
    SB --> SP
    SB --> SU
    SB --> SR
    SB -. "cfg(windows)" .-> PW
    SB -. "cfg(not(windows))" .-> PL

    FB --> FC
    FB --> FU
    FB --> FR
    FB --> SC
    FB --> SI
    FB --> SP
    FB -. "cfg(windows)" .-> PW
    FB -. "cfg(not(windows))" .-> PL
```

## Crate Inventory

| Crate | Safety | Responsibility |
| --- | --- | --- |
| `crates/mako-chrome` | `#![forbid(unsafe_code)]` | Canonical marble visual tokens, DPI-scaled geometry, 8-edge resize borders, press/release state machine, and zero-allocation SDF rasterizer. |
| `crates/mako-ui` | `#![forbid(unsafe_code)]` | Single source of truth for the Golden Gate UI design system: Light/Dark `ThemeTokens`, `AccentColor`, unified widgets (`TextField`, `PopupList`, buttons, segmented controls, cards, vertical/horizontal overlay scrollbars), `DampedSpring` / `SmoothScroller` with `MotionPreference::Reduced`, bounded `SymbolAtlas` / `ToolbarIconAtlas`, and SDF helpers. |
| `crates/tidal-glass` | `#![forbid(unsafe_code)]` | Zero-allocation-per-frame CPU optical glass engine (Snell meniscus refraction, Gaussian blur, superellipse SDF, polynomial smooth-min, 1D/2D spring physics) + optional standalone `demo-app`. |
| `shell/shell-core` | `#![forbid(unsafe_code)]` | Pure domain state for Dock, Stacks, Menu Bar, Spotlight, Converter, Clipboard History, HUD, Window Switcher, Window Tiling, Calendar/Timers/Alarms, Appearance, i18n (`en_us`/`pt_br`), and `dock.json` persistence. |
| `shell/shell-ipc` | `#![forbid(unsafe_code)]` | Newline-delimited JSON protocol and named-pipe client helpers connecting Dock ↔ Finder ↔ Settings ↔ Calendar. |
| `shell/shell-ports` | `#![forbid(unsafe_code)]` | Platform traits (`WindowTracker`, `AppLauncher`, `IconProvider`, `BackdropProvider`, `AppBarHost`, `HotkeyHost`, `FilesystemPort`, `FileIconPort`, `FontSourcePort`). |
| `shell/shell-ui` | `#![forbid(unsafe_code)]` | Dock parabolic magnification curve, Menu Bar layout, spring state, hit-testing, and anchor-aware Liquid Glass menu placement. |
| `shell/shell-render` | `#![forbid(unsafe_code)]` | `SceneRenderer` trait and `TidalGlassDockRenderer` CPU fallback renderer. |
| `shell/finder-core` | `#![forbid(unsafe_code)]` | Pure Finder state (tabs, scroll-restoring history, breadcrumbs, Go to Folder, Undo/Redo, Batch Rename, Miller columns, Quick Look state, color tags, `finder.json`). |
| `shell/finder-ui` | `#![forbid(unsafe_code)]` | Finder input controller, geometry layout (Path Bar, Preview Inspector, modals), hit-testing, dirty-region tracking, and smooth scroll physics. |
| `shell/finder-render` | `#![forbid(unsafe_code)]` | CPU BGRA Finder renderer, shared `quick_look` preview helpers (reused by Finder and Desktop), procedural icons, zero-dependency syntax highlighter, thumbnail framing, text layout (`fontdue`), and `IconLruCache`. |
| `shell/platform-windows` | Win32 FFI (RAII) | Win32 windows, single `MakoAppWindow` host (Settings, Calendar, Activity, Quick Look), modular `glass_panels/` popovers and dialogs, DirectComposition/D3D11 glass shaders (`dock_glass.hlsl`, `menu_bar_glass.hlsl`, `menu_glass.hlsl`), DWM shared visual & DXGI capture, WIC/WinRT PDF & SMTC media, clipboard listener, tray proxy, and Finder/Desktop hosts. |
| `shell/platform-linux` | `#![forbid(unsafe_code)]` | Wayland/Linux stub implementing `shell-ports` (including portable `std::fs` directory listing) to enforce OS-agnostic core boundaries in CI. |
| `shell/shell-bin` | `#![forbid(unsafe_code)]` | `mako-shell.exe` entry point (Dock, Menu Bar, Spotlight, HUD, Switcher, Tiling, Welcome dialog, `SentinelGuard`). |
| `shell/finder-bin` | `#![forbid(unsafe_code)]` | `mako-finder.exe` entry point + async FS, icon, thumbnail, path-completion, and Quick Look workers. |
| `shell/settings-bin` | `#![forbid(unsafe_code)]` | `mako-settings.exe` single-instance native Settings application. |
| `shell/calendar-bin` | `#![forbid(unsafe_code)]` | `mako-calendar.exe` single-instance native Calendar, Timers, Alarms, Stopwatch, and World Clock application. |
| `shell/activity-bin` | `#![forbid(unsafe_code)]` | `mako-activity.exe` single-instance native Activity Monitor application. |
| `shell/desktop-bin` | `#![forbid(unsafe_code)]` | `mako-desktop.exe`, started by the Dock while *Settings → Desktop* is on; it also starts itself again for Quick Look, properties and Windows' own menu. |
| `shell/desktop-ui` | `#![forbid(unsafe_code)]` | The desktop in place of Explorer's: grid and places, Stacks, selection, rename, menus, and a CPU scene that draws only what changed. |
| `shell/space-core` | `#![forbid(unsafe_code)]` | Pure domain model, Launch Library 2 parser, countdown formatting, filtering, navigation history, and disk cache store for Mako Space. |
| `shell/space-bin` | `#![forbid(unsafe_code)]` | `mako-space.exe` single-instance native Mako Space application. |
| `shell/calc-core` | `#![forbid(unsafe_code)]` | Pure domain model for Mako Calculator (24 B `CalcDecimal`, PEMDAS/`%`, Scientific + `Rand`, 32-slot RPN stack, 64-bit Programmer + ASCII/Unicode, 15-category Converter state, 200-entry History, preferences). |
| `shell/calculator-bin` | `#![forbid(unsafe_code)]` | `mako-calculator.exe` single-instance native Mako Calculator (zero-D3D11 layered host, `\\.\pipe\mako-calculator-<user>`). |
| `shell/notes-core` | `#![forbid(unsafe_code)]` | Pure domain model for Mako Notes (`NoteDoc`, rich blocks, undo/redo, `#tags`, `>>` links, Smart Folders, grouping, Markdown codec, Math Notes, vector drawing). |
| `shell/notes-bin` | `#![forbid(unsafe_code)]` | `mako-notes.exe` single-instance native Mako Notes application (SQLite WAL + FTS5, SHA-256 attachments, 9-tool Markup, WaveIn/WaveOut audio, CNG BCrypt Locked Notes, `\\.\pipe\mako-notes-<user>`). |
| `shell/media-core` | `#![forbid(unsafe_code)]` | Pure domain model for Mako Media (`PlaybackSession`, `MasterClock`, `FrameScheduler`, `Playlist`, `MediaPreferences`, `ScrubPreviewState`, SRT/WebVTT/ASS subtitle parsers, color/HDR descriptors). |
| `shell/media-bin` | `#![forbid(unsafe_code)]` | `mako-media.exe` single-instance native Mako Media player (`D3D11VA` zero-copy video + HLSL HDR tone mapping, WASAPI + WSOLA/Rubato audio, WinRT SMTC, `\\.\pipe\mako-media-<user>`). |
| `shell/sonari-bin` | `#![forbid(unsafe_code)]` | `mako-sonari.exe` entry point for Sonari, Mako's WebView2 web browser. |
| `shell/ctl-bin` | `#![forbid(unsafe_code)]` | `mako-ctl.exe`: turns what is typed into a command of the closed list in `shell_ipc::control`, and prints the answer as JSON. |
| `tools/shell-recovery` | Win32 FFI (minimal) | Zero-shell-dependency standalone recovery tool and kernel-wait crash failsafe watchdog (`shell-recovery.exe`). |

## Rendering & Backdrop Pipelines

### Mako Dock (`mako-shell.exe`)

- **GPU DirectComposition Path (primary on Windows 10/11):**
  - Uses DirectComposition + D3D11 premultiplied swap chains and `dock_glass.hlsl` for live optical refraction, specular bevel highlights, adaptive luminance metering, and mipmapped GPU foreground icons.
  - **Live Backdrop Capture:** On supported Windows 11 builds, captures the live desktop through DWM's shared backdrop visual (`WDA_NONE` so external capture tools like OBS or Snipping Tool still see the Dock, while excluding the Dock from its own backdrop). On systems where this path is unavailable, automatically falls back to DXGI Desktop Duplication (`IDXGIOutputDuplication` with `WDA_EXCLUDEFROMCAPTURE`).
- **Liquid Glass Menus (`glass_menu` / `menu_glass.hlsl`):**
  - Context menus and hover submenus render via D3D11/DirectComposition with concentric squircle radii, spring morph animations, WCAG-checked adaptive contrast, and anchor-aware screen-edge flipping (`shell-ui::glass_menu`).
- **CPU Fallback Path:**
  - `TidalGlassDockRenderer` (`shell-render` + `tidal-glass`) renders into a reusable 32-bit `DIBSection` presented via `UpdateLayeredWindow`.

### Mako Finder (`mako-finder.exe`)

- **Hybrid Glass + Dirty-Rect CPU Rendering:**
  - Sidebar and toolbar integrate real Tidal Glass `HostBackdrop` surfaces via DirectComposition.
  - File lists, icon grids, Miller columns, and preview panes render via `FinderRenderer` into a BGRA framebuffer with dirty-region `BitBlt` presentation for fast, low-memory updates even in large directories.
- **Asynchronous Worker Architecture:**
  - Dedicated background threads handle directory enumeration / file operations (`mako-finder-fs`), Win32 Shell icon extraction (`mako-finder-icons`), image/PDF thumbnail decoding, and Quick Look previews without blocking the UI thread.
  - See [docs/perf.md](perf.md) for phase-level latency instrumentation.

### Mako Media (`mako-media.exe`)

- **Hardware-Accelerated Video Surface (`SwapChainLayer` + `video_present.hlsl`):**
  - Renders decoded video on a DXGI flip-model swapchain attached below Mako's translucent Liquid Glass UI overlay (`WDA_NONE`, zero DWM injection).
  - Supports zero-copy `D3D11VA` hardware surfaces (NV12/P010) and software YUV upload, BT.601/BT.709/BT.2020 matrices, and PQ/HLG HDR-to-SDR tone mapping, with automatic per-stream software fallback.
- **Audio & OS Ecosystem:**
  - Lock-free SPSC ring buffer feeding an event-driven WASAPI output sink with live default-device hot-swap (`DefaultRenderDeviceWatch`), drift resampling (`rubato`), and pitch-preserving playback speed (`wsola`).
  - Publishes live Now Playing state, metadata, and timeline over WinRT SMTC (`ISystemMediaTransportControlsInterop`) so Windows Lock Screen, media keys, Mako Dynamic Island, Control Center, and Menu Bar stay in sync bidirectionally.
  - Registers per-user (`HKCU`) Windows *Open With* and *Default Apps* capabilities from *Settings → Default Apps* without requiring administrator privileges.

### Mako Calculator (`mako-calculator.exe`)

- **Ultra-Light Zero-D3D11 Layered Host (`platform-windows/src/calculator/layered_host.rs`):**
  - Renders directly into an in-place 32-bit `DIBSection` via `mako_ui::Canvas` and presents dirty rectangles with `UpdateLayeredWindowIndirect` (`WDA_NONE`, integrated 20 DIP shadow, zero `SettingsShadow` HWND).
  - Makes zero runtime calls to `D3D11CreateDevice`, `ID2D1Factory`, `OleInitialize`, or WinRT composition (even though static PE imports from shared `platform-windows` map those system DLLs unused), and paces frames via a single `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` timer on the UI thread with zero-polling deadline scheduling for hover tooltips.
  - Drops the DIB surface and trims working set automatically after 2 s idle or immediately on minimize, settling into blocking `GetMessageW` at ~0.0% idle CPU/GPU.
  - Uses `TextCacheBudget::COMPACT` (zero emoji atlas, lazy `FontFace::Mono` loaded strictly inside Programmer mode) and keeps all 15 Converter categories / 53 fiat currencies in `.rdata` `const` tables, spawning an ephemeral WinHTTP thread only when Currency mode needs a refresh beyond the 6 h atomic cache (`calculator-rates.json`).
- **Ecosystem Integration:**
  - Single-instance IPC over `\\.\pipe\mako-calculator-<user>` (`Focus`, `OpenExpression` capped at 160 bytes with control-char rejection, `SetMode`, `AppearanceChanged`, `Close`).
  - Publishes its native menu bar (`File`/`Edit`/`View`/`Window`/`Help`) via `Mako.AppMenu`, opens expressions in Mako Notes via `NotesMessage::CreateQuickNote`, appears in Spotlight with a direct *Open in Calculator* action, supports opt-in `VK_LAUNCH_APP2` interception in *Settings → Default Apps*, and exposes `calculator open|close` on `mako-ctl`'s closed command list.

## Dock ↔ Finder IPC (`shell-ipc`)

`mako-shell.exe` and `mako-finder.exe` run as independent processes and communicate over per-user Windows named pipes using newline-delimited JSON:

- **Finder pipe:** `\\.\pipe\mako-finder-<sanitized_user>`
- **Dock pipe:** `\\.\pipe\mako-dock-<sanitized_user>`, heard only from programs in Mako's own folder ([NOTES.md](../NOTES.md) has what guards it)
- **The other apps' pipes:** `\\.\pipe\mako-{settings,calendar,calculator,notes,activity,space,media,desktop}-<sanitized_user>`. All of these are served by the same guarded listener; Settings and the desktop hear only programs in Mako's own folder.
- **Control pipe:** `\\.\pipe\mako-control-<sanitized_user>-<session>`, for `mako-ctl` only, and only while *Settings → General → Let tools control Mako* is on. The server is `platform-windows/src/control/`; [NOTES.md](../NOTES.md) has what guards it.

| Direction | Message Type | Purpose |
| --- | --- | --- |
| Dock / Secondary Finder → Finder | `open_at { path }` | Focus existing Finder instance and open a folder |
| Dock → Finder | `theme_changed { mode }` | Synchronize dark/light theme changes globally |
| Dock → Finder | `focus_window` | Bring the primary Finder window to the foreground |
| Dock → Finder | `ping` | Liveness check (expects `pong`) |
| Finder → Dock | `window_state_changed { hwnd, focused, rect }` | Report Finder window state to the Dock |
| Finder → Dock | `theme_changed { mode }` | Sync theme changes triggered from Finder back to the Dock |
| Finder → Dock | `pong` | Reply to `ping` |

## Reliability, Watchdogs & Recovery

1. **Crash-Safe Taskbar Watchdog (`shell-recovery.exe --watch-pid <pid>`):**
   - Spawned automatically when taskbar replacement is active.
   - Trims its working set and blocks inside the Windows kernel via `WaitForSingleObject(proc_handle, INFINITE)` at 0% CPU.
   - Immediately unhides `Shell_TrayWnd` and all `Shell_SecondaryTrayWnd` windows and restores `SPI_SETWORKAREA` the instant `mako-shell.exe` exits—even after a crash or Task Manager termination.
2. **Emergency Hotkey (`Ctrl+Alt+Shift+F11`):**
   - Registered via Win32 `RegisterHotKey` so the user can cleanly exit `mako-shell.exe` and restore the native taskbar from anywhere.
3. **UI Stall Watchdog (`SentinelGuard`):**
   - A lightweight background thread (`mako-sentinel`) checks UI heartbeat every 125 ms and logs any stall `>= 250 ms` to `%LOCALAPPDATA%\MakoShell\sentinel.log` without disrupting execution.

## Unified UI System & Guardrails

- **Single Widget & Motion Source (`crates/mako-ui`):** All native apps (Settings, Calendar, Activity Monitor, Finder, Desktop) share `ThemeTokens`, `TextField`, `PopupList`, `draw_button`, `draw_segmented`, `draw_overlay_scrollbar(_horizontal)`, `DampedSpring`, `SmoothScroller`, and bounded glyph atlases (`SymbolAtlas`, `ToolbarIconAtlas`), honoring `MotionPreference::Reduced` and settling to 0% idle GPU/CPU.
- **Single Native Window Host (`MakoAppWindow`):** Settings, Calendar, Activity Monitor, and Desktop Quick Look all run on `platform-windows::MakoAppWindow` with `mako-chrome` traffic lights, DPI awareness, and live theme updates.
- **Semantic Popover Split:** Context and action menus use the native DirectComposition `glass_menu` popup, while in-sheet value pickers use `mako_ui::widgets::popup::PopupList`.
- **Modular Shell Panels (`glass_panels/`):** Top-bar popovers and modal dialogs are split by SRP into `glass_panels/{mod, host, canvas, motion, battery, network, clock, agenda, now_playing, spotlight, dialogs, tray, tests}.rs`, sharing `platform-windows::app_kit::damage::Damage` with Settings/Activity for dirty-rect painting.
- **Automated Guardrails (`shell-core/tests/`):** `no_loose_text.rs` scans 44 UI files/directories (including `sonari` and `glass_panels/`) to fail CI if user-facing text bypasses `shell_core::i18n`. `architecture_gates.rs` enforces non-injection (no removed decorator symbols), zero raw `MessageBoxW` dialogs, centralized `GetKeyState`, full `#![forbid(unsafe_code)]` classification, and CI binary build coverage.
