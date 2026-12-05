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
