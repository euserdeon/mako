cbuffer MenuGlass : register(b0) {
    float4 body;       // center.xy, half-size.xy
    float4 stem;       // center.xy, half-size.xy
    float4 geometry;   // DPI scale, body radius, stem smoothing, dark theme
    float4 hover;      // center.xy, half-size.xy
    float4 lighting;   // key light.xy, hover radius, hover amount
    float4 tint;       // sRGB, tint strength
    float4 selection;  // sRGB blue, opacity
    float4 crop;       // desktop crop origin relative to popup, width and height
    float4 sampling;   // reciprocal texture size, rotation, has desktop
};

Texture2D<float4> desktop : register(t0);
Texture2D<float4> foreground : register(t1);
SamplerState bilinear : register(s0);

float rounded_distance(float2 p, float2 half_size, float radius, bool squircle, out float2 normal) {
    float2 q = abs(p) - half_size + radius;
    float2 sign_p = step(0.0, p) * 2.0 - 1.0;
    if (min(q.x, q.y) <= 0.0) {
        normal = sign_p * (q.x > q.y ? float2(1.0, 0.0) : float2(0.0, 1.0));
        return max(q.x, q.y) - radius;
    }
    if (!squircle) {
        float distance = length(q);
        normal = q / distance * sign_p;
        return distance - radius;
    }
    float2 q2 = q * q;
    float distance = sqrt(sqrt(dot(q2, q2)));
    float2 gradient = q * q2 / (distance * distance * distance);
    float slope = length(gradient);
    normal = gradient * sign_p / slope;
    return (distance - radius) / slope;
}

