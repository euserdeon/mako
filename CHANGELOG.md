# Changelog

All notable changes to **Mako** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/2.0.0.html).

## [Unreleased]

### Added

- **Apps left behind for long come forward with their motion:** picked in the launcher or Spotlight too, where a running app is brought forward rather than started again; and the Dock's glass shows them at once when they come forward by themselves.
- **The Dock's glass follows a window dragged under it** while it is dragged, not only once it is let go, and shows what is there when the Dock comes back from hiding.
- **The player:** it shows the cover of the song that plays, not of the one before, and in Control Center and Now Playing its glass is of the cover's colour as in the launcher.
- **Behind the glass:** what is there is looked at once more after switching apps, so the Dock does not go on showing the app before; light text has no dark halo over dark glass.
- **The Dock can float further from its edge:** *Settings → Desktop & Dock → Distance from Edge*, on any side, live; maximized windows, the launcher and the volume HUD keep clear of it.
- **The menu bar has Mako's two eyes** in place of the whole logo.
- **Mako's own logo** on the menu bar, in *About Mako* (with a dark version) and as the icon of `mako-shell.exe`.
- **`Alt+Tab`:** drawn with the Dock's own glass and border, larger icons, the app's name under the panel, and a drop of glass that follows the choice. The pointer picks too, once it moves.
- **Menus, Control Center and Spotlight** are the Dock's glass at any setting.
- **Menu bar:** each display shows the app in front on it, not the one in focus on another, and its text stays readable over the bar's own frost.
- **Genie:** the window fades into the Dock's glass as it opens and out of it as it minimizes, instead of cutting in at the end.
- **Finder:** new line icons in the sidebar, in the accent colour.
- **Screen capture:** restarting it (a display change, a lost device) no longer crashes the shell.
- **Onboarding, Shortcuts & Distribution (Phase F):**
  - First-run Liquid Glass Welcome dialog (`show_welcome_dialog`, `DockConfig::onboarding_completed`, `--welcome` CLI flag, Help → *Welcome to Mako…*) with zero interruption to legacy configs and 0% GPU at idle.
  - Updated *Mako Keyboard Shortcuts* guide displaying live Spotlight hotkey, Window Switcher, Window Tiling, Finder Pro, and Emergency Recovery shortcuts.
  - Portable Windows x64 release packaging script (`scripts/package-release.ps1` with `-StaticCrt` and `SHA256SUMS.txt`), Inno Setup installer script (`installer/mako.iss`), and automated GitHub Release workflow (`.github/workflows/release.yml`).
  - Expanded CI `#![forbid(unsafe_code)]` boundary checks to all 17 safe crates and Windows build verification to all 5 core executables.
- **Finder Pro (`mako-finder.exe`, Phase E):**
  - Interactive Breadcrumb Path Bar (`Ctrl+Shift+P`) with ancestor click navigation, middle-click open in new tab, right-click context menu, drag-and-drop onto ancestor segments, and narrow-window truncation.
  - Liquid Glass *Go to Folder…* modal (`Ctrl+Shift+G` / `Ctrl+L`) with `~` / `%ENV%` expansion, async live subdirectory suggestions (`Tab` completion), clipboard paste (`Ctrl+V`), and inline validation.
  - Back/Forward vertical scroll position restoration plus `Ctrl+[` / `Ctrl+]` and keyboard Browser Back/Forward shortcuts.
  - Bounded Undo/Redo file operation history (`Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y`) for Rename, Batch Rename, Move, Create Folder, and Duplicate.
  - Collision-free macOS-style *Duplicate* (`Ctrl+D`), *Copy Path* (`Ctrl+Alt+C`), and multi-item *Batch Rename* sheet (`F2` with *Replace Text*, *Add Text*, and *Format* modes, live Example preview, and collision detection).
  - Collapsible right-hand Preview / Inspector pane (`Ctrl+Shift+I`) across List and Icon views with interactive 7-color macOS Tag swatches, metadata table, 2×2 Quick Actions, and multi-selection summary.
  - Quick Look Pro (`Space`) with zero-dependency Xcode-inspired Light/Dark syntax highlighting + line-number gutter, WinRT multi-page PDF navigation (`←`/`→`), image dimensions footer, and header *Copy Path* action.
  - Custom Pinned Sidebar Favorites (*Add to Sidebar* / *Remove from Sidebar*) persisted in `finder.json`.
- **Complete Settings (`mako-settings.exe`, Phase D):**
  - Live bilingual sidebar search (`Ctrl+F`) jumping directly to pages and focusing matching controls with Back/Forward history.
  - Complete *General* pane: Start at Login (pointing at `mako-shell.exe`), live Replace Taskbar toggle via IPC, JSON glass/settings profile Export & Import, and `shell-recovery.exe` watchdog status badge.
  - Dedicated *Spotlight* pane (live global hotkey switcher + category toggles) and *Wallpaper* pane (live miniature desktop preview, wallpaper picker, screen fit modes via `IDesktopWallpaper`, and dynamic Light/Dark wallpaper pair sync).
- **Spotlight Power-User & Menu Bar Media (Phase C):**
  - Offline unit and currency converter (`30 c to f`, `5 km para mi`, `100 usd em brl`) and open-window switcher inside Spotlight.
  - Event-driven in-memory Clipboard History (`AddClipboardFormatListener` / `WM_CLIPBOARDUPDATE`, 0% idle CPU) searchable via `clip` / fuzzy matching with quick clear action.
  - Interactive Menu Bar *Now Playing* pill (SDF audio bars + SMTC `MediaWatcher` with zero polling), Liquid Glass popover with album art & playback controls, right-click quick Play/Pause, and Settings toggles.
- **Window Management, System Tray & Live Menu Bar (Phases A–B):**
  - Dock Folder Stacks (Fan/Grid/List popovers, sorting, drag-and-drop), Trash live badge & Empty Trash, and Recents section.
  - Floating Liquid Glass System HUD (Volume/Mute/Brightness/Media track changes), Liquid Glass `Alt+Tab` Window Switcher, and global `Ctrl+Alt` Window Tiling with snap preview overlay.
  - Event-driven `Shell_TrayWnd` System Tray proxy with pinned bar icons and Liquid Glass overflow popover.
  - Live Menu Bar Timer/Agenda pill & popover synchronized with `mako-calendar.exe` and Spotlight quick timer/alarm/event creation.
- **Internationalization (`shell-core::i18n`):**
  - Full EN-US and PT-BR localization across Shell, Menu Bar, Spotlight, Settings, Finder, and Calendar enforced by compile-time catalog checks and `no_loose_text`.
- **CI/CD, Security & Docs:**
  - GitHub Actions CI, weekly `cargo-deny` / `cargo-audit` security workflow, Dependabot, issue/PR templates, and full technical documentation (`docs/architecture.md`, `docs/configuration.md`, `docs/troubleshooting.md`, `docs/manual-tests.md`).

### Licensing

- Licensed workspace under GNU General Public License v3.0 (`GPL-3.0-only`).
