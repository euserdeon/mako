// Mako Top Menu Bar GPU shader.
// - Airy desktop mode (`frost_mix == 0`): completely transparent over the wallpaper,
//   no hard bottom hairline, floating focus pill + crisp foreground text/icons.
// - Contextual frosted mode (`frost_mix -> 1`): smooth transition to a delicate frosted
//   glass veil with live desktop blur and subtle bottom hairline when a window touches below.

cbuffer MenuBarConstants : register(b0) {
    float4 canvas;     // width, height, dpi_scale, frost_mix (0..1)
    float4 pill;       // center.xy, half_size.xy (physical px)
    float4 pill_fx;    // pill_alpha (0..1), dark_ink (0..1), content_opacity (0..1), dark_theme (0..1)
    float4 crop;       // crop origin relative to bar (x, y), crop size (w, h)
    float4 sampling;   // inv_tex_w, inv_tex_h, rotation, has_desktop (0 or 1)
};

Texture2D<float4> desktop : register(t0);
Texture2D<float4> foreground : register(t1);
SamplerState bilinear : register(s0);

float4 menubar_vertex(uint vertex : SV_VertexID) : SV_Position {
    float2 p = float2((vertex << 1) & 2, vertex & 2);
    return float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

float sd_capsule(float2 p, float2 half_size, float radius) {
    float2 q = abs(p) - half_size + radius;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
}

float3 sample_desktop(float2 p) {
    float2 q = clamp(p - crop.xy, 0.5, crop.zw - 0.5);
    if (sampling.z == 1.0) {
        q = float2(q.y, crop.z - q.x);
    } else if (sampling.z == 2.0) {
        q = crop.zw - q;
    } else if (sampling.z == 3.0) {
        q = float2(crop.w - q.y, q.x);
    }
    return desktop.SampleLevel(bilinear, q * sampling.xy, 0.0).rgb;
}

float4 menubar_pixel(float4 position : SV_Position) : SV_Target {
    float2 p = position.xy;
    float dpi = max(canvas.z, 1.0);
    float frost_mix = saturate(canvas.w);
    float dark_ink = saturate(pill_fx.y);
    float content_op = saturate(pill_fx.z);
    bool dark_theme = pill_fx.w > 0.5;

    float4 bg = float4(0.0, 0.0, 0.0, 0.0);

    // 1. Contextual translucent frosted surface (strictly invisible when `frost_mix == 0`).
    if (frost_mix > 0.002) {
        float3 surface_rgb = dark_theme ? float3(0.11, 0.125, 0.155) : float3(0.95, 0.965, 0.99);
        float veil_alpha = (dark_theme ? 0.62 : 0.56) * frost_mix;
        if (sampling.w > 0.5) {
            // Smooth 9-tap frosted Gaussian blur of the live desktop strip behind the bar.
            float blur = 4.6 * dpi;
            float2 d = float2(blur * 0.52, blur * 0.44);
            float3 c0 = sample_desktop(p);
            float3 c1 = sample_desktop(p + float2( d.x,  d.y))
                      + sample_desktop(p + float2(-d.x,  d.y))
                      + sample_desktop(p + float2( d.x, -d.y))
                      + sample_desktop(p + float2(-d.x, -d.y));
            float3 c2 = sample_desktop(p + float2( blur, 0.0))
                      + sample_desktop(p + float2(-blur, 0.0))
                      + sample_desktop(p + float2( 0.0,  blur * 0.65))
                      + sample_desktop(p + float2( 0.0, -blur * 0.65));
            float3 blurred = c0 * 0.24 + c1 * 0.12 + c2 * 0.07;
            float lum = dot(blurred, float3(0.2126, 0.7152, 0.0722));
            blurred = saturate(lerp(lum, blurred, 1.18));
            float tint_amt = dark_theme ? 0.36 : 0.46;
            surface_rgb = lerp(blurred, surface_rgb, tint_amt);
            veil_alpha = 0.86 * frost_mix;
        }

        // Ultra-subtle bottom edge separator only when frosted against a touching window.
        float dist_bottom = canvas.y - p.y;
        if (dist_bottom <= 1.25 * dpi) {
            float line_cov = saturate(1.0 - dist_bottom / (1.15 * dpi));
            float3 line_rgb = dark_theme ? float3(1.0, 1.0, 1.0) : float3(0.08, 0.10, 0.14);
            float line_a = (dark_theme ? 0.10 : 0.09) * frost_mix * line_cov;
            surface_rgb = lerp(surface_rgb, line_rgb, line_a);
        }

        bg = float4(surface_rgb * veil_alpha, veil_alpha);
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
            // Subtle specular rim along the pill capsule edge
            float rim = saturate(1.0 - max(-d_pill, 0.0) / (1.25 * dpi));
            float rim_a = lerp(0.20, 0.08, dark_ink) * pill_a * rim;
            float a = saturate(base_op + rim_a) * cov;
            float4 pill_col = float4(pill_rgb * a, a);
            bg = pill_col + bg * (1.0 - pill_col.a);
        }
    }

    // 3. Crisp pre-rendered premultiplied foreground glyphs & vector icons.
    float4 fg = foreground.Load(int3(int2(p), 0)) * content_op;
    return fg + bg * (1.0 - fg.a);
}

// Stratified 16x2 median-friendly luminance downsample into a 16x1 strip or 1x1 target.
float4 menubar_luma_sample(float4 position : SV_Position) : SV_Target {
    float u = (position.x + 0.5) / 16.0;
    float3 top_rgb = sample_desktop(crop.xy + float2(u, 0.30) * crop.zw);
    float3 bot_rgb = sample_desktop(crop.xy + float2(u, 0.72) * crop.zw);
    float l0 = dot(top_rgb, float3(0.2126, 0.7152, 0.0722));
    float l1 = dot(bot_rgb, float3(0.2126, 0.7152, 0.0722));
    return float4(l0, l1, 0.0, 1.0);
}
