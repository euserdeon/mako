// D3D11 video presentation shader for Mako Media.
//
// Supports:
// - Semi-planar 2-plane hardware surfaces: NV12 (8-bit) and P010 (10-bit)
// - Planar 3-plane software surfaces: YUV420P, YUV420P10, YUV422P, YUV444P
// - Direct BGRA8 frames
// - BT.601, BT.709, and BT.2020 NCL color matrices (Limited and Full range)
// - SDR passthrough + BT.2020 PQ (SMPTE 2084) and HLG (ARIB STD-B67) tone mapping to SDR BT.709

Texture2D<float4> plane0 : register(t0);
Texture2D<float4> plane1 : register(t1);
Texture2D<float4> plane2 : register(t2);
SamplerState linear_sampler : register(s0);

cbuffer VideoParams : register(b0) {
    // 0 = semi-planar (NV12/P010), 1 = planar 3-plane (YUV420P/10/422P/444P), 2 = BGRA8
    uint input_mode;
    // 0 = SDR passthrough, 1 = PQ (ST.2084) -> SDR, 2 = HLG (ARIB STD-B67) -> SDR
    uint tone_map_mode;
    // Normalization multiplier (e.g. 65535/65472 for P010, 65535/1023 for LSB 10-bit planar).
    float sample_scale;
    // Content peak luminance in nits (used for PQ tone mapping; default 1000.0).
    float peak_nits;

    // (y_offset, y_scale, uv_offset, uv_scale)
    float4 yuv_range;
    // YCbCr -> R'G'B' conversion matrix rows (xyz = weights for [Y, Cb, Cr], w = unused).
    float4 matrix_row0;
    float4 matrix_row1;
    float4 matrix_row2;
    // Active video UV crop inside padded decoder surfaces: (u_min, v_min, u_max, v_max).
    float4 uv_bounds;
};

struct VsOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

// Fullscreen triangle generated from SV_VertexID (no vertex buffer required).
VsOut video_vs(uint vid : SV_VertexID) {
    float2 uv = float2((vid << 1) & 2, vid & 2);
    VsOut o;
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}

// ITU-R BT.2020 linear -> BT.709 linear gamut conversion matrix.
float3 bt2020_to_bt709(float3 rgb2020) {
    float3 r = float3( 1.6604910, -0.5876411, -0.0728499);
    float3 g = float3(-0.1245505,  1.1328999, -0.0083494);
    float3 b = float3(-0.0181508, -0.1005789,  1.1187297);
    return max(float3(dot(r, rgb2020), dot(g, rgb2020), dot(b, rgb2020)), 0.0);
}

// Exact SMPTE ST.2084 (PQ) EOTF -> linear luminance in nits [0..10000].
float3 pq_eotf_nits(float3 pq) {
    const float m1 = 0.1593017578125;
    const float m2 = 78.84375;
    const float c1 = 0.8359375;
    const float c2 = 18.8515625;
    const float c3 = 18.6875;

    float3 p = pow(saturate(pq), 1.0 / m2);
    float3 num = max(p - c1, 0.0);
    float3 den = max(c2 - c3 * p, 1e-6);
    return pow(num / den, 1.0 / m1) * 10000.0;
}

// Inverse ARIB STD-B67 (HLG) OETF -> scene-referred linear light [0..1].
float3 hlg_inverse_oetf(float3 e) {
    const float a = 0.17883277;
    const float b = 0.28466892;
    const float c = 0.55991073;
    float3 s = saturate(e);
    float3 low = (s * s) / 3.0;
    float3 high = (exp((s - c) / a) + b) / 12.0;
    return float3(
        s.r <= 0.5 ? low.r : high.r,
        s.g <= 0.5 ? low.g : high.g,
        s.b <= 0.5 ? low.b : high.b
    );
}

// Luminance-preserving extended Reinhard highlight rolloff onto [0..1] SDR linear range.
float3 tone_map_luminance(float3 rgb_linear, float max_white) {
    float luma = dot(rgb_linear, float3(0.2126, 0.7152, 0.0722));
    if (luma <= 1e-6) {
        return float3(0.0, 0.0, 0.0);
    }
    float w = max(max_white, 1.0);
    float mapped = (luma * (1.0 + luma / (w * w))) / (1.0 + luma);
    return saturate(rgb_linear * (mapped / luma));
}

// Standard sRGB OETF for SDR display output.
float3 linear_to_srgb(float3 c) {
    float3 s = saturate(c);
    float3 low = s * 12.92;
    float3 high = 1.055 * pow(max(s, 1e-6), 1.0 / 2.4) - 0.055;
    return float3(
        s.r <= 0.0031308 ? low.r : high.r,
        s.g <= 0.0031308 ? low.g : high.g,
        s.b <= 0.0031308 ? low.b : high.b
    );
}

float4 video_ps(VsOut input) : SV_Target {
    float2 uv = lerp(uv_bounds.xy, uv_bounds.zw, input.uv);

    float3 rgb;
    if (input_mode == 2u) {
        rgb = plane0.Sample(linear_sampler, uv).rgb;
    } else {
        float y_raw = plane0.Sample(linear_sampler, uv).r * sample_scale;
        float2 uv_raw;
        if (input_mode == 0u) {
            uv_raw = plane1.Sample(linear_sampler, uv).rg * sample_scale;
        } else {
            uv_raw = float2(
                plane1.Sample(linear_sampler, uv).r * sample_scale,
                plane2.Sample(linear_sampler, uv).r * sample_scale
            );
        }

        float y = (y_raw - yuv_range.x) * yuv_range.y;
        float cb = (uv_raw.x - yuv_range.z) * yuv_range.w;
        float cr = (uv_raw.y - yuv_range.z) * yuv_range.w;
        float3 ycbcr = float3(y, cb, cr);
        rgb = float3(
            dot(matrix_row0.xyz, ycbcr),
            dot(matrix_row1.xyz, ycbcr),
            dot(matrix_row2.xyz, ycbcr)
        );
    }

    if (tone_map_mode == 1u) {
        // BT.2020 PQ (HDR10) -> SDR BT.709 using ITU-R BT.2408 203-nit reference diffuse white.
        float3 nits = pq_eotf_nits(rgb);
        float3 linear_2020 = nits / 203.0;
        float3 linear_709 = bt2020_to_bt709(linear_2020);
        float max_white = max(peak_nits / 203.0, 1.5);
        rgb = linear_to_srgb(tone_map_luminance(linear_709, max_white));
    } else if (tone_map_mode == 2u) {
        // BT.2020 HLG (Rec. 2100 HLG) -> OOTF (gamma 1.2) -> SDR BT.709.
        float3 scene_2020 = hlg_inverse_oetf(rgb);
        float ys = max(dot(scene_2020, float3(0.2627, 0.6780, 0.0593)), 1e-6);
        float3 display_2020 = scene_2020 * pow(ys, 0.2) * 3.0;
        float3 linear_709 = bt2020_to_bt709(display_2020);
        rgb = linear_to_srgb(tone_map_luminance(linear_709, 3.0));
    } else {
        // SDR passthrough: never distort BT.709/BT.601 transfer curves.
        rgb = saturate(rgb);
    }

    return float4(rgb, 1.0);
}
