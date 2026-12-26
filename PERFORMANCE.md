# Performance Notes

## Design Choices

The shell avoids GPU framework stacks (`wgpu`, Chromium/WebView, Electron) to keep binary size, cold startup, and memory footprint low on older Windows machines:

- `mako-shell.exe` links directly against Win32 (`UpdateLayeredWindow` + reusable 32-bit `DIBSection`), WIC, and DXGI Desktop Duplication with no `winit` or `softbuffer` in the shell binary.
- When idle, the animation timer stops and the message loop blocks in `GetMessageW`, holding ~0.0% CPU.
- Live backdrop refraction uses `IDXGIOutputDuplication` with `WDA_EXCLUDEFROMCAPTURE` and dirty-rect filtering, copying only the Dock strip when pixels behind it actually change. Full-canvas blur is cached across hover frames when the backdrop is unchanged.
- High-DPI icons (256x256 via `PrivateExtractIconsW` / `SHIL_JUMBO`) are area-downsampled once into a cached 96x96 mip to keep per-frame blitting fast without aliasing.

## Live Shell Measurements

Measured on Windows 11 (x86_64 MSVC, `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `panic = "abort"`, `+crt-static`):

- `mako-shell.exe` binary size: ~694 KB
- `shell-recovery.exe` binary size: ~322 KB
- Private memory: ~14 MB (working set ~26 MB, steady across frames)
- Idle CPU delta over 2s: 0 ms
- Crash-watcher (`shell-recovery.exe --watch-pid`): 0 ms idle CPU, ~20 ms taskbar restore on forced kill

## Live Calculator Measurements (`mako-calculator.exe`)

Measured on Windows 11 (x86_64 MSVC, `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`, dynamic CRT default):

| Metric | Active (`+350 ms`) | Idle (`+3.0 s`, post-trim) | Steady Idle (`+3.5 s` → `+5.5 s`) |
| --- | ---: | ---: | ---: |
| Binary size (`mako-calculator.exe`) | 4,943,360 B (4.71 MB) | — | — |
| Private memory (`PrivateMemorySize64`) | 5.08 MB | 4.48 MB | 4.49 MB |
| Working set (`WorkingSet64`) | 19.51 MB | 0.26 MB | 0.25 MB |
| Threads / Handles | 5 / 193 | 5 / 193 | 5 / 193 |
| CPU time / 2 s idle delta | 31.3 ms | 31.3 ms | 0.0 ms (`+3.5 s → +5.5 s`) |

Notes:
- Clean close verified via `CloseMainWindow()` (`CleanExit = True`, `HasExited = True`).
- Static PE imports inherited from shared `platform-windows` map `d2d1.dll`, `d3d11.dll`, `d3dcompiler_47.dll`, `dxgi.dll`, `dwrite.dll`, `ole32.dll`, and `winhttp.dll` at process load, but zero GPU driver/ICD, `dcomp.dll`, WinRT, or WebView modules are loaded and zero `D3D11CreateDevice`, `ID2D1Factory`, or `OleInitialize` calls occur at runtime.
- For comparison, the Stage 2 Basic + History baseline measured `4.93 MB` private / `19.13 MB` working set active and `4.34 MB` private / `0.25 MB` working set idle (5 threads, 186 handles); adding Scientific (10×5), RPN, native `AppMenu`, Programmer (7×6 + 64-bit binary + lazy Mono), Converter (15 categories / 53 currencies), and Math Notes IPC added `+0.15 MB` private active (`+0.14–0.15 MB` idle) and `0` extra threads.
- For reference in the same build: `mako-shell.exe` is `12,304,384 B` (11.73 MB) and `mako-ctl.exe` is `433,152 B` (0.41 MB).
- An initial `+3.0 s → +5.0 s` sample crossed one timer tick (`15.6 ms`); starting the 2 s window at `+3.5 s` (after the 2 s DIB drop and working-set trim settled) measured `0.0 ms` CPU delta.

## Optical Renderer Benchmarks (`tidal-glass`)

Measured with `cargo bench -p tidal-glass` on an AMD Ryzen 7 5700 (8 cores, 3.7 GHz) at `960x540` with two merged shapes (`n=4` continuous squircle + `n=2` droplet, `blob_smoothness = 36`, Snell meniscus LUT, RGB dispersion, Fresnel, dual-opposite glare, shadow, Gaussian blur, and 4x RGSS AA):

| Benchmark | Time | Notes |
| --- | ---: | --- |
| `math/sdf_superellipse_n4` | 9.38 ns | Analytic gradient, zero `powf` on `n=4` |
| `math/smin_poly` | 2.47 ns | Polynomial smooth-min |
| `math/spring_1d_step` | 24.7 ns | Sub-stepped semi-implicit Euler |
| `tidal_glass/render_overlay_960x540` | 2.64 ms | 4-way 8x8 tile classifier + scoped threads |
| `tidal_glass/render_composited_960x540` | 2.71 ms | Copy + glass overlay |
| `pipeline/full_frame_960x540` | 4.06 ms | ~246 FPS full demo frame (BG + spring + glass + HUD) |

## Constrained / Legacy CPU Stress Test

Tested using `crates/tidal-glass/examples/legacy_stress.rs` compiled strictly for baseline x86-64 SSE2 (no AVX/AVX2/FMA) and pinned via Windows process affinity (`120` frames per scenario, `0 B` steady-state heap delta):

| Scenario | 4 Cores | 2 Cores | 1 Core | 50% of 1 Core (contended) |
| --- | ---: | ---: | ---: | ---: |
| `640x360` Aurora (2 blobs, blur=2) | 3.45 ms | 5.66 ms | 6.40 ms | 18.0 ms |
| `960x540` Aurora (2 blobs, blur=2) | 5.90 ms | 9.78 ms | 9.87 ms | 24.4 ms |
| `960x540` Checker (2 blobs, blur=2) | 4.27 ms | 6.79 ms | 6.66 ms | 15.3 ms |
| `1280x720` Aurora (2 blobs, blur=2) | 8.36 ms | 13.67 ms | 14.26 ms | 28.7 ms |
| `1920x1080` Shell Dock strip | 3.00 ms | 5.02 ms | 5.37 ms | 11.5 ms (p99 15.9 ms) |
