// Dock glass. Pixel positions and optical parameters are in physical pixels.
// A steep meniscus drives refraction near the lip of the pill.
cbuffer Glass : register(b0) {
    float4 pill;       // center.xy, half-size.xy in the Dock canvas
    float4 geometry;   // radius, smoothing, DPI scale, how far the lip of the lens looks in (px)
    float4 optics;     // refractive index, dispersion, blur spread, tint level
    float4 lighting;   // direction.xy, specular strength, shadow opacity
    float4 tint;       // neutral RGB, mix
    float4 crop;       // top-left in the Dock canvas, captured width and height
    float4 sampling;   // inverse texture size.xy, quarter-turns, available
    float4 hover;      // pointer in pill-normalized xy, spring amount, spring speed
    float4 cursor;     // excluded embedded cursor: left, top, right, bottom in canvas pixels
    float4 appearance; // dark palette, luminance available, transition fraction, fallback opacity
    float4 material;   // how wide the lens is (DIPs), saturation multiplier, reserved
    float4 frost;      // how much of what is behind is blurred, how far (a deviation, px), from its pixels to `blurred`'s place
    float4 pour_body;  // the launcher pouring out of it: center.xy, half-size.xy in the Dock canvas
    float4 pour_neck;  // the neck it hangs on, the same
    float4 pour_fx;    // their corners, how far they and the Dock run into one (0: apart), unused
    float4 dock_edge;  // the light on its edge: where it falls (0 top and foot, 1 all round, 2 nowhere), how bright, how wide (DIPs), the rim light setting
};

Texture2D<float4> desktop : register(t0);
Texture2D<float4> foreground : register(t1);
Texture2D<float2> backdrop_luminance : register(t2);
Texture2D<float4> blurred : register(t3);
SamplerState bilinear : register(s0);
SamplerState icon_sampler : register(s1);

