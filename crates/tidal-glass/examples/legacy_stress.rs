//! Real-time stress harness for testing Tidal Glass under constrained/legacy CPU profiles.
//! Run directly or with Windows CPU affinity pinning (e.g. 1-core / 2-core / low priority).

use std::path::PathBuf;
use std::time::{Duration, Instant};
use tidal_glass::controls::{ControlState, FrameMetrics};
use tidal_glass::demo_background::{BackgroundPreset, DemoBackground};
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::{GlassShape, TidalGlass, TidalGlassParams};
use tidal_glass::video_backdrop::VideoBackdrop;

struct Scenario {
    label: &'static str,
    width: usize,
    height: usize,
    preset: BackgroundPreset,
    blur_radius: f32,
    shell_widget_mode: bool,
}

fn run_scenario(sc: &Scenario, frames: usize) {
    let (w, h) = (sc.width, sc.height);
    let mut bg = vec![0u32; w * h];
    let mut dst = vec![0u32; w * h];
    let bg_gen = DemoBackground::new(sc.preset);
    let mut ctrl = ControlState::new(w as f32, h as f32);
    ctrl.bg_preset = sc.preset;
    ctrl.target_params.blur_radius = sc.blur_radius;
    ctrl.blur_spring.value = sc.blur_radius;
    ctrl.blur_spring.target = sc.blur_radius;

    let mut glass = TidalGlass::new(ctrl.target_params);
    let mut times_ms = Vec::with_capacity(frames);

    // Warm up scratch buffers & caches (5 frames).
    for i in 0..5 {
        let t = i as f32 * 0.016;
        let (params, shapes) = ctrl.step_and_build_shapes(0.016, t, w as f32, h as f32);
        glass.set_params(params);
        bg_gen.render(&mut bg, w, h, t);
        if sc.shell_widget_mode {
            let dock = GlassShape::new(
                Vec2::new(w as f32 * 0.5, h as f32 - 52.0),
                Vec2::new(260.0, 34.0),
                4.0,
            );
            glass.render_composited(&bg, &mut dst, w, h, &[dock]);
        } else {
            glass.render_composited(&bg, &mut dst, w, h, &shapes);
        }
    }

    let scratch_before = glass.scratch_memory_bytes();
    let mut bg_sum = 0.0_f64;
    let mut glass_sum = 0.0_f64;

    for i in 0..frames {
        let t = (i + 5) as f32 * 0.016;
        let start = Instant::now();
        let (params, shapes) = ctrl.step_and_build_shapes(0.016, t, w as f32, h as f32);
        glass.set_params(params);

        let bg_t0 = Instant::now();
        if !sc.shell_widget_mode {
            bg_gen.render(&mut bg, w, h, t);
        }
        bg_sum += bg_t0.elapsed().as_secs_f64() * 1000.0;

        let gl_t0 = Instant::now();
        if sc.shell_widget_mode {
            let dock = GlassShape::new(
                Vec2::new(w as f32 * 0.5 + (t * 1.2).sin() * 24.0, h as f32 - 52.0),
                Vec2::new(260.0, 34.0),
                4.0,
            );
            glass.render_composited(&bg, &mut dst, w, h, &[dock]);
        } else {
            glass.render_composited(&bg, &mut dst, w, h, &shapes);
            ctrl.draw_hud(
                &mut dst,
                w,
                h,
                FrameMetrics {
                    frame_ms: 4.0,
                    fps: 60.0,
                    scratch_kb: glass.scratch_memory_bytes() / 1024,
                    ..Default::default()
                },
            );
        }
        glass_sum += gl_t0.elapsed().as_secs_f64() * 1000.0;

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        times_ms.push(elapsed_ms);
    }

    let scratch_after = glass.scratch_memory_bytes();
    times_ms.sort_by(|a, b| a.total_cmp(b));
    let p95 = times_ms[(frames * 95) / 100];
    let avg = times_ms.iter().sum::<f64>() / frames as f64;
    let bg_avg = bg_sum / frames as f64;
    let gl_avg = glass_sum / frames as f64;
    let fps = 1000.0 / avg;
    let verdict = if p95 < 16.67 {
        "60 FPS LISO"
    } else if p95 < 33.33 {
        "30-60 FPS OK"
    } else {
        "<30 FPS PESADO"
    };

    println!(
        "{:<34} | BG {:4.2} ms | GLASS {:4.2} ms | TOT {:5.2} ms (p95 {:5.2}) | {:4.0} FPS | delta {} B | {}",
        sc.label,
        bg_avg,
        gl_avg,
        avg,
        p95,
        fps,
        scratch_after.saturating_sub(scratch_before),
        verdict
    );
}

