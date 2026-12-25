// Mako Top Menu Bar GPU shader (zero-CPU ink tinting, micro-shadow, pill, and contextual frost).
// - Airy desktop mode (`frost_mix == 0`): completely transparent over the wallpaper,
//   no hard bottom hairline, floating focus pill + crisp foreground text/icons.
// - With its background showing (`frost_mix -> 1`): the live desktop, blurred, with as much of the
//   bar's colour over it as its opacity has it; or the Dock's glass, drawn before this.
// - Adaptive ink polarity (`dark_ink: 0 -> 1`) and subtle white-ink micro-drop-shadow are
//   computed entirely on the GPU so ink transitions never re-rasterize or re-upload textures!

cbuffer MenuBarConstants : register(b0) {
    float4 canvas;     // width, height, dpi_scale, frost_mix (0..1)
    float4 pill;       // center.xy, half_size.xy (physical px)
    float4 pill_fx;    // pill_alpha (0..1), dark_ink (0..1), content_opacity (0..1), dark_theme (0..1)
    float4 crop;       // crop origin relative to bar (x, y), crop size (w, h)
    float4 sampling;   // inv_tex_w, inv_tex_h, rotation, has_desktop (0 or 1)
    float4 material;   // blur (DIPs, a deviation), opacity (0..1), saturation, how much of the blur is `wide` (0..1)
    float4 tint;       // the bar's colour (sRGB), unused
    float4 plate;      // the bar in its strip: center.xy, half_size.xy (one attached reaches past the display)
    float4 plate_fx;   // corner radius, whether glass is drawn under this (0 or 1), from the desktop's pixels to `wide`'s place
};

Texture2D<float4> desktop : register(t0);
Texture2D<float4> foreground : register(t1);
// The desktop blurred far (`glass_blur.rs`).
Texture2D<float4> wide : register(t2);
SamplerState bilinear : register(s0);

