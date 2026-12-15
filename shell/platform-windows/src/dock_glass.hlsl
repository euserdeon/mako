// Dock glass. Pixel positions and optical parameters are in physical pixels.
// A steep meniscus drives refraction near the lip of the pill.
cbuffer Glass : register(b0) {
    float4 pill;       // center.xy, half-size.xy in the Dock canvas
    float4 geometry;   // radius, smoothing, DPI scale, lens travel
    float4 optics;     // refractive index, dispersion, blur spread, tint level
    float4 lighting;   // direction.xy, specular strength, shadow opacity
    float4 tint;       // neutral RGB, mix
    float4 crop;       // top-left in the Dock canvas, captured width and height
    float4 sampling;   // inverse texture size.xy, quarter-turns, available
    float4 hover;      // pointer in pill-normalized xy, spring amount, spring speed
    float4 cursor;     // excluded embedded cursor: left, top, right, bottom in canvas pixels
    float4 appearance; // dark palette, luminance available, transition fraction, fallback opacity
    float4 material;   // bevel width (DIPs), saturation multiplier, reserved
    float4 frost;      // how much of what is behind is blurred, how far (a deviation, px), from its pixels to `blurred`'s place
    float4 pour_body;  // the launcher pouring out of it: center.xy, half-size.xy in the Dock canvas
    float4 pour_neck;  // the neck it hangs on, the same
    float4 pour_fx;    // their corners, how far they and the Dock run into one (0: apart), how lit it is with them
};

Texture2D<float4> desktop : register(t0);
Texture2D<float4> foreground : register(t1);
Texture2D<float2> backdrop_luminance : register(t2);
Texture2D<float4> blurred : register(t3);
SamplerState bilinear : register(s0);
SamplerState icon_sampler : register(s1);

cbuffer OverlayQuad : register(b1) {
    float4 quad_canvas; // inv_w, inv_h, mode (0=icon, 1=shadow, 2=dot, 3=separator), pad_px
    float4 quad_rect;   // x, y, width, height in canvas pixels
    float4 quad_color;  // RGBA color (dot/separator) or (texel_dx, texel_dy, shadow_alpha, 0)
    float4 quad_extra;  // dot: (shadow_offset_y, shadow_radius_add, shadow_alpha, dot_radius)
};

struct QuadOut {
    float4 pos : SV_Position;
    float2 px : TEXCOORD0;
    float2 uv : TEXCOORD1;
};

QuadOut dock_quad_vertex(uint vertex : SV_VertexID) {
    // 2 triangles covering [quad_rect.xy - pad, quad_rect.xy + quad_rect.zw + pad].
    uint corner = vertex;
    if (vertex == 3) {
        corner = 2;
    } else if (vertex == 4) {
        corner = 1;
    } else if (vertex == 5) {
        corner = 3;
    }
    float2 unit = float2(corner & 1, (corner >> 1) & 1);
    float pad = quad_canvas.w;
    float2 min_p = quad_rect.xy - pad;
    float2 max_p = quad_rect.xy + quad_rect.zw + pad;
    float2 px = lerp(min_p, max_p, unit);
    float2 ndc = float2(px.x * quad_canvas.x * 2.0 - 1.0, 1.0 - px.y * quad_canvas.y * 2.0);
    QuadOut o;
    o.pos = float4(ndc, 0.0, 1.0);
    o.px = px;
    o.uv = (px - quad_rect.xy) / max(quad_rect.zw, 1e-4);
    return o;
}

