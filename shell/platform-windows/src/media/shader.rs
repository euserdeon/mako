//! HLSL video shader compilation and constant-buffer parameter calculation.
//!
//! Translates platform-agnostic [`media_core::ColorDescriptor`] and [`media_core::PixelFormat`]
//! values into exact 16-byte-aligned GPU constant buffers for `video_present.hlsl`.

use media_core::{ColorDescriptor, ColorRange, ColorSpace, PixelFormat, ToneMappingMode};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::core::{Result, s};

use crate::dock_glass::compile_source;

const VIDEO_PRESENT_HLSL: &str = include_str!("video_present.hlsl");

/// Input mode constants matching `video_present.hlsl`.
pub const INPUT_MODE_SEMI_PLANAR: u32 = 0;
pub const INPUT_MODE_PLANAR_3: u32 = 1;
pub const INPUT_MODE_BGRA: u32 = 2;

/// Tone-mapping mode constants matching `video_present.hlsl`.
pub const TONE_MAP_NONE: u32 = 0;
pub const TONE_MAP_PQ_TO_SDR: u32 = 1;
pub const TONE_MAP_HLG_TO_SDR: u32 = 2;

/// Default HDR10 peak luminance (nits) when a stream does not signal MaxCLL or mastering peak.
pub const DEFAULT_HDR_PEAK_NITS: f32 = 1_000.0;

/// GPU constant buffer layout for `cbuffer VideoParams : register(b0)` in `video_present.hlsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoShaderParams {
    pub input_mode: u32,
    pub tone_map_mode: u32,
    pub sample_scale: f32,
    pub peak_nits: f32,
    pub yuv_range: [f32; 4],
    pub matrix_row0: [f32; 4],
    pub matrix_row1: [f32; 4],
    pub matrix_row2: [f32; 4],
    pub uv_bounds: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<VideoShaderParams>().is_multiple_of(16));

impl VideoShaderParams {
    /// Builds GPU shader parameters from a frame's pixel format, color descriptor, active video
    /// dimensions, and backing GPU texture dimensions (which may be macroblock-padded on D3D11VA).
    pub fn from_frame(
        format: PixelFormat,
        color: ColorDescriptor,
        video_width: u32,
        video_height: u32,
        texture_width: u32,
        texture_height: u32,
    ) -> Self {
        let resolved = color.resolved_for_dimensions(video_width, video_height);
        let input_mode = match format {
            PixelFormat::Nv12 | PixelFormat::P010 => INPUT_MODE_SEMI_PLANAR,
            PixelFormat::Yuv420p
            | PixelFormat::Yuv420p10
            | PixelFormat::Yuv422p
            | PixelFormat::Yuv444p => INPUT_MODE_PLANAR_3,
            PixelFormat::Bgra8 => INPUT_MODE_BGRA,
        };

        let tone_map_mode = match resolved.tone_mapping_for_sdr_display() {
            ToneMappingMode::None => TONE_MAP_NONE,
            ToneMappingMode::PqToSdr => TONE_MAP_PQ_TO_SDR,
            ToneMappingMode::HlgToSdr => TONE_MAP_HLG_TO_SDR,
        };

        let sample_scale = sample_scale_for_format(format);
        let peak_nits = resolved
            .hdr_metadata
            .and_then(|m| m.max_cll_nits.or(m.mastering_max_luminance_nits))
            .map(|n| n as f32)
            .unwrap_or(DEFAULT_HDR_PEAK_NITS)
            .clamp(203.0, 10_000.0);

        let yuv_range = yuv_range_params(format.bit_depth(), resolved.range);
        let [matrix_row0, matrix_row1, matrix_row2] = ycbcr_matrix(resolved.space);
        let uv_bounds = cropped_uv_bounds(video_width, video_height, texture_width, texture_height);

        Self {
            input_mode,
            tone_map_mode,
            sample_scale,
            peak_nits,
            yuv_range,
            matrix_row0,
            matrix_row1,
            matrix_row2,
            uv_bounds,
        }
    }
}

