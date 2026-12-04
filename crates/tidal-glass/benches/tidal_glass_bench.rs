use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use tidal_glass::controls::{ControlState, FrameMetrics};
use tidal_glass::demo_background::{BackgroundPreset, DemoBackground};
use tidal_glass::math::{Spring1D, SpringParams, Vec2, sdf_superellipse, smin_poly};
use tidal_glass::tidal_glass::{GlassShape, TidalGlass, TidalGlassParams};

fn bench_math_primitives(c: &mut Criterion) {
    c.bench_function("math/sdf_superellipse_n4", |b| {
        let half = Vec2::new(160.0, 100.0);
        b.iter(|| {
            let p = black_box(Vec2::new(142.3, 61.7));
            black_box(sdf_superellipse(p, half, 4.0))
        });
    });

    c.bench_function("math/smin_poly", |b| {
        b.iter(|| black_box(smin_poly(black_box(4.2), black_box(9.8), black_box(34.0))));
    });

    c.bench_function("math/spring_1d_step", |b| {
        let params = SpringParams::default();
        let mut spring = Spring1D::new(0.0);
        spring.set_target(100.0);
        b.iter(|| {
            spring.value = 12.0;
            spring.velocity = 4.0;
            black_box(spring.step(black_box(1.0 / 60.0), params))
        });
    });
}

fn bench_demo_backgrounds(c: &mut Criterion) {
    let (w, h) = (960, 540);
    let mut buf = vec![0u32; w * h];

    for preset in BackgroundPreset::ALL {
        let bg = DemoBackground::new(preset);
        let name = format!("background/{:?}_960x540", preset);
        c.bench_function(&name, |b| {
            let mut t = 1.25_f32;
            b.iter(|| {
                t += 0.016;
                bg.render(&mut buf, w, h, black_box(t));
                black_box(buf[0]);
            });
        });
    }
}

fn bench_tidal_glass_render(c: &mut Criterion) {
    let (w, h) = (960, 540);
    let bg_gen = DemoBackground::new(BackgroundPreset::MovingShapes);
    let mut bg = vec![0u32; w * h];
    let mut dst = vec![0u32; w * h];
    bg_gen.render(&mut bg, w, h, 2.0);

    let mut glass = TidalGlass::new(TidalGlassParams::default());
    let shapes = [
        GlassShape::new(Vec2::new(480.0, 280.0), Vec2::new(158.0, 95.0), 4.0),
        GlassShape::new(Vec2::new(630.0, 245.0), Vec2::new(46.0, 46.0), 2.0),
    ];

    // Warm up scratch buffers once (steady-state zero-alloc path).
    glass.render_composited(&bg, &mut dst, w, h, &shapes);

    c.bench_function("tidal_glass/render_composited_960x540", |b| {
        b.iter(|| {
            glass.render_composited(&bg, &mut dst, w, h, black_box(&shapes));
            black_box(dst[280 * w + 480]);
        });
    });

    c.bench_function("tidal_glass/render_overlay_960x540", |b| {
        b.iter(|| {
            glass.render_overlay(&bg, &mut dst, w, h, black_box(&shapes));
            black_box(dst[280 * w + 480]);
        });
    });

    // Full end-to-end frame (background + spring + TidalGlass + HUD) at 960x540.
    let mut ctrl = ControlState::new(w as f32, h as f32);
    c.bench_function("pipeline/full_frame_960x540", |b| {
        let mut t = 0.0_f32;
        b.iter(|| {
            t += 0.016;
            let (params, dyn_shapes) = ctrl.step_and_build_shapes(0.016, t, w as f32, h as f32);
            glass.set_params(params);
            bg_gen.render(&mut bg, w, h, t);
            glass.render_composited(&bg, &mut dst, w, h, &dyn_shapes);
            ctrl.draw_hud(
                &mut dst,
                w,
                h,
                FrameMetrics {
                    frame_ms: 2.0,
                    fps: 60.0,
                    scratch_kb: glass.scratch_memory_bytes() / 1024,
                    ..Default::default()
                },
            );
            black_box(dst[0]);
        });
    });
}

criterion_group!(
    benches,
    bench_math_primitives,
    bench_demo_backgrounds,
    bench_tidal_glass_render
);
criterion_main!(benches);
