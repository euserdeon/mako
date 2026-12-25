//! Video pixel formats, color primaries, HDR transfer descriptors, and aspect-ratio viewports.
//!
//! Making pixel format (`P010` vs `Nv12`) and transfer function (`Smpte2084Pq`, `AribStdB67Hlg`,
//! `Bt709`) explicit in the frame contract prevents silent 10-to-8-bit truncation and avoids
//! applying HDR tone mapping to SDR sources.

use serde::{Deserialize, Serialize};

/// Decoded video surface pixel format crossed between decoder and GPU presenter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    /// 8-bit 4:2:0 semi-planar (Y plane + interleaved UV plane); primary D3D11VA SDR format.
    Nv12,
    /// 10-bit 4:2:0 semi-planar stored in the high 10 bits of 16-bit words; primary D3D11VA HDR format.
    P010,
    /// 8-bit 4:2:0 planar (Y, U, V planes); primary software-decode SDR format.
    Yuv420p,
    /// 10-bit 4:2:0 planar (16-bit little-endian planes); software-decode HDR format.
    Yuv420p10,
    /// 8-bit 4:2:2 planar.
    Yuv422p,
    /// 8-bit 4:4:4 planar.
    Yuv444p,
    /// 8-bit packed BGRA (premultiplied or straight alpha).
    Bgra8,
}

impl PixelFormat {
    /// Nominal component bit depth.
    pub const fn bit_depth(self) -> u8 {
        match self {
            Self::P010 | Self::Yuv420p10 => 10,
            Self::Nv12 | Self::Yuv420p | Self::Yuv422p | Self::Yuv444p | Self::Bgra8 => 8,
        }
    }

    /// Whether this format preserves 10-bit HDR precision without banding/truncation.
    pub const fn is_hdr_capable(self) -> bool {
        self.bit_depth() >= 10
    }

    /// Whether this format matches D3D11VA native semi-planar GPU textures.
    pub const fn is_d3d11va_native(self) -> bool {
        matches!(self, Self::Nv12 | Self::P010)
    }
}

/// Color gamut primaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorPrimaries {
    Bt709,
    Bt2020,
    Bt601Ntsc,
    Bt601Pal,
    DisplayP3,
    #[default]
    Unspecified,
}

/// Electro-optical / opto-electronic transfer characteristic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorTransfer {
    Bt709,
    Srgb,
    /// HDR10 Perceptual Quantizer (Rec. 2100 PQ).
    Smpte2084Pq,
    /// Hybrid Log-Gamma (Rec. 2100 HLG, common in modern smartphone HDR videos).
    AribStdB67Hlg,
    Linear,
    #[default]
    Unspecified,
}

impl ColorTransfer {
    /// Whether this transfer characteristic is High Dynamic Range (PQ or HLG).
    pub const fn is_hdr(self) -> bool {
        matches!(self, Self::Smpte2084Pq | Self::AribStdB67Hlg)
    }
}

/// YCbCr-to-RGB matrix coefficients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
    Bt709,
    Bt2020Ncl,
    Bt601,
    IdentityRgb,
    #[default]
    Unspecified,
}

/// Signal quantization range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorRange {
    /// Studio / TV range (Y in 16..=235, UV in 16..=240 for 8-bit).
    #[default]
    Limited,
    /// Full / PC range (0..=255 for 8-bit).
    Full,
}

/// Optional HDR10 mastering display and content light-level metadata (in nits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HdrMetadata {
    /// Maximum Content Light Level (MaxCLL) in nits, if signaled.
    pub max_cll_nits: Option<u32>,
    /// Maximum Frame-Average Light Level (MaxFALL) in nits, if signaled.
    pub max_fall_nits: Option<u32>,
    /// Mastering display peak luminance in nits (e.g. 1000 or 4000), if signaled.
    pub mastering_max_luminance_nits: Option<u32>,
}

/// Tone-mapping operator selected by the GPU shader when presenting to an SDR display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToneMappingMode {
    /// SDR passthrough — never distort BT.709/BT.601 SDR content.
    None,
    /// BT.2020 PQ (SMPTE 2084) to SDR BT.709 tone mapping.
    PqToSdr,
    /// BT.2020 HLG (ARIB STD-B67) to SDR BT.709 tone mapping.
    HlgToSdr,
}

/// Complete color description attached to a video stream or decoded frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ColorDescriptor {
    pub primaries: ColorPrimaries,
    pub transfer: ColorTransfer,
    pub space: ColorSpace,
    pub range: ColorRange,
    pub bit_depth: u8,
    pub hdr_metadata: Option<HdrMetadata>,
}