/// Computes the normalization multiplier required when sampling a plane as `UNORM` in D3D11.
///
/// - `P010` stores 10-bit samples in the top 10 bits of `u16` (`[0..=65472]`), so multiplying by
///   `65535 / 65472` maps exact white (`1023 << 6`) to `1.0`.
/// - `Yuv420p10` stores 10-bit samples in the low 10 bits of `u16` (`[0..=1023]`), so multiplying
///   by `65535 / 1023` restores full `[0.0..=1.0]` precision without 10→8 bit truncation.
pub const fn sample_scale_for_format(format: PixelFormat) -> f32 {
    match format {
        PixelFormat::P010 => 65_535.0 / 65_472.0,
        PixelFormat::Yuv420p10 => 65_535.0 / 1_023.0,
        PixelFormat::Nv12
        | PixelFormat::Yuv420p
        | PixelFormat::Yuv422p
        | PixelFormat::Yuv444p
        | PixelFormat::Bgra8 => 1.0,
    }
}

/// Returns `(y_offset, y_scale, uv_offset, uv_scale)` for 8-bit or 10-bit limited/full range.
pub const fn yuv_range_params(bit_depth: u8, range: ColorRange) -> [f32; 4] {
    let ten_bit = bit_depth >= 10;
    match (ten_bit, range) {
        (false, ColorRange::Limited) => [16.0 / 255.0, 255.0 / 219.0, 128.0 / 255.0, 255.0 / 224.0],
        (false, ColorRange::Full) => [0.0, 1.0, 128.0 / 255.0, 1.0],
        (true, ColorRange::Limited) => [
            64.0 / 1_023.0,
            1_023.0 / 876.0,
            512.0 / 1_023.0,
            1_023.0 / 896.0,
        ],
        (true, ColorRange::Full) => [0.0, 1.0, 512.0 / 1_023.0, 1.0],
    }
}