float4 dock_quad_pixel(QuadOut i) : SV_Target {
    int mode = (int)(quad_canvas.z + 0.5);
    if (mode == 0) {
        // Hardware trilinear mipmapped premultiplied BGRA icon with transparent border AA and opacity.
        return foreground.Sample(icon_sampler, i.uv) * quad_color.a;
    }
    if (mode == 1) {
        // 5-tap blurred icon silhouette elevation shadow (premultiplied black).
        float2 step_uv = quad_color.xy;
        float a_sum = foreground.Sample(icon_sampler, i.uv).a * 2.0
            + foreground.Sample(icon_sampler, i.uv + float2(0.0, -step_uv.y)).a
            + foreground.Sample(icon_sampler, i.uv + float2(0.0, step_uv.y)).a
            + foreground.Sample(icon_sampler, i.uv + float2(-step_uv.x, 0.0)).a
            + foreground.Sample(icon_sampler, i.uv + float2(step_uv.x, 0.0)).a;
        float sh_a = (a_sum / 6.0) * quad_color.z;
        return float4(0.0, 0.0, 0.0, sh_a);
    }
    if (mode == 2) {
        // Running indicator dot: soft drop shadow + crisp AA foreground circle.
        float2 center = quad_rect.xy + quad_rect.zw * 0.5;
        float r = quad_extra.w;
        float sh_d = length(i.px - (center + float2(0.0, quad_extra.x))) - (r + quad_extra.y);
        float sh_a = saturate(0.5 - sh_d) * quad_extra.z;
        float4 sh = float4(0.0, 0.0, 0.0, sh_a);

        float fg_d = length(i.px - center) - r;
        float fg_a = saturate(0.5 - fg_d) * quad_color.a;
        float4 fg = float4(quad_color.rgb * fg_a, fg_a);
        return fg + sh * (1.0 - fg.a);
    }
    // mode == 3: Vertical or horizontal separator with smooth faded tips and 1px AA.
    bool horiz = quad_rect.z > quad_rect.w;
    float along_t = horiz
        ? saturate((i.px.x - quad_rect.x) / max(quad_rect.z, 1.0))
        : saturate((i.px.y - quad_rect.y) / max(quad_rect.w, 1.0));
    float tip_fade = saturate(min(along_t * 5.0, (1.0 - along_t) * 5.0));
    float center_across = horiz
        ? (quad_rect.y + quad_rect.w * 0.5)
        : (quad_rect.x + quad_rect.z * 0.5);
    float across_px = horiz ? i.px.y : i.px.x;
    float across_cov = saturate(1.0 - abs(across_px - center_across));
    float a = quad_color.a * tip_fade * across_cov;
    return float4(quad_color.rgb * a, a);
}

