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