fn run_real_video_scenario(path: PathBuf, frames: usize) {
    let (w, h) = (960, 540);
    let mut video = match VideoBackdrop::open(path, w, h) {
        Ok(v) => v,
        Err(e) => {
            println!("REAL H.264 VIDEO skipped: {e}");
            return;
        }
    };
    let mut bg = vec![0u32; w * h];
    let mut dst = vec![0u32; w * h];
    let mut ctrl = ControlState::new(w as f32, h as f32);
    let mut glass = TidalGlass::new(ctrl.target_params);

    // Wait briefly for first decoded H.264 frame from background ffmpeg worker.
    let deadline = Instant::now() + Duration::from_secs(3);
    while !video.sync_into(&mut bg, w, h) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }

    let mut bg_sum = 0.0_f64;
    let mut glass_sum = 0.0_f64;
    let mut times_ms = Vec::with_capacity(frames);

    for i in 0..frames {
        let t = i as f32 * 0.016;
        let start = Instant::now();
        let (params, shapes) = ctrl.step_and_build_shapes(0.016, t, w as f32, h as f32);
        glass.set_params(params);

        let bg_t0 = Instant::now();
        let _ = video.sync_into(&mut bg, w, h);
        bg_sum += bg_t0.elapsed().as_secs_f64() * 1000.0;

        let gl_t0 = Instant::now();
        glass.render_composited(&bg, &mut dst, w, h, &shapes);
        glass_sum += gl_t0.elapsed().as_secs_f64() * 1000.0;

        times_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        // Pace lightly at ~60 Hz so real-time H.264 frames actually stream underneath.
        std::thread::sleep(Duration::from_millis(2));
    }

    times_ms.sort_by(|a, b| a.total_cmp(b));
    let p95 = times_ms[(frames * 95) / 100];
    let avg = times_ms.iter().sum::<f64>() / frames as f64;
    let bg_avg = bg_sum / frames as f64;
    let gl_avg = glass_sum / frames as f64;
    println!(
        "{:<34} | BG {:4.2} ms | GLASS {:4.2} ms | TOT {:5.2} ms (p95 {:5.2}) | {:4.0} FPS | REAL H.264",
        "960x540  REAL H.264 MP4 (blur=2)",
        bg_avg,
        gl_avg,
        avg,
        p95,
        1000.0 / avg
    );
}

fn main() {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    println!("=== Tidal Glass Legacy CPU Stress | Visible Logical Cores: {cores} | ISA: x86-64 SSE2 baseline ===");
    let _ = TidalGlassParams::default();

    let scenarios = [
        Scenario {
            label: "640x360  Aurora (blur=2, 2 blobs)",
            width: 640,
            height: 360,
            preset: BackgroundPreset::AuroraGradient,
            blur_radius: 2.0,
            shell_widget_mode: false,
        },
        Scenario {
            label: "960x540  Aurora (blur=2, 2 blobs)",
            width: 960,
            height: 540,
            preset: BackgroundPreset::AuroraGradient,
            blur_radius: 2.0,
            shell_widget_mode: false,
        },
        Scenario {
            label: "960x540  Aurora (blur=14, frost)",
            width: 960,
            height: 540,
            preset: BackgroundPreset::AuroraGradient,
            blur_radius: 14.0,
            shell_widget_mode: false,
        },
        Scenario {
            label: "960x540  Checker (blur=2, 2 blobs)",
            width: 960,
            height: 540,
            preset: BackgroundPreset::StudioChecker,
            blur_radius: 2.0,
            shell_widget_mode: false,
        },
        Scenario {
            label: "1280x720 Aurora (blur=2, 2 blobs)",
            width: 1280,
            height: 720,
            preset: BackgroundPreset::AuroraGradient,
            blur_radius: 2.0,
            shell_widget_mode: false,
        },
        Scenario {
            label: "1920x1080 Shell Dock (Level 1 BG)",
            width: 1920,
            height: 1080,
            preset: BackgroundPreset::AuroraGradient,
            blur_radius: 4.0,
            shell_widget_mode: true,
        },
    ];

    for sc in &scenarios {
        run_scenario(sc, 120);
    }
    let demo_mp4 = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("dist/demo-video.mp4"));
    if demo_mp4.is_file() {
        run_real_video_scenario(demo_mp4, 90);
    }
}