float4 menubar_vertex(uint vertex : SV_VertexID) : SV_Position {
    float2 p = float2((vertex << 1) & 2, vertex & 2);
    return float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

float sd_capsule(float2 p, float2 half_size, float radius) {
    float2 q = abs(p) - half_size + radius;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
}

float2 desktop_place(float2 p) {
    float2 q = clamp(p - crop.xy, 0.5, crop.zw - 0.5);
    if (sampling.z == 1.0) {
        q = float2(q.y, crop.z - q.x);
    } else if (sampling.z == 2.0) {
        q = crop.zw - q;
    } else if (sampling.z == 3.0) {
        q = float2(crop.w - q.y, q.x);
    }
    return q;
}

float3 sample_desktop(float2 p) {
    return desktop.SampleLevel(bilinear, desktop_place(p) * sampling.xy, 0.0).rgb;
}

float4 menubar_pixel(float4 position : SV_Position) : SV_Target {
    float2 p = position.xy;
    float dpi = max(canvas.z, 1.0);
    float frost_mix = saturate(canvas.w);
    float dark_ink = saturate(pill_fx.y);
    float content_op = saturate(pill_fx.z);
    bool dark_theme = pill_fx.w > 0.5;

    float4 bg = float4(0.0, 0.0, 0.0, 0.0);

    // 1. What the bar is made of (strictly invisible when `frost_mix == 0`). Glass is drawn under
    //    this, by the Dock's own shader.
    if (frost_mix > 0.002 && plate_fx.y < 0.5) {
        float d = sd_capsule(p - plate.xy, plate.zw, plate_fx.x);
        float cover = saturate(0.5 - d);
        float opacity = saturate(material.y);
        float3 surface_rgb = tint.rgb;
        float alpha = lerp(0.35, 1.0, opacity);
        if (sampling.w > 0.5) {
            // The live desktop behind the bar, blurred: a spiral of taps, so that nothing behind
            // lines up with them.
            float spread = min(material.x, 4.0) * dpi;
            float3 blurred = 0.0;
            // Where the wide blur covers it whole, nothing of this one would be seen.
            [branch] if (material.w < 1.0) {
                float taken = 0.0;
                [unroll] for (int i = 0; i < 24; ++i) {
                    float2 way;
                    sincos(2.39996 * i, way.y, way.x);
                    float far = sqrt((i + 0.5) / 24.0) * 2.1;
                    float weight = exp(-0.5 * far * far);
                    blurred += sample_desktop(p + way * (far * spread)) * weight;
                    taken += weight;
                }
                blurred /= taken;
            }
            if (material.w > 0.0) {
                float3 far_blurred = wide.SampleLevel(bilinear, desktop_place(p) * plate_fx.zw, 0.0).rgb;
                blurred = lerp(blurred, far_blurred, material.w);
            }
            float lum = dot(blurred, float3(0.2126, 0.7152, 0.0722));
            blurred = saturate(lerp(lum, blurred, 1.16 * material.z));
            surface_rgb = lerp(blurred, tint.rgb, opacity);
            alpha = 1.0;
        }

        // A fine line where it ends: along its foot, and all around a floating one.
        float3 line_rgb = dark_theme ? float3(1.0, 1.0, 1.0) : float3(0.08, 0.10, 0.14);
        float line_cov = saturate(1.0 - max(-d, 0.0) / (1.15 * dpi));
        surface_rgb = lerp(surface_rgb, line_rgb, (dark_theme ? 0.10 : 0.09) * line_cov);

        alpha *= frost_mix * cover;
        bg = float4(surface_rgb * alpha, alpha);
    }

    // 2. Smooth gliding hover/active focus pill capsule.
    float pill_a = saturate(pill_fx.x);
    if (pill_a > 0.003 && pill.z > 2.0 && pill.w > 2.0) {
        float radius = pill.w;
        float d_pill = sd_capsule(p - pill.xy, pill.zw, radius);
        float cov = saturate(0.5 - d_pill);
        if (cov > 0.001) {
            float3 pill_rgb = lerp(float3(1.0, 1.0, 1.0), float3(0.06, 0.08, 0.12), dark_ink);
            float base_op = lerp(0.24, 0.13, dark_ink) * pill_a;
            float rim = saturate(1.0 - max(-d_pill, 0.0) / (1.25 * dpi));
            float rim_a = lerp(0.20, 0.08, dark_ink) * pill_a * rim;
            float a = saturate(base_op + rim_a) * cov;
            float4 pill_col = float4(pill_rgb * a, a);
            bg = pill_col + bg * (1.0 - pill_col.a);
        }
    }

    // 3. GPU-tinted foreground glyphs & icons + automatic micro-drop-shadow for white ink.
    int2 ip = int2(p);
    float4 raw_fg = foreground.Load(int3(ip, 0));
    float4 fg = float4(0.0, 0.0, 0.0, 0.0);

    // Subtle 1px dark micro-shadow underneath white ink so it stays crisp over bright gradients.
    float sh_strength = (1.0 - dark_ink) * 0.26 * content_op;
    if (sh_strength > 0.005 && ip.y > 0) {
        float up_a = foreground.Load(int3(ip.x, ip.y - 1, 0)).a;
        float sh_a = up_a * sh_strength;
        if (sh_a > 0.002) {
            bg = float4(0.0, 0.0, 0.0, sh_a) + bg * (1.0 - sh_a);
        }
    }

    if (raw_fg.a > 0.002) {
        float3 unpremul = raw_fg.rgb / raw_fg.a;
        float cmax = max(unpremul.r, max(unpremul.g, unpremul.b));
        float cmin = min(unpremul.r, min(unpremul.g, unpremul.b));
        float chroma = cmax - cmin;
        // Monochrome glyphs (chroma ~ 0) smoothly adopt adaptive ink; semantic accents (battery
        // green/amber/red) keep their true color!
        float3 ink_rgb = lerp(float3(1.0, 1.0, 1.0), float3(0.071, 0.086, 0.110), dark_ink);
        float3 final_rgb = lerp(ink_rgb, unpremul, smoothstep(0.04, 0.14, chroma));
        // White letters are stronger than dark ones, as on macOS: the texture's colour says how much
        // of the pixel white ink covers, and its alpha how much dark ink does.
        float out_a = lerp(max(raw_fg.g, raw_fg.a), raw_fg.a, dark_ink) * content_op;
        fg = float4(final_rgb * out_a, out_a);
    }

    return fg + bg * (1.0 - fg.a);
}

// Stratified 16x2 median-friendly luminance downsample into a 16x1 target.
float4 menubar_luma_sample(float4 position : SV_Position) : SV_Target {
    float u = (position.x + 0.5) / 16.0;
    float3 top_rgb = sample_desktop(crop.xy + float2(u, 0.30) * crop.zw);
    float3 bot_rgb = sample_desktop(crop.xy + float2(u, 0.72) * crop.zw);
    float l0 = dot(top_rgb, float3(0.2126, 0.7152, 0.0722));
    float l1 = dot(bot_rgb, float3(0.2126, 0.7152, 0.0722));
    return float4(l0, l1, 0.0, 1.0);
}