cbuffer OverlayQuad : register(b1) {
    float4 quad_canvas; // inv_w, inv_h, mode (0=icon, 1=shadow, 2=badge, 3=light), pad_px
    float4 quad_rect;   // x, y, width, height in canvas pixels
    float4 quad_color;  // RGBA color (badge), light (light) or (texel_dx, texel_dy, shadow_alpha, 0)
    float4 quad_extra;  // badge: (shadow_offset_y, shadow_radius_add, shadow_alpha, radius); light: (0, 0, 0, radius)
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
        // Attention badge: soft drop shadow + crisp AA foreground circle.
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
    // mode == 3: light added to what is there already, or taken from it (which one is the blend
    // state's to say): the line between two parts of the Dock or, with a radius, a running app's dot.
    float cover;
    if (quad_extra.w > 0.0) {
        cover = saturate(0.5 + quad_extra.w - length(i.px - (quad_rect.xy + quad_rect.zw * 0.5)));
    } else {
        float2 within = min(i.px + 0.5, quad_rect.xy + quad_rect.zw) - max(i.px - 0.5, quad_rect.xy);
        cover = saturate(within.x) * saturate(within.y);
    }
    return float4(quad_color.rgb * cover, 0.0);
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

// Continuous squircle corners (`geometry.y` 1 = quartic superellipse with 1.35x corner reach,
// relaxing smoothly to circular arcs on full capsules/circles), matching the Win32 input mask.
float continuous_rect_distance(
    float2 p,
    float2 half_size,
    float radius,
    float strength,
    out float2 normal
) {
    float min_half = max(min(half_size.x, half_size.y), 1.0);
    float r0 = clamp(radius, 0.0, min_half);
    float round_ratio = r0 / min_half;
    float sq_mix = (1.0 - smoothstep(0.72, 0.94, round_ratio)) * saturate(strength);
    float r = min(r0 * (1.0 + 0.35 * sq_mix), min_half);
    float2 q = abs(p) - half_size + r;
    float2 sign_p = step(0.0, p) * 2.0 - 1.0;
    if (min(q.x, q.y) <= 0.0) {
        // Deeper than the corners reach it faces each side a little near the line between them:
        // a wide bevel gets that far, and would show a crease there.
        float turn = max(-max(q.x, q.y), 0.0) * 1.5 + 0.5;
        float across = saturate(0.5 + (q.x - q.y) / (2.0 * turn));
        normal = normalize(float2(across, 1.0 - across)) * sign_p;
        return max(q.x, q.y) - r;
    }
    float dist2 = length(q);
    float2 norm2 = q / dist2 * sign_p;
    float d2 = dist2 - r;
    if (r <= 0.0001 || sq_mix <= 0.001) {
        normal = norm2;
        return d2;
    }
    float2 q2 = q * q;
    float dist4 = sqrt(sqrt(dot(q2, q2)));
    float2 gradient = q * q2 / max(dist4 * dist4 * dist4, 1e-6);
    float slope = max(length(gradient), 1e-6);
    float2 norm4 = gradient * sign_p / slope;
    float d4 = (dist4 - r) / slope;
    normal = normalize(lerp(norm2, norm4, sq_mix));
    return lerp(d2, d4, sq_mix);
}

float pill_distance(float2 p, out float2 normal) {
    return continuous_rect_distance(p, pill.zw, geometry.x, geometry.y, normal);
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
    return continuous_rect_distance(p, half_size, radius, 1.0, normal);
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

// How far (pixels) the Dock's glass bends what is seen through it, `depth` DIPs in from its edge, as
// measured on macOS Tahoe's Dock: its edge is a quarter of a circle 20 DIPs wide, whose lip looks 60
// further in and whose foot looks straight through (`DockTheme::dock_lens`). `slope`: how much what is
// seen is squeezed there, in pixels to the pixel.
float lens_of(float depth, out float slope) {
    float wide = max(min(material.x, min(pill.z, pill.w) / geometry.z), 0.01);
    float u = min(saturate(1.0 - depth / wide), 0.998);
    float rise = sqrt(1.0 - u * u);
    slope = geometry.w / (wide * geometry.z) * u / rise;
    return geometry.w * (1.0 - rise);
}

// What is behind at `center`, blurred far and wide (`smeared` in `menu_glass.hlsl`).
float3 smeared(float2 center, float2 along, float2 split) {
    if (dot(along, along) + dot(split, split) < 0.25) {
        return sample_blurred(center);
    }
    static const float at[8] = { 0.16, 0.49, 0.89, 1.53, -0.16, -0.49, -0.89, -1.53 };
    float3 sum = 0.0;
    [branch] if (dot(split, split) > 0.0) {
        [unroll] for (int i = 0; i < 8; ++i) {
            float2 tap = center + along * at[i];
            sum += float3(sample_blurred(tap + split).r, sample_blurred(tap).g,
                sample_blurred(tap - split).b);
        }
    } else {
        [unroll] for (int j = 0; j < 8; ++j) {
            sum += sample_blurred(center + along * at[j]);
        }
    }
    return sum / 8.0;
}

// What is behind at `center`, blurred by `spread` pixels (a deviation), and `along` further that way,
// its colours `split` apart.
float3 softened(float2 center, float spread, float2 along, float2 split) {
    // Unrolled, where each tap goes and what it weighs are worked out as this is compiled.
    float3 sum = 0.0;
    float taken = 0.0;
    [branch] if (dot(split, split) > 0.01) {
        [unroll] for (int i = 0; i < 16; ++i) {
            float2 way;
            sincos(2.39996 * i, way.y, way.x);
            float far = sqrt((i + 0.5) / 16.0) * 2.1;
            float weight = exp(-0.5 * far * far);
            float2 tap = center + way * (far * spread) + along * (way.x * far);
            sum += weight * float3(sample_desktop(tap + split).r, sample_desktop(tap).g,
                sample_desktop(tap - split).b);
            taken += weight;
        }
    } else {
        [unroll] for (int j = 0; j < 16; ++j) {
            float2 way;
            sincos(2.39996 * j, way.y, way.x);
            float far = sqrt((j + 0.5) / 16.0) * 2.1;
            float weight = exp(-0.5 * far * far);
            sum += weight
                * sample_desktop(center + way * (far * spread) + along * (way.x * far));
            taken += weight;
        }
    }
    return sum / taken;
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

// The glass of macOS's Dock, as measured on it: light glass keeps three quarters of how light what
// is behind is and adds a little to the dark, dark glass takes most from the light. All of that is
// there at the theme's own tone; with less of it the glass is clearer, with more it fills with its
// colour. `veil` is that colour over the neutral one: 1 unless one is chosen.
float3 glass_face(float3 c, bool dark, float level, float4 colour) {
    float own = dark ? 0.055 : 0.12;
    float much = saturate(level / own);
    float over = saturate((level - own) / (1.0 - own));
    if (dark) {
        float luma = dot(c, float3(0.2126, 0.7152, 0.0722));
        float3 face = (c * (1.0 - 0.25 * luma) * 0.87 + 0.05 * colour.rgb / 0.055) * 0.98;
        return lerp(lerp(c, face, much), colour.rgb, max(over, colour.a));
    }
    float3 veil = colour.rgb / 0.97;
    float3 face = (c * 0.75 + 0.15) * lerp(1.0, veil, 0.55);
    return lerp(lerp(c, face, much), colour.rgb, over);
}

// The Dock's glass, as measured on macOS Tahoe's: it draws what is behind it together, up to a light
// grey in light and down in dark, as much in every colour, and leaves its colours nearly as strong as
// they are. `c` is a quarter more colourful than what is behind. Its settings do what they do to
// every other glass (`glass_face`).
float3 dock_face(float3 c, bool dark, float level, float4 colour) {
    float own = dark ? 0.055 : 0.12;
    float much = saturate(level / own);
    float over = saturate((level - own) / (1.0 - own));
    float luma = dot(c, float3(0.2126, 0.7152, 0.0722));
    if (dark) {
        // A chosen colour weighs as much here as in the other glass.
        float3 deep = 0.719 * luma + 0.738 * (c - luma) + 0.0165 + 0.049 * colour.rgb / 0.055;
        return saturate(lerp(lerp(c, deep, much), colour.rgb, max(over, colour.a)));
    }
    float3 veil = colour.rgb / 0.97;
    float3 face = (0.652 * luma + 0.2286 + 0.733 * (c - luma)) * lerp(1.0, veil, 0.55);
    return saturate(lerp(lerp(c, face, much), colour.rgb, over));
}

// The light on the edge of a pane, `depth` DIPs in from where it faces `normal`, as on macOS: it
// falls from straight above and leaves straight below, a line about one DIP wide of what is seen
// through the glass, much lighter, which dies away around the corners; a little of it runs some DIPs
// into the glass. `around`: how much of the line there is at the sides too (a menu's has some).
float3 edge_light(float3 color, float2 normal, float depth, float much, float around) {
    float turned = abs(normal.y);
    float lobe = max(saturate((turned - 0.174) / 0.826), around);
    float lip = lobe * pow(saturate(1.0 - depth / 1.6), 1.3);
    float spill = saturate((turned - 0.62) / 0.38) * 0.19 * exp(-depth / 2.6);
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    float3 lit = saturate(luma * 1.15 + 0.28 + (color - luma) * 1.5);
    return lerp(color, lit, saturate((lip + spill) * much));
}

// The fine dark line along a pane, `d` DIPs out from it: on the Dock only at its sides, where no
// light falls (half of what is behind is left there on macOS 27's), and all along a menu (`around`).
float contact(float2 normal, float d, float around) {
    float side = max(saturate((abs(normal.x) - 0.26) / 0.74), around);
    return 0.49 * side * saturate(1.0 - abs(d - 0.25) / 0.60);
}

// The light on the edge of the Dock, `inside` pixels in from where it faces `normal`, as the edge
// settings have it (`dock_edge`: where it falls, how bright, how wide in DIPs, the rim light setting).
// All round it is as measured on macOS Tahoe's Dock: a line a point wide of light added to what is
// seen there, as much to each colour: in light a third of what is missing to white, in `dark` about
// half as much, and nearly as much whatever is behind. It comes from above on the
// left: a little more of it there, a little less across, and next to none at the other two corners.
float3 dock_rim(float3 color, float2 normal, float inside, float dpi, float much, bool dark) {
    if (dock_edge.x > 1.5) {
        return color;
    }
    if (dock_edge.x < 0.5) {
        float depth = inside / (dpi * max(dock_edge.z, 0.1));
        return edge_light(color, normal, depth, much * dock_edge.y, 0.0);
    }
    float toward = dot(normal, float2(-0.70711, -0.70711));
    float lit = 0.33 * smoothstep(0.3, 0.7, abs(toward)) + 0.03 * toward;
    float there = saturate(dock_edge.z * dpi - inside + 0.5);
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    float room = dark ? 0.43 - 0.21 * luma : 1.0 - luma;
    return saturate(color + max(lit, 0.0) * there * dock_edge.y * dock_edge.w * room);
}

float4 dock_pixel(float4 position : SV_Position) : SV_Target {
    float2 normal;
    float d = liquid_distance(position.xy - pill.xy, normal);
    float coverage = saturate(0.5 - d);
    float dpi = geometry.z;
    float shadow = saturate(1.0 - max(0.0, d / dpi - normal.y * 4.0) / 24.0);
    float dark_line = dock_edge.x < 0.5 ? contact(normal, d / dpi, 0.0) : 0.0;
    shadow = (0.34 * lighting.w * shadow * shadow * shadow + dark_line) * (1.0 - coverage);
    if (pour_fx.z > 0.5) {
        // One piece of glass has no edge, and casts no shadow, where it goes on.
        d = poured_distance(position.xy, d, normal);
        shadow *= 1.0 - saturate(0.5 - d) * smoothstep(0.0, 10.0 * dpi, pour_fx.z);
    }
    float4 glass = float4(0.0, 0.0, 0.0, shadow);
    if (coverage > 0.0) {
        float depth = max(-d, 0.0) / dpi;
        // macOS Tahoe's Dock keeps its colours together, and so does the setting's default: past that
        // they come apart, further in the more of it is asked for.
        float apart = max(optics.y - 0.18, 0.0);
        float prism_width = 5.88 * max(1.0, optics.y / 0.18);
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
            float squeezed;
            float2 offset = -normal * lens_of(depth, squeezed);
            // Next to clear glass would show what it squeezes in broken bits.
            blur_spread = max(blur_spread, 0.35 * min(squeezed, 8.0));
            float2 center = position.xy + offset;
            float2 split = float2(0.0, 0.0);
            if (apart > 0.0 && depth < prism_width) {
                float u = depth / prism_width;
                split = -normal * apart * 36.0 * dpi * (1.0 - u * u);
            }
            float3 refracted = 0.0;
            // Where the wide blur covers it whole, nothing of this one would be seen.
            [branch] if (frost.x < 1.0) {
                refracted = softened(center, blur_spread, float2(0.0, 0.0), split);
            }
            if (frost.x > 0.0) {
                refracted = lerp(refracted, smeared(center, float2(0.0, 0.0), split), frost.x);
            }
            float luminance = dot(refracted, float3(0.2126, 0.7152, 0.0722));
            refracted = lerp(luminance, refracted, 1.25 * material.y);
            if (adaptive) {
                refracted = lerp(ambient, refracted, contrast);
            }
            base = dock_face(refracted, !light, level, tint);
        }
        // Deeper in no light of the rim is left.
        [branch] if (depth < 16.0) {
            base = dock_rim(base, normal, depth * dpi, dpi, lighting.z, !light);
        }
        glass.rgb = base * (coverage * opacity);
        glass.a += coverage * opacity;
    }
    return glass;
}
