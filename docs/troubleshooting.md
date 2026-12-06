# Troubleshooting & Recovery

This guide covers emergency taskbar recovery, display/backdrop issues, and how to collect diagnostics for bug reports.

---

## 1. Emergency Taskbar & Work Area Recovery

If the Windows taskbar does not reappear or maximized windows leave an empty gap at the bottom of the screen:

1. **Emergency Hotkey:** Press `Ctrl+Alt+Shift+F11` to gracefully exit `mako-shell.exe` and immediately restore the Windows taskbar and desktop work area.
2. **Standalone Recovery Tool:** Run `shell-recovery.exe` (via Win+R, PowerShell, or Explorer). It terminates any lingering `mako-shell.exe`, unhides `Shell_TrayWnd` and secondary monitor taskbars, restores `SPI_SETWORKAREA`, and relaunches `explorer.exe` if needed.
3. **Last-Resort Windows Fallback (without `shell-recovery.exe`):**
   - Press `Ctrl+Shift+Esc` to open Task Manager.
   - End `mako-shell.exe` if running.
   - Click **Run new task** (or File → Run new task) and start `explorer.exe` (or restart **Windows Explorer** from the Processes tab).

> **Tip:** Always keep `mako-shell.exe`, `mako-finder.exe`, and `shell-recovery.exe` in the **same directory** so `mako-shell.exe` can spawn the crash-safe `--watch-pid` watchdog automatically.

---

## 2. Dock Glass Looks Opaque, Flat, or Missing in Screenshots

### Windows Transparency Effects Disabled
Mako respects the Windows system transparency setting. If glass surfaces look flat or opaque:
- Open **Settings → Personalization → Colors** and enable **Transparency effects**.

### DWM Shared Visual vs. DXGI Fallback
- On supported Windows 11 builds, the Dock uses the DWM shared backdrop visual (`backend=DWM_SHARED_VISUAL` in `%LOCALAPPDATA%\MakoShell\mako-shell.log`), which allows external capture tools (OBS, Snipping Tool, PrintScreen) to capture the Dock normally.
- On older Windows builds or unsupported compositor configurations, Mako automatically falls back to DXGI Desktop Duplication (`backend=DXGI_FALLBACK`). To prevent a visual feedback loop, DXGI fallback sets `WDA_EXCLUDEFROMCAPTURE`, which causes standard screen-capture tools to hide the Dock window.
- To inspect which capture path your Windows build supports, run:
  ```powershell
  .\mako-shell.exe --probe-dwm-visual
  ```
  and check `%LOCALAPPDATA%\MakoShell\mako-shell.log`.

---

## 3. Finder Won't Launch from the Dock or Theme Won't Sync

- **Missing co-located binary:** By default, `dock.json` pins `mako-finder.exe` by relative filename. Make sure `mako-finder.exe` is in the same folder as `mako-shell.exe` (or on `PATH`).
- **Stale config from an older build:** Check `%APPDATA%\MakoShell\dock.json` and confirm the Finder pin points to `mako-finder.exe`.
- **Theme sync:** Dock and Finder sync dark/light theme changes over per-user local named pipes (`\\.\pipe\mako-finder-<user>` and `\\.\pipe\mako-dock-<user>`) and persist the shared theme in `dock.json`. Launching either binary with an explicit `--dark` or `--light` CLI flag overrides the initial theme for that session.

---

## 4. Finder Window Appears Off-Screen After Monitor / DPI Changes

If you disconnected a monitor or changed display scaling and `mako-finder.exe` opens off-screen:

1. Close `mako-finder.exe`.
2. Open `%APPDATA%\MakoShell\finder.json` and remove the `"window_rect"` field (or set it to `null`).
3. Relaunch `mako-finder.exe`—it will recalculate a default centered position on the primary monitor.

---

## 5. Windows SmartScreen or Antivirus Warning

Pre-1.0 portable builds are currently unsigned, so Windows SmartScreen may show *"Windows protected your PC"* on first launch.

- **Build directly from source (recommended):** Follow the build instructions in [README.md](../README.md#building).
- **Verify hashes for distributed archives:** When downloading a published release archive, verify its SHA-256 hash (`Get-FileHash <archive>.zip -Algorithm SHA256`) against the published checksum.

---

## 6. Collecting Diagnostics for Bug Reports

When filing a [Bug Report](https://github.com/euserdeon/mako/issues/new?template=bug_report.yml), the following details help reproduce issues rapidly:

1. **Windows version & build:** Run `winver` or:
   ```powershell
   [System.Environment]::OSVersion.Version
   ```
2. **Logs:**
   - `%LOCALAPPDATA%\MakoShell\mako-shell.log` (startup, capture backend, diagnostics)
   - `%LOCALAPPDATA%\MakoShell\sentinel.log` (UI stalls `>= 250 ms`, if present)
3. **Configuration (redact personal paths if needed):**
   - `%APPDATA%\MakoShell\dock.json`
   - `%APPDATA%\MakoShell\finder.json`
4. **Finder performance stalls:** Capture a phase trace using `MAKO_PERF_TRACE` as described in [docs/perf.md](perf.md).
