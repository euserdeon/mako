#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use tidal_glass::math::{ColorRgb, Spring1D, SpringParams, Vec2};
use tidal_glass::tidal_glass::{GlassShape, TidalGlass, TidalGlassParams};

#[derive(Debug, Arbitrary)]
struct FuzzInput {
    blur_radius: f32,
    blur_mask_strength: f32,
    ior: f32,
    thickness: f32,
    bevel_width: f32,
    dispersion: f32,
    fresnel_strength: f32,
    glare_angle_deg: f32,
    glare_intensity: f32,
    glare_sharpness: f32,
    tint_r: f32,
    tint_g: f32,
    tint_b: f32,
    tint_opacity: f32,
    saturation: f32,
    blob_smoothness: f32,
    shadow_opacity: f32,
    stiffness: f32,
    damping: f32,
    dt: f32,
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    exp: f32,
    w: u8,
    h: u8,
}

fuzz_target!(|input: FuzzInput| {
    // Cap framebuffer size for high fuzzing throughput while exercising all edge cases.
    let w = (input.w as usize).min(96);
    let h = (input.h as usize).min(96);
    let n = w * h;
    let bg = vec![0x00_33_77_BB; n];
    let mut dst = vec![0u32; n];

    let mut spring = Spring1D::new(0.0);
    spring.set_target(input.cx);
    let stepped = spring.step(
        input.dt,
        SpringParams {
            stiffness: input.stiffness,
            damping: input.damping,
        },
    );
    assert!(stepped.is_finite());

    let params = TidalGlassParams {
        blur_radius: input.blur_radius,
        blur_mask_strength: input.blur_mask_strength,
        ior: input.ior,
        thickness: input.thickness,
        bevel_width: input.bevel_width,
        dispersion: input.dispersion,
        fresnel_strength: input.fresnel_strength,
        glare_angle_deg: input.glare_angle_deg,
        glare_intensity: input.glare_intensity,
        glare_sharpness: input.glare_sharpness,
        tint_color: ColorRgb::new(input.tint_r, input.tint_g, input.tint_b),
        tint_opacity: input.tint_opacity,
        saturation: input.saturation,
        blob_smoothness: input.blob_smoothness,
        shadow_opacity: input.shadow_opacity,
    };

    let mut glass = TidalGlass::new(params);
    let shapes = [GlassShape::new(
        Vec2::new(stepped, input.cy),
        Vec2::new(input.hx, input.hy),
        input.exp,
    )];
    glass.render_composited(&bg, &mut dst, w, h, &shapes);
});