/// Computes the exact YCbCr → R'G'B' conversion matrix rows for `space`.
pub const fn ycbcr_matrix(space: ColorSpace) -> [[f32; 4]; 3] {
    match space {
        ColorSpace::IdentityRgb => [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
        ColorSpace::Bt601 => matrix_from_kr_kb(0.299, 0.114),
        ColorSpace::Bt2020Ncl => matrix_from_kr_kb(0.2627, 0.0593),
        ColorSpace::Bt709 | ColorSpace::Unspecified => matrix_from_kr_kb(0.2126, 0.0722),
    }
}

const fn matrix_from_kr_kb(kr: f32, kb: f32) -> [[f32; 4]; 3] {
    let kg = 1.0 - kr - kb;
    let cr_to_r = 2.0 * (1.0 - kr);
    let cb_to_g = -2.0 * kb * (1.0 - kb) / kg;
    let cr_to_g = -2.0 * kr * (1.0 - kr) / kg;
    let cb_to_b = 2.0 * (1.0 - kb);
    [
        [1.0, 0.0, cr_to_r, 0.0],
        [1.0, cb_to_g, cr_to_g, 0.0],
        [1.0, cb_to_b, 0.0, 0.0],
    ]
}

/// Computes normalized UV bounds `(u_min, v_min, u_max, v_max)` cropping padded hardware decoder
/// surfaces (e.g. 1920×1080 active video inside a 1920×1088 macroblock-aligned D3D11VA texture).
pub fn cropped_uv_bounds(
    video_width: u32,
    video_height: u32,
    texture_width: u32,
    texture_height: u32,
) -> [f32; 4] {
    let u_max = if texture_width > 0 && video_width > 0 && video_width < texture_width {
        video_width as f32 / texture_width as f32
    } else {
        1.0
    };
    let v_max = if texture_height > 0 && video_height > 0 && video_height < texture_height {
        video_height as f32 / texture_height as f32
    } else {
        1.0
    };
    [0.0, 0.0, u_max, v_max]
}

/// Returns compiled DXBC bytecode for the fullscreen-triangle vertex shader (`video_vs`).
pub fn compile_video_vertex_shader() -> Result<ID3DBlob> {
    compile_source(
        VIDEO_PRESENT_HLSL,
        s!("video_present.hlsl"),
        s!("video_vs"),
        s!("vs_4_0"),
    )
}

/// Returns compiled DXBC bytecode for the YUV/P010/HDR pixel shader (`video_ps`).
pub fn compile_video_pixel_shader() -> Result<ID3DBlob> {
    compile_source(
        VIDEO_PRESENT_HLSL,
        s!("video_present.hlsl"),
        s!("video_ps"),
        s!("ps_4_0"),
    )
}

#[cfg(test)]
mod tests {
    use media_core::HdrMetadata;

    use super::*;
    use crate::dock_glass::blob_bytes;

    #[test]
    fn hlsl_video_shaders_compile_to_non_empty_dxbc() {
        let vs = compile_video_vertex_shader().expect("video_vs compiles");
        let ps = compile_video_pixel_shader().expect("video_ps compiles");
        assert!(blob_bytes(&vs).len() > 32);
        assert!(blob_bytes(&ps).len() > 32);
    }

    #[test]
    fn color_params_select_bt601_bt709_bt2020_and_hdr_tone_mapping() {
        // SDR BT.709 NV12: passthrough, no tone mapping.
        let sdr = VideoShaderParams::from_frame(
            PixelFormat::Nv12,
            ColorDescriptor::sdr_bt709(),
            1920,
            1080,
            1920,
            1080,
        );
        assert_eq!(sdr.input_mode, INPUT_MODE_SEMI_PLANAR);
        assert_eq!(sdr.tone_map_mode, TONE_MAP_NONE);
        assert!((sdr.sample_scale - 1.0).abs() < 1e-6);
        assert!((sdr.matrix_row0[2] - 1.5748).abs() < 1e-3);
        assert!((sdr.matrix_row2[1] - 1.8556).abs() < 1e-3);

        // HDR10 PQ P010 with MaxCLL 4000 nits.
        let mut hdr10 = ColorDescriptor::hdr10_pq();
        hdr10.hdr_metadata = Some(HdrMetadata {
            max_cll_nits: Some(4_000),
            max_fall_nits: Some(400),
            mastering_max_luminance_nits: Some(4_000),
        });
        let pq = VideoShaderParams::from_frame(PixelFormat::P010, hdr10, 3840, 2160, 3840, 2176);
        assert_eq!(pq.input_mode, INPUT_MODE_SEMI_PLANAR);
        assert_eq!(pq.tone_map_mode, TONE_MAP_PQ_TO_SDR);
        assert!((pq.sample_scale - (65_535.0 / 65_472.0)).abs() < 1e-6);
        assert_eq!(pq.peak_nits, 4_000.0);
        assert!((pq.matrix_row0[2] - 1.4746).abs() < 1e-3);
        assert!((pq.matrix_row2[1] - 1.8814).abs() < 1e-3);

        // HDR HLG software 10-bit planar preserves full 10-bit precision via LSB scale factor.
        let hlg = VideoShaderParams::from_frame(
            PixelFormat::Yuv420p10,
            ColorDescriptor::hdr_hlg(),
            1920,
            1080,
            1920,
            1080,
        );
        assert_eq!(hlg.input_mode, INPUT_MODE_PLANAR_3);
        assert_eq!(hlg.tone_map_mode, TONE_MAP_HLG_TO_SDR);
        assert!((hlg.sample_scale - (65_535.0 / 1_023.0)).abs() < 1e-4);

        // Unspecified SD resolves to BT.601 with SDR passthrough.
        let sd = VideoShaderParams::from_frame(
            PixelFormat::Yuv420p,
            ColorDescriptor::default(),
            720,
            480,
            720,
            480,
        );
        assert_eq!(sd.tone_map_mode, TONE_MAP_NONE);
        assert!((sd.matrix_row0[2] - 1.402).abs() < 1e-3);
        assert!((sd.matrix_row2[1] - 1.772).abs() < 1e-3);
    }

    #[test]
    fn limited_and_full_range_map_black_and_white_accurately() {
        let lim8 = yuv_range_params(8, ColorRange::Limited);
        assert!(((16.0 / 255.0 - lim8[0]) * lim8[1]).abs() < 1e-6);
        assert!((((235.0 / 255.0 - lim8[0]) * lim8[1]) - 1.0).abs() < 1e-6);

        let lim10 = yuv_range_params(10, ColorRange::Limited);
        assert!(((64.0 / 1_023.0 - lim10[0]) * lim10[1]).abs() < 1e-6);
        assert!((((940.0 / 1_023.0 - lim10[0]) * lim10[1]) - 1.0).abs() < 1e-6);

        let full8 = yuv_range_params(8, ColorRange::Full);
        assert_eq!(full8[0], 0.0);
        assert_eq!(full8[1], 1.0);
    }

    #[test]
    fn cropped_uv_bounds_strips_d3d11va_macroblock_padding() {
        let padded = cropped_uv_bounds(1920, 1080, 1920, 1088);
        assert_eq!(padded[0], 0.0);
        assert_eq!(padded[1], 0.0);
        assert_eq!(padded[2], 1.0);
        assert!((padded[3] - (1080.0 / 1088.0)).abs() < 1e-6);

        assert_eq!(
            cropped_uv_bounds(1920, 1080, 1920, 1080),
            [0.0, 0.0, 1.0, 1.0]
        );
    }
}