float4 dock_vertex(uint vertex : SV_VertexID) : SV_Position {
    float2 p = float2((vertex << 1) & 2, vertex & 2);
    return float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

float capture_changed(float4 position : SV_Position) : SV_Target {
    int3 p = int3(int2(position.xy), 0);
    if (all(desktop.Load(p).rgb == foreground.Load(p).rgb)) {
        discard;
    }
    return 0.0;
}

// Match the exponent-three corners on the Win32 input mask.
float pill_distance(float2 p, out float2 normal) {
    float radius = min(geometry.x, min(pill.z, pill.w));
    float2 q = abs(p) - pill.zw + radius;
    float2 corner = max(q, 0.0);
    if (min(q.x, q.y) <= 0.0) {
        // Deeper than the corners reach it faces each side a little near the line between them:
        // a wide bevel gets that far, and would show a crease there.
        float turn = max(-max(q.x, q.y), 0.0) * 1.5 + 0.5;
        float across = saturate(0.5 + (q.x - q.y) / (2.0 * turn));
        normal = normalize(float2(across, 1.0 - across)) * (step(0.0, p) * 2.0 - 1.0);
        return max(q.x, q.y) - radius;
    }
    float length2 = length(corner);
    float length3 = pow(dot(corner * corner, corner), 1.0 / 3.0);
    float corner_length = lerp(length2, length3, geometry.y);
    normal = normalize(corner * lerp(1.0, corner / max(length3, 0.001), geometry.y))
        * (step(0.0, p) * 2.0 - 1.0);
    // Scale the implicit distance by the local gradient for uniform antialiasing.
    float gradient = length(lerp(corner / length2, corner * corner / (length3 * length3), geometry.y));
    return (corner_length - radius) / gradient;
}

float liquid_distance(float2 p, out float2 normal) {
    float base = pill_distance(p, normal);
    if (hover.z <= 0.001) {
        return base;
    }

    float scale = geometry.z;
    float radius = (12.0 + 4.0 * hover.w) * scale * hover.z;
    float smoothing = (7.0 + 4.0 * hover.w) * scale * hover.z;
    float2 probe;
    float depth_t;
    if (material.z < 0.5) {
        // Bottom Dock: anchor bulge to the top curved lip.
        float hover_x = (hover.x * 2.0 - 1.0) * pill.z;
        if (abs(p.x - hover_x) > radius * 2.0 + smoothing + 14.0
            || abs(p.y + pill.w) > radius * 1.6 + smoothing + 14.0) {
            return base;
        }
        probe = float2(hover_x, -pill.w);
        depth_t = hover.y;
    } else if (material.z < 1.5) {
        // Left Dock: anchor bulge to the inward right lip.
        float hover_y = (hover.y * 2.0 - 1.0) * pill.w;
        if (abs(p.y - hover_y) > radius * 2.0 + smoothing + 14.0
            || abs(p.x - pill.z) > radius * 1.6 + smoothing + 14.0) {
            return base;
        }
        probe = float2(pill.z, hover_y);
        depth_t = 1.0 - hover.x;
    } else {
        // Right Dock: anchor bulge to the inward left lip.
        float hover_y = (hover.y * 2.0 - 1.0) * pill.w;
        if (abs(p.y - hover_y) > radius * 2.0 + smoothing + 14.0
            || abs(p.x + pill.z) > radius * 1.6 + smoothing + 14.0) {
            return base;
        }
        probe = float2(-pill.z, hover_y);
        depth_t = hover.x;
    }
    float2 outward;
    float edge = pill_distance(probe, outward);
    float2 center = probe - outward * (edge + radius * lerp(0.53, 0.78, depth_t));
    float2 tangent = float2(-outward.y, outward.x);
    float2 local = p - center;
    float2 stretch = float2(1.10 + 0.42 * hover.w, 1.0 - 0.12 * hover.w);
    float2 q = float2(dot(local, tangent), dot(local, outward)) / stretch;
    float q_len = length(q);
    float2 gradient = q / max(q_len, 0.001) / stretch;
    float grad_len = max(length(gradient), 0.58);
    float drop_distance = (q_len - radius) / grad_len;
    float2 drop_normal = (gradient.x * tangent + gradient.y * outward) / grad_len;

    // Polynomial smooth minimum. Blend its gradients as well as its distances.
    float blend = saturate(0.5 + 0.5 * (drop_distance - base) / smoothing);
    float2 blended = lerp(drop_normal, normal, blend);
    normal = blended * rsqrt(max(dot(blended, blended), 0.0001));
    return lerp(drop_distance, base, blend) - smoothing * blend * (1.0 - blend);
}

float round_distance(float2 p, float2 half_size, float radius, out float2 normal) {
    float2 q = abs(p) - half_size + radius;
    float2 sign_p = step(0.0, p) * 2.0 - 1.0;
    if (min(q.x, q.y) <= 0.0) {
        normal = sign_p * (q.x > q.y ? float2(1.0, 0.0) : float2(0.0, 1.0));
        return max(q.x, q.y) - radius;
    }
    float len = length(q);
    normal = q / len * sign_p;
    return len - radius;
}

float join_distance(float d1, float2 n1, float d2, float2 n2, float k, out float2 normal) {
    if (k <= 0.05) {
        normal = d1 <= d2 ? n1 : n2;
        return min(d1, d2);
    }
    float h = saturate(0.5 + 0.5 * (d2 - d1) / k);
    float2 merged = lerp(n2, n1, h);
    normal = merged * rsqrt(max(dot(merged, merged), 0.0001));
    return lerp(d2, d1, h) - k * h * (1.0 - h);
}

// The Dock at `d` and the launcher pouring out of it as one piece of glass, as the launcher's own
// window has it on the other side of the Dock's edge (`menu_glass.hlsl`'s `fused_distance`).
float poured_distance(float2 p, float d, inout float2 normal) {
    float k = pour_fx.z;
    float2 neck_n;
    float neck = round_distance(p - pour_neck.xy, pour_neck.zw, pour_fx.y, neck_n);
    float near = 1.0 - smoothstep(0.96 * k, 1.1 * k, neck);
    if (pour_neck.z <= 0.0 || near <= 0.0) {
        return d;
    }
    float2 body_n;
    float body = round_distance(p - pour_body.xy, pour_body.zw, pour_fx.x, body_n);
    float2 own_n;
    float own = join_distance(body, body_n, neck, neck_n, k, own_n);
    float2 merged_n;
    float merged = join_distance(
        own, own_n, d, normal, k * (1.0 - smoothstep(0.0, 0.96 * k, neck)), merged_n);
    float2 n = lerp(normal, merged_n, near);
    normal = n * rsqrt(max(dot(n, n), 0.0001));
    return lerp(d, merged, near);
}

float2 desktop_place(float2 p) {
    float2 q = clamp(p - crop.xy, 0.5, crop.zw - 0.5);
    float2 cursor_min = cursor.xy - crop.xy;
    float2 cursor_max = cursor.zw - crop.xy;
    if (all(q >= cursor_min) && all(q < cursor_max)) {
        // Some drivers bake the pointer into the desktop image. Redirect these taps to
        // the nearest clean texel, keeping the bilinear footprint outside the pointer.
        float4 neighbors = float4(cursor_min - 0.5, cursor_max + 0.5);
        float4 inside_crop = step(0.5, neighbors) * step(neighbors, crop.zwzw - 0.5);
        float4 distance = lerp(65536.0, abs(neighbors - q.xyxy), inside_crop);
        if (min(distance.x, distance.z) <= min(distance.y, distance.w)) {
            q.x = distance.x <= distance.z ? neighbors.x : neighbors.z;
        } else {
            q.y = distance.y <= distance.w ? neighbors.y : neighbors.w;
        }
    }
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

// What is behind, blurred far and wide (`glass_blur.rs`).
float3 sample_blurred(float2 p) {
    return blurred.SampleLevel(bilinear, desktop_place(p) * frost.zw, 0.0).rgb;
}

// How far a ray is bent `edge` (0 inside, 1 at the lip) into the bevel: tan(thetaI - thetaT) from
// Snell's law, without trig in the pixel shader.
float bend_of(float edge) {
    float sin_i = min(edge * (1.18 - 0.18 * edge), 0.985);
    float sin_t = sin_i / optics.x;
    float cos_i = sqrt(1.0 - sin_i * sin_i);
    float cos_t = sqrt(1.0 - sin_t * sin_t);
    return (sin_i * cos_t - cos_i * sin_t) / (cos_i * cos_t + sin_i * sin_t);
}

// `bevel_smear` and `smeared` in `menu_glass.hlsl`: how much further along the bend what is behind
// has to be blurred, so the edge looks as blurred as the rest, and what is seen then.
float bevel_smear(float edge) {
    if (edge <= 0.0) {
        return 0.0;
    }
    const float h = 0.04;
    float slope = (bend_of(edge) - bend_of(max(edge - h, 0.0))) / h;
    float squeezed = 1.0 - slope * geometry.w / max(material.x * geometry.z, 1.0);
    return min(sqrt(max(squeezed * squeezed - 1.0, 0.0)), 7.0);
}

float3 smeared(float2 center, float2 along, float2 split) {
    if (dot(along, along) + dot(split, split) < 0.25) {
        return sample_blurred(center);
    }
    static const float at[8] = { 0.16, 0.49, 0.89, 1.53, -0.16, -0.49, -0.89, -1.53 };
    float3 sum = 0.0;
    [unroll] for (int i = 0; i < 8; ++i) {
        float2 tap = center + along * at[i];
        sum += float3(
            sample_blurred(tap + split).r, sample_blurred(tap).g, sample_blurred(tap - split).b);
    }
    return sum / 8.0;
}

float2 dock_luminance() : SV_Target {
    // Stratified samples of the real crop. Only one output pixel is drawn per new crop.
    float sum = 0.0;
    [unroll] for (int y = 0; y < 4; ++y) {
        [unroll] for (int x = 0; x < 8; ++x) {
            float2 uv = (float2(x, y) + 0.5) * float2(1.0 / 8.0, 1.0 / 4.0);
            float3 rgb = sample_desktop(crop.xy + uv * crop.zw);
            sum += dot(rgb * rgb, float3(0.2126, 0.7152, 0.0722));
        }
    }
    float target = sqrt(sum / 32.0);
    if (appearance.y <= 0.5) {
        return float2(target, target);
    }
    float2 previous = backdrop_luminance.Load(int3(0, 0, 0));
    return float2(lerp(previous.x, previous.y, appearance.z), target);
}

// What gives the glass its thickness, `depth` DIPs in from an edge where it faces `normal`: light
// that comes in at the top left, runs `reach` DIPs into it and leaves across, at the bottom right,
// and the shade just inside the edge where none does. How much lighter, and how much darker.
float2 glass_light(float2 normal, float depth, float reach) {
    float facing = dot(normal, float2(-0.60, -0.80));
    float lit = facing * facing * (facing > 0.0 ? 1.0 : 0.66);
    float in_it = depth / reach;
    float glow = exp(-3.0 * in_it) * (0.07 + 0.50 * lit * lit);
    float shade = exp(-2.2 * in_it) * (1.0 - exp(-0.7 * depth)) * 0.20 * (1.0 - lit);
    return float2(glow, shade);
}

// The launcher's light (`menu_glass.hlsl`'s `within_reach` with `SHEET_FLOOR`): beside it the Dock
// is the same glass, light over anything, or dark.
float3 beside_launcher(float3 color, bool light) {
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    float3 hue = color - luma;
    float kept;
    if (light) {
        float least = 0.48 + 0.40 * luma;
        kept = 0.5 * (luma + least + sqrt((luma - least) * (luma - least) + 0.004));
        hue *= lerp(1.60, 1.0, saturate(luma * 1.6));
    } else {
        const float most = 0.39;
        kept = max(0.5 * (luma + most - sqrt((luma - most) * (luma - most) + 0.012)), 0.0);
        hue *= lerp(1.10, 0.62, saturate(luma * 1.6));
    }
    return saturate(kept + hue);
}

float4 dock_pixel(float4 position : SV_Position) : SV_Target {
    float2 normal;
    float d = liquid_distance(position.xy - pill.xy, normal);
    float coverage = saturate(0.5 - d);
    float dpi = geometry.z;
    float shadow = saturate(1.0 - max(0.0, d / dpi - normal.y * 4.0) / 24.0);
    shadow = 0.34 * lighting.w * shadow * shadow * shadow * (1.0 - coverage);
    if (pour_fx.z > 0.5) {
        // One piece of glass has no edge, and casts no shadow, where it goes on.
        d = poured_distance(position.xy, d, normal);
        shadow *= 1.0 - saturate(0.5 - d) * smoothstep(0.0, 10.0 * dpi, pour_fx.z);
    }
    float4 glass = float4(0.0, 0.0, 0.0, shadow);
    if (coverage > 0.0) {
        float depth = max(-d, 0.0) / dpi;
        float bevel = material.x;
        // Wider as more of it is asked for: past the default it is more than a hairline.
        float prism_width = 5.88 * max(1.0, optics.y / 0.18);
        float edge = saturate(1.0 - depth / bevel);
        bool light = appearance.x <= 0.5;
        bool adaptive = appearance.y > 0.5;
        float2 crop_pixel = position.xy - crop.xy;
        // After a resize, let uncovered pixels show the compositor backdrop until the new crop arrives.
        bool has_desktop = sampling.w > 0.0 && (!(light || adaptive) ||
            (all(crop_pixel >= 0.5) && all(crop_pixel <= crop.zw - 0.5)));
        float3 base = tint.rgb;
        float opacity = appearance.w;
        if (has_desktop) {
            opacity = 1.0;
            float level = optics.w;
            float blur_spread = optics.z;
            float ambient = 0.0;
            float contrast = 1.0;
            if (adaptive) {
                float2 measured = backdrop_luminance.Load(int3(0, 0, 0));
                ambient = lerp(measured.x, measured.y, appearance.z);
                float brightness = smoothstep(0.16, 0.84, ambient);
                float tint_bias = light ? lerp(0.80, -0.35, brightness) : lerp(-0.30, 2.0, brightness);
                level = saturate(level + level * (1.0 - level) * tint_bias);
                float blur_bias = light ? lerp(1.55, 0.55, brightness) : lerp(0.45, 1.65, brightness);
                blur_spread *= 1.0 + min(level, 0.20) * blur_bias;
                float compression = light ? lerp(0.36, 0.14, brightness) : lerp(0.22, 0.60, brightness);
                contrast -= min(level, 0.55) * compression;
            }
            float2 offset = -normal * bend_of(edge) * geometry.w;
            float2 center = position.xy + offset;
            float2 smear = normal * bevel_smear(edge);
            // As blurred at its edge as anywhere else.
            float2 blur = blur_spread * 1.32 * float2(1.0, 0.62) + smear * blur_spread;
            float3 middle = sample_desktop(center);
            float3 soft = sample_desktop(center + blur) + sample_desktop(center - blur);
            // Keep the extra channel taps in the original narrow sampling band.
            float2 split = float2(0.0, 0.0);
            if (depth < prism_width) {
                float u = depth / prism_width;
                split = offset * (optics.y * (1.0 - u * u));
                middle.r = sample_desktop(center + split).r;
                middle.b = sample_desktop(center - split).b;
                soft.r = sample_desktop(center + split + blur).r + sample_desktop(center + split - blur).r;
                soft.b = sample_desktop(center - split + blur).b + sample_desktop(center - split - blur).b;
            }
            float3 refracted = middle * 0.59 + soft * 0.205;
            if (frost.x > 0.0) {
                refracted = lerp(refracted, smeared(center, smear * frost.y, split), frost.x);
            }
            float luminance = dot(refracted, float3(0.2126, 0.7152, 0.0722));
            refracted = saturate(lerp(luminance, refracted, 1.19 * material.y));
            if (adaptive) {
                refracted = lerp(ambient, refracted, contrast);
            }
            float tint_strength = level * lerp(light ? 0.52 : 0.60, 1.0, level);
            base = lerp(refracted, tint.rgb, light ? 0.42 * tint.a : max(tint_strength, tint.a));
            if (light) {
                // Apply the same linear-light screen approximation from center to rim.
                float3 screen_tint = saturate(tint.rgb / 0.97);
                base = sqrt(lerp(base * base, screen_tint * screen_tint, tint_strength));
            }
        }
        if (pour_fx.w > 0.0) {
            base = lerp(base, beside_launcher(base, light), pour_fx.w);
        }
        float2 inner = saturate(glass_light(normal, depth, 11.0) * lighting.z);
        base = lerp(base * (1.0 - inner.y), 1.0, inner.x);
        float alignment = dot(normal, lighting.xy);
        float diagonal = alignment * alignment;
        float corner = saturate(2.0 * abs(normal.x * normal.y));
        float directional = diagonal * diagonal;
        directional *= (0.49 + 0.51 * corner) * (alignment >= 0.0 ? 1.0 : 0.88);
        float rim = saturate(1.0 - depth / 1.55);
        float specular = lighting.z * rim * (0.22 + 1.15 * directional);
        base = lerp(base, 1.0, saturate(specular));
        glass.rgb = base * (coverage * opacity);
        glass.a += coverage * opacity;
    }
    return glass;
}