impl ColorDescriptor {
    /// Standard Rec. 709 8-bit limited-range SDR video descriptor.
    pub const fn sdr_bt709() -> Self {
        Self {
            primaries: ColorPrimaries::Bt709,
            transfer: ColorTransfer::Bt709,
            space: ColorSpace::Bt709,
            range: ColorRange::Limited,
            bit_depth: 8,
            hdr_metadata: None,
        }
    }

    /// Standard Rec. 2100 HDR10 (BT.2020 PQ, 10-bit limited-range) descriptor.
    pub const fn hdr10_pq() -> Self {
        Self {
            primaries: ColorPrimaries::Bt2020,
            transfer: ColorTransfer::Smpte2084Pq,
            space: ColorSpace::Bt2020Ncl,
            range: ColorRange::Limited,
            bit_depth: 10,
            hdr_metadata: None,
        }
    }

    /// Standard Rec. 2100 HLG (BT.2020 HLG, 10-bit limited-range) descriptor.
    pub const fn hdr_hlg() -> Self {
        Self {
            primaries: ColorPrimaries::Bt2020,
            transfer: ColorTransfer::AribStdB67Hlg,
            space: ColorSpace::Bt2020Ncl,
            range: ColorRange::Limited,
            bit_depth: 10,
            hdr_metadata: None,
        }
    }

    /// Whether this descriptor represents HDR video.
    pub const fn is_hdr(&self) -> bool {
        self.transfer.is_hdr()
    }

    /// Resolves `Unspecified` primaries, transfer, and matrix using standard SD/HD heuristics.
    ///
    /// Never guesses HDR for unspecified streams; streams >= 720p default to BT.709 and SD
    /// streams default to BT.601.
    pub const fn resolved_for_dimensions(mut self, width: u32, height: u32) -> Self {
        let is_hd = width >= 1280 || height >= 720;
        if matches!(self.primaries, ColorPrimaries::Unspecified) {
            self.primaries = if self.transfer.is_hdr() {
                ColorPrimaries::Bt2020
            } else if is_hd {
                ColorPrimaries::Bt709
            } else {
                ColorPrimaries::Bt601Ntsc
            };
        }
        if matches!(self.space, ColorSpace::Unspecified) {
            self.space =
                if self.transfer.is_hdr() || matches!(self.primaries, ColorPrimaries::Bt2020) {
                    ColorSpace::Bt2020Ncl
                } else if is_hd {
                    ColorSpace::Bt709
                } else {
                    ColorSpace::Bt601
                };
        }
        if matches!(self.transfer, ColorTransfer::Unspecified) {
            self.transfer = ColorTransfer::Bt709;
        }
        if self.bit_depth == 0 {
            self.bit_depth = if self.transfer.is_hdr() { 10 } else { 8 };
        }
        self
    }

    /// Selects the tone-mapping operator required when presenting onto an SDR display.
    pub const fn tone_mapping_for_sdr_display(&self) -> ToneMappingMode {
        match self.transfer {
            ColorTransfer::Smpte2084Pq => ToneMappingMode::PqToSdr,
            ColorTransfer::AribStdB67Hlg => ToneMappingMode::HlgToSdr,
            ColorTransfer::Bt709
            | ColorTransfer::Srgb
            | ColorTransfer::Linear
            | ColorTransfer::Unspecified => ToneMappingMode::None,
        }
    }
}

/// How the video frame fits inside its presentation container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AspectRatioMode {
    /// Preserve the video's display aspect ratio (letterbox/pillarbox).
    #[default]
    Auto,
    /// Scale to fill the container while preserving aspect ratio (crops overflow).
    Fill,
    /// Stretch to match the container exactly.
    Stretch,
    /// Force 16:9 display aspect ratio.
    Ratio16x9,
    /// Force 4:3 display aspect ratio.
    Ratio4x3,
    /// Force 21:9 ultrawide display aspect ratio.
    Ratio21x9,
}

