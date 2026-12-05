# Finder Performance Tracing

Mako Finder includes opt-in monotonic (`std::time::Instant`) instrumentation across the large-folder pipeline with zero runtime cost when disabled.

## How to Run

### Standard invocation (stdout / redirected)
```powershell
$env:MAKO_PERF_TRACE = "1"
cargo run --release -p finder-bin -- "$env:USERPROFILE\Downloads"
```

### Direct file capture (recommended on Windows release builds)
Because release builds of `mako-finder.exe` use `windows_subsystem = "windows"`, pass `--perf-trace-file` (or `MAKO_PERF_TRACE_FILE`) to guarantee trace capture without console attachment:

```powershell
$env:MAKO_PERF_TRACE = "1"
$env:MAKO_PERF_TRACE_FILE = "docs/perf/downloads-baseline.txt"
cargo run --release -p finder-bin -- "C:\Windows\System32" --smoke-test-ms 3500
```

You can also enable tracing via CLI flag alone:
```powershell
cargo run --release -p finder-bin -- --perf-trace --perf-trace-file docs/perf/trace.txt "$env:USERPROFILE\Downloads"
```

## Output Format

Each line has the parseable format:
```text
perf <phase> <duration_us>
```

### Instrumented Phases

| Phase | Thread | Scope |
| --- | --- | --- |
| `list_dir` | `mako-finder-fs` | Directory enumeration (`FindFirstFileExW` / `FindNextFileW`) + free-space query |
| `queue_icons` | UI thread | `FinderApp::queue_visible_icons` scheduling loop |
| `icon_extract` | `mako-finder-icons` | Per-extension / per-path Win32 Shell icon extraction (`SHGetFileInfoW` / `IImageList`) |
| `layout_compute` | UI thread | `FinderLayout::compute` |
| `render` | UI thread | `FinderRenderer::render` (CPU compositing into BGRA framebuffer) |
| `bitblt` | UI thread | `FinderWindow::present_rects` (DIB copy + Win32 `BitBlt`) |
| `wake_to_present` | UI thread | End-to-end frame duration from `WM_APP_FINDER_WAKE` through `present_rects` |
