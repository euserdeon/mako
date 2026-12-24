# Mako Finder — Manual Test Procedures

## External OLE Drag-Out (Finder -> External Apps)

### Prerequisites
1. Build and run Mako Finder:
   ```powershell
   cargo run --release -p finder-bin
   ```
2. Open a folder containing test files (e.g., a `.txt` file and an image).
3. Open target apps side-by-side: Windows Explorer (a scratch folder), VS Code (or Notepad++), and a browser window with a file drop zone.

### Test Cases

1. **Single file move to Windows Explorer**
   - Press and hold Left Mouse Button on a file in Finder.
   - Drag inside the Finder window first: verify the internal drag ghost appears.
   - Continue dragging past the Finder window boundary into Windows Explorer:
     - Verify the internal drag ghost and drop-target highlights immediately vanish.
     - Verify the OS drag cursor appears over Explorer.
     - Release over Explorer and confirm the file is transferred.

2. **Copy mode with `Ctrl` held**
   - Hold `Ctrl` while dragging a file out of Finder into Explorer.
   - Verify the OS cursor displays the `+` (Copy) badge (`Preferred DropEffect = DROPEFFECT_COPY`) and the source file remains in the original folder after dropping.

3. **Multiple files drag-out**
   - Select 2+ files with `Ctrl+Click` or `Shift+Click`.
   - Drag out of Finder into Explorer or a browser upload area.
   - Verify all selected paths are received via `CF_HDROP`.

4. **Single file drag into editor (VS Code)**
   - Drag a single text/source file out of Finder into an open VS Code window or text editor drop area.
   - Verify it opens cleanly (`CF_HDROP` + `CF_UNICODETEXT` fallback).

5. **Cancel with `Esc`**
   - Drag a file out of Finder and press `Esc` before releasing the mouse button.
   - Verify `DoDragDrop` cancels cleanly without moving/copying files and Finder stays responsive.

---

## Standardized Window Chrome & Marbles (`mako-chrome` + `MakoAppWindow`)

1. **Press & release-to-confirm semantics**
   - Hover the top-left marbles in Mako Finder: verify all 3 glyphs appear (`×`, `−`, `⤢` / `+` when holding `Alt`).
   - Press Left Mouse Button on Close (red), hold, drag outside the button, and release: verify the window stays open.
   - Press and release inside Minimize / Maximize / Close: verify each action triggers cleanly on release.
2. **Focus & Maximize states**
   - Click another window: verify the 3 marbles switch to the neutral unfocused tone.
   - Double-click empty toolbar drag area: verify maximize/restore toggles and the green glyph switches between expand (`⤢`) and restore (`⤡`).
   - Verify 8-edge resize cursors work when restored and are disabled when maximized.

---

## Finder Pro (`mako-finder.exe`)

1. **Path Bar & Go to Folder (`Ctrl+Shift+P`, `Ctrl+Shift+G` / `Ctrl+L`)**:
   - Verify clickable breadcrumb segments navigate up, middle-clicking opens a new tab, right-clicking opens the segment menu, and dragging a file onto a parent breadcrumb moves it into that folder.
   - Press `Ctrl+Shift+G`, type `~\Do`, press `Tab` to autocomplete, and `Enter` to navigate. Verify Back/Forward (`Alt+Left/Right`, `Ctrl+[/]`, mouse side buttons) restores previous scroll position.
2. **Undo/Redo, Duplicate & Batch Rename (`Ctrl+Z`/`Ctrl+Y`, `Ctrl+D`, `F2`)**:
   - Duplicate a file with `Ctrl+D` (`name copy.ext`), press `Ctrl+Z` to undo safely to Recycle Bin, and `Ctrl+Y` to redo.
   - Select 2+ files, press `F2`, test *Replace Text*, *Add Text*, and *Format* modes with live Example preview, apply, and verify `Ctrl+Z` reverts all names cleanly.
3. **Preview Inspector, Quick Look Pro & Pinned Favorites (`Ctrl+Shift+I`, `Space`)**:
   - Press `Ctrl+Shift+I` to toggle the Preview Inspector in List and Icon views; click color tag dots and Quick Actions (*Quick Look*, *Open*, *Copy Path*, *Reveal*/*Terminal*), and select 2+ items to confirm multi-selection summary.
   - Press `Space` on a `.rs`/`.ts`/`.py` file to verify syntax highlighting + line numbers (scroll with `↑`/`↓`/`PageUp`/`PageDown`), on a multi-page `.pdf` to step pages with `↑`/`↓`/`PageUp`/`PageDown`, and switch files with `←`/`→`.
   - Right-click a folder -> *Add to Sidebar*, restart Finder to verify persistence, then right-click the pinned Favorite -> *Remove from Sidebar*.

---

## Shell, Spotlight Pro, Settings & Onboarding (`mako-shell.exe`, `mako-settings.exe`)

1. **First-Run Welcome & Shortcuts**:
   - Launch `mako-shell.exe --welcome` and verify Light/Dark legibility, `Tab`/`Enter`/`Esc` navigation, *Open Settings* button, and 0% idle GPU.
   - Open Help -> *Mako Shortcuts* and verify the live Spotlight hotkey and complete shortcut table fit cleanly.
2. **Spotlight Pro & Menu Bar Now Playing**:
   - Press `Alt+Space` and test unit/currency conversion (`30 c to f`, `100 usd em brl`), open window search, and `clip` clipboard history after copying text with `Ctrl+C`.
   - Copy a text, a picture and a file, press `Win+V` in Notepad, a browser and a terminal: the panel opens by the text cursor, and `Enter` pastes in that app. A password copied from a password manager is not listed.
   - Play media in Spotify or a browser and verify the Menu Bar *Now Playing* pill appears, left-click opens the interactive popover, and right-click toggles Play/Pause.
3. **Settings Controls**:
   - Press `Ctrl+F` in `mako-settings.exe` to jump to controls, test *General* (Autostart, Replace Taskbar live IPC, Export/Import profile JSON), *Spotlight* hotkey re-registration, and *Wallpaper* live preview + fit + dynamic Light/Dark swap.
4. **Portable Release Bundle**:
   - Run `.\scripts\package-release.ps1 -StaticCrt`, extract `dist\mako-*-windows-x64.zip` to a clean folder, verify `SHA256SUMS.txt`, and launch `mako-shell.exe` directly from the extracted directory.

