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

## Standardized Window Chrome & Traffic Lights (`mako-chrome` + `MakoAppWindow`)

1. **Press & release-to-confirm semantics**
   - Hover the top-left traffic lights in Mako Finder: verify all 3 glyphs appear (`×`, `−`, `⤢` / `+` when holding `Alt`).
   - Press Left Mouse Button on Close (red), hold, drag outside the button, and release: verify the window stays open.
   - Press and release inside Minimize / Maximize / Close: verify each action triggers cleanly on release.
2. **Focus & Maximize states**
   - Click another window: verify the 3 traffic lights switch to the neutral unfocused tone.
   - Double-click empty toolbar drag area: verify maximize/restore toggles and the green glyph switches between expand (`⤢`) and restore (`⤡`).
   - Verify 8-edge resize cursors work when restored and are disabled when maximized.

---

## Optional Third-Party Win32 Titlebar Decorator (`mako-decorator.exe` + `mako_decorator_hook.dll`)

### Build
```powershell
# 1. Build the panic-free unwind DLL (`panic = "unwind"`)
cargo build --profile release-dll -p mako-decorator-hook

# 2. Build the isolated decorator host
cargo build --release -p mako-decorator-host

# 3. Place both artifacts side-by-side before testing
Copy-Item target\release-dll\mako_decorator_hook.dll target\release\mako_decorator_hook.dll -Force
```

### Verification Checklist
1. **Disabled by default**: Run `mako-decorator.exe` with default `%APPDATA%\MakoShell\decorator.json` (`"enabled": false`) -> exits immediately with zero hooks and zero DLL loads.
2. **Allowlist attach & real-time disable**:
   - Launch classic Notepad / Notepad++ / 7-Zip (`7zFM.exe`) / PuTTY.
   - Run `.\target\release\mako-decorator.exe --force-enable`.
   - Verify standardized `mako-chrome` traffic lights appear with zero drag lag, native Aero Snap, and top-edge resizing.
   - Close `mako-decorator.exe` (or run `shell-recovery.exe`) and verify original native titlebars restore immediately and `mako_decorator_hook.dll` unloads from the target process's module list.
3. **Crash watchdog auto-detach**:
   - Terminate `mako-decorator.exe` forcibly in Task Manager -> verify all decorated windows automatically restore their native Windows titlebar within `< 100 ms`.
4. **Games / Anti-cheat / Custom Chrome exclusion**:
   - Verify Chrome/Edge/VS Code, Steam/Launchers, elevated Admin windows, and fullscreen games are never attached (`decorator.log` shows zero attach attempts).