float menu_distance(float2 p, out float2 normal) {
    float d = rounded_distance(p - body.xy, body.zw, geometry.y, true, normal);
    if (geometry.z > 0.05) {
        float2 stem_normal;
        float stem_d = rounded_distance(p - stem.xy, stem.zw, stem.w, false, stem_normal);
        float h = saturate(0.5 + 0.5 * (stem_d - d) / geometry.z);
        float2 merged = lerp(stem_normal, normal, h);
        normal = merged * rsqrt(max(dot(merged, merged), 0.0001));
        d = lerp(stem_d, d, h) - geometry.z * h * (1.0 - h);
    }
    return d;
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

float3 to_linear(float3 rgb) {
    return lerp(rgb / 12.92, pow(abs((rgb + 0.055) / 1.055), 2.4), step(0.04045, rgb));
}

float3 to_srgb(float3 rgb) {
    return lerp(rgb * 12.92, 1.055 * pow(abs(rgb), 1.0 / 2.4) - 0.055, step(0.0031308, rgb));
}

float4 menu_pixel(float4 position : SV_Position) : SV_Target {
    float2 p = position.xy;
    float4 top = foreground.Load(int3(int2(p), 0));
    float highlight = 0.0;
    if (lighting.w > 0.001 && all(abs(p - hover.xy) < hover.zw + 0.5)) {
        float2 hover_normal;
        float hd = rounded_distance(p - hover.xy, hover.zw, lighting.z, false, hover_normal);
        highlight = lighting.w * saturate(0.5 - hd);
        if (highlight > 0.001) {
            float white_mix = smoothstep(0.35, 0.90, highlight);
            top.rgb = lerp(top.rgb, top.aaa, white_mix);
        }
    }
    if (top.a >= 1.0) {
        return top;
    }

    float dpi = geometry.x;
    bool dark = geometry.w > 0.5;
    float2 normal;
    float d = menu_distance(p, normal);
    float coverage = saturate(0.5 - d);
    float d_dip = d / dpi;
    // Wide, soft outer elevation shadow + subtle contact shadow so the menu visibly floats
    // over dark backdrops while feathering cleanly to 0 before the 32-dip window border.
    float wide_sh = saturate(1.0 - max(0.0, d_dip - normal.y * 4.5) / 27.0);
    float tight_sh = saturate(1.0 - max(0.0, d_dip - normal.y * 2.0) / 10.5);
    float shadow_alpha = ((dark ? 0.24 : 0.26) * wide_sh * wide_sh * wide_sh
        + (dark ? 0.14 : 0.12) * tight_sh * tight_sh) * (1.0 - coverage);
    float4 glass = float4(0.0, 0.0, 0.0, shadow_alpha);
    if (coverage > 0.0) {
        float depth = max(-d, 0.0) / dpi;
        const float bevel = 28.0;
        const float prism_width = 6.4;
        float edge = saturate(1.0 - depth / bevel);
        float edge2 = edge * edge;

        float3 color = tint.rgb;
        float opacity = dark ? 0.67 : 0.58;
        if (sampling.w > 0.0) {
            opacity = 1.0;
            // Snell's law, reduced to the tangent of the difference between the two rays.
            float sin_i = min(edge * (1.20 - 0.20 * edge), 0.985);
            float sin_t = sin_i / 1.54;
            float cos_i = sqrt(1.0 - sin_i * sin_i);
            float cos_t = sqrt(1.0 - sin_t * sin_t);
            float bend = (sin_i * cos_t - cos_i * sin_t) / (cos_i * cos_t + sin_i * sin_t);
            float2 offset = -normal * bend * (38.0 * dpi);
            float2 center = p + offset;

            // 9-tap Gaussian-weighted frosted blur in the readable interior, tightening sharply on
            // the curved squircle meniscus so lens refraction and dispersion stay crisp and wet.
            float blur = lerp(dark ? 2.8 : 3.2, 0.50, edge2) * dpi;
            float2 d_in = float2(0.48, 0.48) * blur;
            float3 middle = sample_desktop(center);
            float3 ring_in = sample_desktop(center + float2( d_in.x,  d_in.y))
                + sample_desktop(center + float2(-d_in.x,  d_in.y))
                + sample_desktop(center + float2( d_in.x, -d_in.y))
                + sample_desktop(center + float2(-d_in.x, -d_in.y));
            float3 ring_out = sample_desktop(center + float2( blur,  0.0))
                + sample_desktop(center + float2(-blur,  0.0))
                + sample_desktop(center + float2( 0.0,  blur))
                + sample_desktop(center + float2( 0.0, -blur));

            // Subtle RGB chromatic dispersion confined to the outer curved squircle lip.
            if (depth < prism_width) {
                float u = depth / prism_width;
                float2 split = offset * (0.28 * (1.0 - u * u));
                middle.r = sample_desktop(center + split).r;
                middle.b = sample_desktop(center - split).b;
                float2 split_soft = split * 0.65;
                ring_in.r = sample_desktop(center + split_soft + float2( d_in.x,  d_in.y)).r
                    + sample_desktop(center + split_soft + float2(-d_in.x,  d_in.y)).r
                    + sample_desktop(center + split_soft + float2( d_in.x, -d_in.y)).r
                    + sample_desktop(center + split_soft + float2(-d_in.x, -d_in.y)).r;
                ring_in.b = sample_desktop(center - split_soft + float2( d_in.x,  d_in.y)).b
                    + sample_desktop(center - split_soft + float2(-d_in.x,  d_in.y)).b
                    + sample_desktop(center - split_soft + float2( d_in.x, -d_in.y)).b
                    + sample_desktop(center - split_soft + float2(-d_in.x, -d_in.y)).b;
            }

            float w_center = lerp(0.20, 0.68, edge2);
            float w_rem = 1.0 - w_center;
            float3 through = middle * w_center
                + ring_in * (w_rem * 0.145)
                + ring_out * (w_rem * 0.105);
            float3 weights = float3(0.2126, 0.7152, 0.0722);
            if (dark) {
                through = saturate(lerp(dot(through, weights), through, 1.20));
                float3 linear_rgb = lerp(to_linear(through), to_linear(tint.rgb), tint.a * 0.24);
                float luma = dot(linear_rgb, weights);
                // Keep deep colors and limit bright backgrounds behind the white labels.
                float highlights = max(0.0, luma - 0.060);
                float compressed = luma - highlights + 0.11 * highlights / (0.11 + highlights);
                linear_rgb *= compressed / max(luma, 0.0001);
                color = to_srgb(saturate(linear_rgb));
            } else {
                // Boost vibrancy and apply a clean optical transmission lift so dark/mid
                // backdrops stay responsive and translucent instead of flattening into gray.
                float luma_srgb = dot(through, weights);
                float3 vivid = saturate(lerp(luma_srgb, through, 1.34));
                float3 lifted = lerp(vivid, sqrt(max(vivid, 0.0)), 0.44);

                // Microscopic optical crystal-ice white (avoids flat neutral cement gray on
                // uniform #202020-#606060 backdrops while preserving high dark-text contrast).
                float3 ice_frost = tint.rgb * float3(0.988, 0.996, 1.0);
                float frost = lerp(0.465, 0.36, edge2 * edge);
                color = lerp(lifted, ice_frost, frost);

                // Curved studio softbox reflection sweeping organically across the upper-left
                // convex surface so even solid #202020 reads as polished, wet curved glass.
                float2 u_cap = (p - body.xy) / max(body.zw, 1.0);
                float diag_tl = u_cap.x * 0.56 + u_cap.y * 0.83;
                float curved_arc = diag_tl + 0.28 * (u_cap.x * u_cap.x - 0.35)
                    + 0.14 * (u_cap.y * u_cap.y);
                float studio_sweep = smoothstep(0.65, -1.15, curved_arc);
                studio_sweep *= studio_sweep;
                float crescent = smoothstep(0.60, 0.0, abs(curved_arc + 0.56));
                crescent = crescent * crescent * smoothstep(0.40, -0.68, u_cap.y);
                float counter_bounce = 0.045 * smoothstep(0.10, 1.25, diag_tl) * edge;

                // Grazing Fresnel bevel luminosity (strictly bright — zero dark inner pillow)
                // with a subtle cool ice-crystal tint along the thick curved glass edge.
                float fresnel_bevel = 0.14 * edge2
                    * (0.50 + 0.50 * saturate(-normal.y * 0.65 - normal.x * 0.35 + 0.35));
                float3 studio_tint = float3(0.975, 0.992, 1.0);
                float3 ice_edge_tint = float3(0.91, 0.968, 1.0);
                float studio_light = 0.055 + 0.145 * studio_sweep + 0.105 * crescent + counter_bounce;
                color = lerp(color, studio_tint, saturate(studio_light));
                color = lerp(color, ice_edge_tint, saturate(fresnel_bevel));
            }
        }

        // Two-layer thick-glass edge optics (iOS 26 crystal depth, zero dark inner pillow):
        // Layer 1: razor-sharp outer specular wire peaking at opposite diagonal corners.
        // Layer 2: soft internal caustic band refracted inside the bevel, focused on opposite corners.
        float across = dot(normal, lighting.xy);
        float diagonal = abs(across);
        float diag2 = diagonal * diagonal;
        float diag4 = diag2 * diag2;
        float corner = saturate(2.0 * abs(normal.x * normal.y));
        float opp_balance = across >= 0.0 ? 1.0 : 0.90;

        float rim_t = saturate(1.0 - depth / (dark ? 1.50 : 1.55));
        float rim_wire = pow(rim_t, 0.78);
        float corner_peak = diag4 * (0.50 + 0.50 * corner) * opp_balance;
        float outer_gloss = (dark ? 1.0 : 1.32) * ((dark ? 0.26 : 0.42) + corner_peak) * rim_wire;

        float caustic_t = saturate(1.0 - abs(depth - 5.6) / 4.4);
        float caustic_bell = caustic_t * caustic_t * (3.0 - 2.0 * caustic_t);
        float caustic_focus = (0.16 + 0.84 * diag2) * (0.34 + 0.66 * corner) * opp_balance;
        float inner_caustic = (dark ? 0.16 : 0.30) * caustic_bell * caustic_focus;

        float3 caustic_tint = dark ? float3(0.94, 0.97, 1.0) : float3(0.93, 0.978, 1.0);
        float3 rim_tint = dark ? float3(1.0, 1.0, 1.0) : float3(0.985, 0.996, 1.0);
        color = lerp(color, caustic_tint, saturate(inner_caustic));
        color = lerp(color, rim_tint, saturate(outer_gloss));
        glass.rgb = color * (coverage * opacity);
        glass.a += coverage * opacity;
        float accent = highlight * selection.a * coverage;
        glass = float4(selection.rgb * accent, accent) + glass * (1.0 - accent);
    }
    return top + glass * (1.0 - top.a);
}