/// Physical pixel rectangle for GPU video presentation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoViewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl AspectRatioMode {
    /// Computes the destination viewport inside `(container_w, container_h)` honoring sample
    /// aspect ratio (`sar_num / sar_den`) for anamorphic video.
    pub fn compute_viewport(
        self,
        container_w: f32,
        container_h: f32,
        video_w: u32,
        video_h: u32,
        sar_num: u32,
        sar_den: u32,
    ) -> VideoViewport {
        if container_w <= 0.0 || container_h <= 0.0 || video_w == 0 || video_h == 0 {
            return VideoViewport {
                x: 0.0,
                y: 0.0,
                width: container_w.max(0.0),
                height: container_h.max(0.0),
            };
        }
        if matches!(self, Self::Stretch) {
            return VideoViewport {
                x: 0.0,
                y: 0.0,
                width: container_w,
                height: container_h,
            };
        }

        let sar = if sar_num > 0 && sar_den > 0 {
            sar_num as f64 / sar_den as f64
        } else {
            1.0
        };
        let target_aspect = match self {
            Self::Auto | Self::Fill => (video_w as f64 * sar) / video_h as f64,
            Self::Ratio16x9 => 16.0 / 9.0,
            Self::Ratio4x3 => 4.0 / 3.0,
            Self::Ratio21x9 => 21.0 / 9.0,
            Self::Stretch => unreachable!(),
        };

        let container_aspect = container_w as f64 / container_h as f64;
        let (w, h) = match self {
            Self::Fill => {
                if container_aspect > target_aspect {
                    (container_w as f64, container_w as f64 / target_aspect)
                } else {
                    (container_h as f64 * target_aspect, container_h as f64)
                }
            }
            _ => {
                if container_aspect > target_aspect {
                    (container_h as f64 * target_aspect, container_h as f64)
                } else {
                    (container_w as f64, container_w as f64 / target_aspect)
                }
            }
        };

        let w = w as f32;
        let h = h as f32;
        VideoViewport {
            x: (container_w - w) * 0.5,
            y: (container_h - h) * 0.5,
            width: w,
            height: h,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_format_preserves_explicit_10bit_hdr_contract() {
        assert_eq!(PixelFormat::Nv12.bit_depth(), 8);
        assert!(!PixelFormat::Nv12.is_hdr_capable());
        assert!(PixelFormat::Nv12.is_d3d11va_native());

        assert_eq!(PixelFormat::P010.bit_depth(), 10);
        assert!(PixelFormat::P010.is_hdr_capable());
        assert!(PixelFormat::P010.is_d3d11va_native());

        assert_eq!(PixelFormat::Yuv420p10.bit_depth(), 10);
        assert!(PixelFormat::Yuv420p10.is_hdr_capable());
        assert!(!PixelFormat::Yuv420p10.is_d3d11va_native());
    }

    #[test]
    fn hdr_tone_mapping_applies_to_pq_and_hlg_but_never_to_sdr() {
        assert_eq!(
            ColorDescriptor::sdr_bt709().tone_mapping_for_sdr_display(),
            ToneMappingMode::None
        );
        assert_eq!(
            ColorDescriptor::hdr10_pq().tone_mapping_for_sdr_display(),
            ToneMappingMode::PqToSdr
        );
        assert_eq!(
            ColorDescriptor::hdr_hlg().tone_mapping_for_sdr_display(),
            ToneMappingMode::HlgToSdr
        );
    }

    #[test]
    fn unspecified_color_resolves_hd_to_bt709_and_sd_to_bt601() {
        let hd = ColorDescriptor::default().resolved_for_dimensions(1920, 1080);
        assert_eq!(hd.primaries, ColorPrimaries::Bt709);
        assert_eq!(hd.space, ColorSpace::Bt709);
        assert_eq!(hd.transfer, ColorTransfer::Bt709);
        assert_eq!(hd.bit_depth, 8);
        assert!(!hd.is_hdr());

        let sd = ColorDescriptor::default().resolved_for_dimensions(720, 480);
        assert_eq!(sd.primaries, ColorPrimaries::Bt601Ntsc);
        assert_eq!(sd.space, ColorSpace::Bt601);
        assert!(!sd.is_hdr());
    }

    #[test]
    fn viewport_letterboxes_pillarboxes_and_honors_anamorphic_sar() {
        // 16:9 video in 1000x1000 container -> letterboxed to 1000x562.5 centered vertically.
        let vp = AspectRatioMode::Auto.compute_viewport(1000.0, 1000.0, 1920, 1080, 1, 1);
        assert!((vp.width - 1000.0).abs() < 0.01);
        assert!((vp.height - 562.5).abs() < 0.1);
        assert!((vp.y - 218.75).abs() < 0.1);

        // 4:3 video in 1920x1080 -> pillarboxed to 1440x1080 centered horizontally.
        let pillar = AspectRatioMode::Auto.compute_viewport(1920.0, 1080.0, 640, 480, 1, 1);
        assert!((pillar.width - 1440.0).abs() < 0.1);
        assert!((pillar.x - 240.0).abs() < 0.1);

        // Anamorphic 1440x1080 with SAR 4:3 displays as 16:9 (1920x1080).
        let anamorphic = AspectRatioMode::Auto.compute_viewport(1920.0, 1080.0, 1440, 1080, 4, 3);
        assert!((anamorphic.width - 1920.0).abs() < 0.1);
        assert!((anamorphic.height - 1080.0).abs() < 0.1);
    }
}
