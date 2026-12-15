cbuffer MenuGlass : register(b0) {
    float4 body;       // center.xy, half-size.xy of the morphing menu body
    float4 stem;       // dock_origin_x, dock_lip_y, k_dock (capillary meniscus radius), k_neck (body-pearl merge radius)
    float4 geometry;   // DPI scale, body radius, blur multiplier, dark theme
    float4 hover;      // center.xy, half-size.xy
    float4 lighting;   // key light.xy, hover radius, hover amount
    float4 tint;       // sRGB, tint strength
    float4 selection;  // sRGB blue, opacity
    float4 crop;       // desktop crop origin relative to popup, width and height
    float4 sampling;   // reciprocal texture size, rotation, has desktop
    float4 morph_fx;   // open_alpha (0..1), mat_t (0..1), meniscus_active (0..1), standard_menu (0..1)
    float4 bead;       // unified liquid pearl inside/detaching from neck: center.xy, radius, unused
    float4 material;   // shadow, adaptive mode, unused, unused
    float4 tiles_info; // tile count (0: the single `body`), blend radius (px), one sheet (0..1), sheet radius (px)
    float4 tiles[12];  // per tile: center.xy, half-size.xy
    float4 tile_fx[12]; // per tile: corner radius, lift (0..1), unused, unused
    float4 dock_pill;   // drawn just as the Dock (0/1), the Dock's lens travel (px), blur spread (px), tint level
    float4 dock_optics; // the Dock's IOR, dispersion, bevel width (DIPs), saturation
    float4 dock_tint;   // the Dock's tint sRGB, mix
    float4 dock_light;  // the Dock's specular, shadow opacity, opacity without a backdrop, unused
    float4 drop_lead;   // a drop of glass on it (`GlassDrop`): its front's centre.xy, half-size.xy
    float4 drop_tail;   // its back's centre.xy, half-size.xy
    float4 drop_neck;   // its waist's half height, y the foreground shows without glass from (0: none), front corner radius, alpha (0: none)
    float4 drop_optics; // lens travel (px), bevel (DIPs), back corner radius, unused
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
    float dist2 = length(q);
    float2 norm2 = q / dist2 * sign_p;
    float d2 = dist2 - radius;
    if (!squircle) {
        normal = norm2;
        return d2;
    }
    // Automatically morph from a true spherical water drop (exponent 2) when radius fills the
    // half-size into a crisp exponent-4 squircle as the droplet blooms into the menu card.
    float round_ratio = radius / max(min(half_size.x, half_size.y), 1.0);
    float sq_mix = 1.0 - smoothstep(0.58, 0.92, round_ratio);
    if (sq_mix <= 0.001) {
        normal = norm2;
        return d2;
    }
    float2 q2 = q * q;
    float dist4 = sqrt(sqrt(dot(q2, q2)));
    float2 gradient = q * q2 / (dist4 * dist4 * dist4);
    float slope = length(gradient);
    float2 norm4 = gradient * sign_p / slope;
    float d4 = (dist4 - radius) / slope;
    normal = normalize(lerp(norm2, norm4, sq_mix));
    return lerp(d2, d4, sq_mix);
}

float smin_with_normal(
    float d1,
    float2 n1,
    float d2,
    float2 n2,
    float k,
    out float2 out_n
) {
    if (k <= 0.05) {
        if (d1 <= d2) {
            out_n = n1;
            return d1;
        }
        out_n = n2;
        return d2;
    }
    float h = saturate(0.5 + 0.5 * (d2 - d1) / k);
    float2 merged = lerp(n2, n1, h);
    out_n = merged * rsqrt(max(dot(merged, merged), 0.0001));
    return lerp(d2, d1, h) - k * h * (1.0 - h);
}

// Single unified C1 distance field for the entire liquid mass:
// 1) `body` (the Context Menu itself, temporarily assuming a spherical/teardrop form),
// 2) `bead` (the neck/recoil mass continuously fused into `body` via `k_neck`),
// 3) the horizontal Dock top edge (`y >= dock_lip_y`) merged via `k_dock` so a true concave
//    capillary meniscus pulls tangentially out of the Dock without any separate floating oval.
float menu_distance(float2 p, out float2 normal) {
    float d = rounded_distance(p - body.xy, body.zw, geometry.y, true, normal);
    if (bead.z > 0.15) {
        float2 offset = p - bead.xy;
        float len = max(length(offset), 0.0001);
        float bead_d = len - bead.z;
        float2 bead_n = offset / len;
        d = smin_with_normal(d, normal, bead_d, bead_n, stem.w, normal);
    }
    if (stem.z > 0.15 && stem.y > 0.0) {
        // Horizontal Dock shelf half-plane (`d = dock_lip_y - p.y`, outward normal = up).
        // Gently confined horizontally around `dock_origin_x` so distant edges stay untouched.
        float dx = max(abs(p.x - stem.x) - max(body.z, 44.0 * geometry.x), 0.0);
        float dy = stem.y - p.y;
        float2 shelf_n;
        float shelf_d;
        if (dx > 0.0 && dy > 0.0) {
            shelf_d = length(float2(dx, dy));
            shelf_n = float2(p.x >= stem.x ? dx : -dx, -dy) / max(shelf_d, 0.0001);
        } else if (dx > dy) {
            shelf_d = dx;
            shelf_n = float2(p.x >= stem.x ? 1.0 : -1.0, 0.0);
        } else {
            shelf_d = dy;
            shelf_n = float2(0.0, -1.0);
        }
        d = smin_with_normal(d, normal, shelf_d, shelf_n, stem.z, normal);
    }
    return d;
}

// Separate glass pieces (a Control Center's modules), each its own lens: the nearest piece gives
// the distance, its normal and its shape, so every piece refracts, shades and casts its own shadow.
// As they pour out of one droplet (or gather back into it), `tiles_info.y` > 0 melts the pieces
// within that many pixels of each other into one liquid, with bridges that stretch and pinch off,
// and `tiles_info.z` > 0 morphs them toward one sheet over all of them: a rounded rectangle with
// `tiles_info.w`-pixel corners, shaped and lit as one piece of glass.
float tiles_distance(float2 p, out float2 normal, out float4 shape, out float lift) {
    float best = 1.0e6;
    normal = float2(0.0, -1.0);
    shape = tiles[0];
    lift = 0.0;
    float blend = tiles_info.y;
    float merged = 1.0e6;
    float2 merged_n = normal;
    int count = (int)tiles_info.x;
    [loop] for (int i = 0; i < 12; i++) {
        if (i >= count) {
            break;
        }
        float4 tile = tiles[i];
        float2 n;
        float d = rounded_distance(p - tile.xy, tile.zw, tile_fx[i].x, true, n);
        if (d < best) {
            best = d;
            normal = n;
            shape = tile;
            lift = tile_fx[i].y;
        }
        if (blend > 0.05) {
            merged = smin_with_normal(merged, merged_n, d, n, blend, merged_n);
        }
    }
    float dist = best;
    if (blend > 0.05) {
        // Pieces piled on one another swell no more than two merging would.
        normal = merged_n;
        dist = max(merged, best - 0.25 * blend);
    }
    float sheet = saturate(tiles_info.z);
    if (sheet > 0.001) {
        // One sheet over all the pieces, shaped and lit as one, so neither its outline nor its
        // light shows where the pieces meet.
        float2 lo = float2(1.0e6, 1.0e6);
        float2 hi = float2(-1.0e6, -1.0e6);
        [loop] for (int j = 0; j < 12; j++) {
            if (j >= count) {
                break;
            }
            lo = min(lo, tiles[j].xy - tiles[j].zw);
            hi = max(hi, tiles[j].xy + tiles[j].zw);
        }
        float4 whole = float4((lo + hi) * 0.5, (hi - lo) * 0.5);
        float2 whole_n;
        float whole_d = rounded_distance(
            p - whole.xy, whole.zw, min(tiles_info.w, min(whole.z, whole.w)), true, whole_n);
        dist = lerp(dist, whole_d, sheet);
        float2 n = lerp(normal, whole_n, sheet);
        normal = n * rsqrt(max(dot(n, n), 0.0001));
        shape = lerp(shape, whole, sheet);
    }
    return dist;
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

// The Dock's glass (`dock_glass.hlsl`'s `dock_pixel`), in the parts every surface shares, so the
// glass settings mean the same everywhere.

// How far a ray is bent `edge` (0 inside, 1 at the lip) into the bevel: tan(thetaI - thetaT) from
// Snell's law.
float dock_bend(float edge) {
    float sin_i = min(edge * (1.18 - 0.18 * edge), 0.985);
    float sin_t = sin_i / dock_optics.x;
    float cos_i = sqrt(1.0 - sin_i * sin_i);
    float cos_t = sqrt(1.0 - sin_t * sin_t);
    return (sin_i * cos_t - cos_i * sin_t) / (cos_i * cos_t + sin_i * sin_t);
}

// What the glass lets through, tinted at `level`.
float3 dock_tinted(float3 refracted, bool dark, float level) {
    float tint_strength = level * lerp(dark ? 0.60 : 0.52, 1.0, level);
    float3 base = lerp(refracted, dock_tint.rgb, dark ? tint_strength : 0.42 * dock_tint.a);
    if (!dark) {
        float3 screen_tint = saturate(dock_tint.rgb / 0.97);
        base = sqrt(lerp(base * base, screen_tint * screen_tint, tint_strength));
    }
    return base;
}

// The light along the edge, `depth` DIPs in.
float dock_rim(float2 normal, float depth) {
    float alignment = dot(normal, float2(-0.60, -0.80));
    float diagonal = alignment * alignment;
    float corner = saturate(2.0 * abs(normal.x * normal.y));
    float directional = diagonal * diagonal;
    directional *= (0.49 + 0.51 * corner) * (alignment >= 0.0 ? 1.0 : 0.88);
    float rim = saturate(1.0 - depth / 1.55);
    return dock_light.x * rim * (0.22 + 1.15 * directional);
}

// The Dock's outline (`pill_distance` there): straight sides and exponent-three corners.
float dock_outline(float2 p, float2 half_size, float radius, out float2 normal) {
    float2 q = abs(p) - half_size + radius;
    float2 sign_p = step(0.0, p) * 2.0 - 1.0;
    if (min(q.x, q.y) <= 0.0) {
        normal = (q.x >= q.y ? float2(1.0, 0.0) : float2(0.0, 1.0)) * sign_p;
        return max(q.x, q.y) - radius;
    }
    float len = pow(dot(q * q, q), 1.0 / 3.0);
    float2 gradient = q * q / (len * len);
    float slope = length(gradient);
    normal = gradient / slope * sign_p;
    return (len - radius) / slope;
}

// A surface drawn just as the Dock is: its lens, blur, tint, rim light and shadow. `shift` moves
// where it looks through (a drop lying on it).
float4 dock_pill_pixel(float2 p, float d, float2 normal, bool dark, float2 shift) {
    float coverage = saturate(0.5 - d);
    float dpi = geometry.x;
    float shadow = saturate(1.0 - max(0.0, d / dpi - normal.y * 4.0) / 24.0);
    shadow = 0.34 * dock_light.y * shadow * shadow * shadow * (1.0 - coverage);
    float4 glass = float4(0.0, 0.0, 0.0, shadow);
    if (coverage <= 0.0) {
        return glass;
    }
    float depth = max(-d, 0.0) / dpi;
    float edge = saturate(1.0 - depth / dock_optics.z);
    const float prism_width = 5.88;
    float3 base = dock_tint.rgb;
    float opacity = dock_light.z;
    if (sampling.w > 0.0) {
        opacity = 1.0;
        float bend = dock_bend(edge);
        float2 offset = -normal * bend * dock_pill.y;
        float2 center = p + offset + shift;
        float2 blur = dock_pill.z * lerp(1.32, 0.83, edge) * float2(1.0, 0.62);
        float3 middle = sample_desktop(center);
        float3 soft = sample_desktop(center + blur) + sample_desktop(center - blur);
        if (depth < prism_width) {
            float u = depth / prism_width;
            float2 split = offset * (dock_optics.y * (1.0 - u * u));
            middle.r = sample_desktop(center + split).r;
            middle.b = sample_desktop(center - split).b;
        }
        float sharpness = lerp(0.59, 0.86, edge);
        float3 refracted = middle * sharpness + soft * ((1.0 - sharpness) * 0.5);
        float luminance = dot(refracted, float3(0.2126, 0.7152, 0.0722));
        refracted = saturate(lerp(luminance, refracted, 1.19 * dock_optics.w));
        base = dock_tinted(refracted, dark, dock_pill.w);
    }
    base = lerp(base, 1.0, saturate(dock_rim(normal, depth)));
    glass.rgb = base * (coverage * opacity);
    glass.a += coverage * opacity;
    return glass;
}

// The drop: one piece of liquid from its back to its front, as tall as each end at that end and
// pinched to its waist half way between them (`sin^2`), its ends rounded. At rest both ends are
// the same rounded square. Not quite a distance where its height changes: `with_drop` divides it
// by its slope where that matters, at its edge.
float drop_distance(float2 p) {
    bool lead_right = drop_lead.x >= drop_tail.x;
    float4 left = lead_right ? drop_tail : drop_lead;
    float4 right = lead_right ? drop_lead : drop_tail;
    float left_r = lead_right ? drop_optics.z : drop_neck.z;
    float right_r = lead_right ? drop_neck.z : drop_optics.z;
    float span = right.x - left.x;
    float t = span > 0.5 ? saturate((p.x - left.x) / span) : 0.5;
    float h = lerp(left.w, right.w, t);
    float pinch = sin(3.14159265 * t);
    h -= max(h - drop_neck.x, 0.0) * pinch * pinch;
    float x0 = left.x - left.z;
    float x1 = right.x + right.z;
    float2 c = float2((x0 + x1) * 0.5, lerp(left.y, right.y, t));
    float2 half_size = float2((x1 - x0) * 0.5, h);
    float r = min(lerp(left_r, right_r, t), min(half_size.x, half_size.y));
    float2 q = abs(p - c) - half_size + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

// `under`, the glass at `p`, with the drop lying on it: the glass seen through the drop (bent at
// its edge, as through a lens), whiter, lit along its top, and the drop's shadow around it.
float4 with_drop(float2 p, float d, float2 normal, bool dark, float4 under) {
    float dpi = geometry.x;
    float dd = drop_distance(p);
    // Its slope at its edge: there it is made a distance (for an even edge) and gives the normal
    // the lens bends along. Deeper in, neither is needed.
    float2 n = float2(0.0, 1.0);
    if (dd > -drop_optics.y * dpi && dd < 2.0) {
        float2 e = float2(1.0, 0.0);
        float2 g = float2(
            drop_distance(p + e.xy) - drop_distance(p - e.xy),
            drop_distance(p + e.yx) - drop_distance(p - e.yx)) * 0.5;
        float slope = length(g);
        if (slope > 1e-4) {
            n = g / slope;
            dd /= max(slope, 1.0);
        }
    }
    // On the glass only, and only as much as the drop is there.
    float a = drop_neck.w * saturate(0.5 - d);
    float cov = saturate(0.5 - dd);
    float reach = 9.0 * dpi;
    float far = saturate(drop_distance(p - float2(0.0, 2.5 * dpi)) / reach);
    float soft = (1.0 - far) * (1.0 - far);
    float4 color = under;
    color.rgb *= 1.0 - (dark ? 0.30 : 0.13) * soft * (1.0 - cov) * a;
    if (cov <= 0.0) {
        return color;
    }
    float depth = max(-dd, 0.0) / dpi;
    float edge = saturate(1.0 - depth / drop_optics.y);
    float2 shift = float2(0.0, 0.0);
    if (edge > 0.0) {
        float bend = dock_bend(edge);
        shift = -n * bend * drop_optics.x;
    }
    float4 through = dock_pill_pixel(p, d, normal, dark, shift);
    float top_y = min(drop_lead.y - drop_lead.w, drop_tail.y - drop_tail.w);
    float height = max(max(drop_lead.w, drop_tail.w) * 2.0, 1.0);
    float down = saturate((p.y - top_y) / height);
    float fill = (dark ? 0.16 : 0.44) * (1.16 - 0.36 * down);
    through.rgb = lerp(through.rgb, through.aaa, fill);
    float band = saturate(1.0 - depth / 1.2);
    float lit = lerp(dark ? 0.07 : 0.22, dark ? 0.46 : 0.92, (1.0 - down) * (1.0 - down));
    through.rgb = lerp(through.rgb, through.aaa, band * lit);
    return lerp(color, through, cov * a);
}

float4 menu_pixel(float4 position : SV_Position) : SV_Target {
    float2 p = position.xy;
    float4 top = foreground.Load(int3(int2(p), 0));
    float highlight = 0.0;
    if (lighting.w > 0.001 && all(abs(p - hover.xy) < hover.zw + 0.5)) {
        float2 hover_normal;
        float hd = rounded_distance(p - hover.xy, hover.zw, lighting.z, false, hover_normal);
        highlight = lighting.w * saturate(0.5 - hd);
    }

    float dpi = geometry.x;
    bool dark = geometry.w > 0.5;
    float open_alpha = morph_fx.x > 0.0 ? saturate(morph_fx.x) : 1.0;
    float mat_t = morph_fx.x > 0.0 ? saturate(morph_fx.y) : 1.0;
    float meniscus_active = morph_fx.x > 0.0 ? saturate(morph_fx.z) : 0.0;
    float standard_menu = morph_fx.x > 0.0 ? saturate(morph_fx.w) : 0.0;
    float dock_lip_y = stem.y;
    float2 normal;
    float4 shape = body;
    float lift = 0.0;
    float d;
    // An `if`, not `?:`: HLSL's conditional runs both sides, and `tiles_distance` writes `shape`.
    if (tiles_info.x > 0.5) {
        d = tiles_distance(p, normal, shape, lift);
    } else {
        d = menu_distance(p, normal);
    }
    if (dock_pill.x > 0.5) {
        // Grown out of its droplet it has the Dock's corners, not a menu's.
        float round_ratio = geometry.y / max(min(body.z, body.w), 1.0);
        float square = 1.0 - smoothstep(0.62, 0.95, round_ratio);
        float2 outline_n;
        float outline = dock_outline(p - body.xy, body.zw, geometry.y, outline_n);
        d = lerp(d, outline, square);
        normal = normalize(lerp(normal, outline_n, square));
        float4 pill_glass = dock_pill_pixel(p, d, normal, dark, float2(0.0, 0.0));
        // Only near the drop: everywhere else the glass costs what it did without one.
        float2 lo = min(drop_lead.xy - drop_lead.zw, drop_tail.xy - drop_tail.zw) - 12.0 * dpi;
        float2 hi = max(drop_lead.xy + drop_lead.zw, drop_tail.xy + drop_tail.zw) + 12.0 * dpi;
        if (drop_neck.w > 0.001 && all(p >= lo) && all(p <= hi)) {
            pill_glass = with_drop(p, d, normal, dark, pill_glass);
        }
        // What is drawn below `drop_neck.y` (the name under the panel) stands on no glass.
        bool bare = drop_neck.y > 0.0 && p.y >= drop_neck.y;
        top *= (bare ? 1.0 : saturate(0.5 - d)) * open_alpha;
        return top + pill_glass * open_alpha * (1.0 - top.a);
    }

    // One continuous, spatially and temporally smooth optical material field across the entire
    // unified liquid mass (body, neck, capillary meniscus, and pearl) — zero material jumps!
    float y_cont = (dock_lip_y > 0.0 && meniscus_active > 0.001)
        ? smoothstep(dock_lip_y + 2.0 * dpi, dock_lip_y - 44.0 * dpi, p.y)
        : 1.0;
    float frost_mix = lerp(mat_t * lerp(1.0, 0.62, meniscus_active), mat_t, y_cont);
    float coverage = saturate(0.5 - d);
    float d_dip = d / dpi;
    // Wide, soft outer elevation shadow + subtle contact shadow. Softly suppress shadow right
    // along the Dock's top bevel while the capillary meniscus is fused into the Dock so there
    // is never a dark smudge separating the emerging glass from the Dock lip.
    float wide_sh = saturate(1.0 - max(0.0, d_dip - normal.y * 4.5) / 27.0);
    float tight_sh = saturate(1.0 - max(0.0, d_dip - normal.y * 2.0) / 10.5);
    float lip_shadow_mask = (dock_lip_y > 0.0 && meniscus_active > 0.001)
        ? lerp(1.0, smoothstep(dock_lip_y + 1.0 * dpi, dock_lip_y - 10.0 * dpi, p.y), meniscus_active)
        : 1.0;
    float shadow_alpha = ((dark ? 0.24 : 0.26) * wide_sh * wide_sh * wide_sh
        + (dark ? 0.14 : 0.12) * tight_sh * tight_sh) * (1.0 - coverage) * lip_shadow_mask * material.x;
    float4 glass = float4(0.0, 0.0, 0.0, shadow_alpha);
    if (coverage > 0.0) {
        float depth = max(-d, 0.0) / dpi;
        const float prism_width = 5.88;
        float edge = saturate(1.0 - depth / dock_optics.z);
        float edge2 = edge * edge;

        float3 fallback_card = dark ? float3(0.135, 0.140, 0.158) : float3(0.968, 0.974, 0.988);
        float3 color = lerp(tint.rgb, fallback_card, standard_menu);
        float tint_delta = tint.a - (dark ? 0.07 : 0.08);
        float opacity = saturate(lerp(dark ? 0.67 : 0.58, dark ? 0.88 : 0.92, standard_menu) + tint_delta * 0.55);
        if (sampling.w > 0.0) {
            opacity = 1.0;
            // Smoothly scale optical ray travel with local droplet thickness so small pearls and
            // narrow necks refract proportionally with clean, jewel-like clarity (no dark core).
            float size_scale = saturate(min(shape.z, shape.w) / (34.0 * dpi));
            float ray_scale = lerp(0.58, 1.0, lerp(size_scale, 1.0, y_cont));
            float2 offset = -normal * dock_bend(edge) * (dock_pill.y * ray_scale);
            float2 center = p + offset;

            // 9-tap Gaussian-weighted frosted blur in the readable interior, tightening smoothly
            // toward the Dock's crystal clarity as the droplet emerges or re-absorbs.
            float base_blur = lerp(dark ? 2.8 : 3.8, dark ? 3.8 : 4.6, standard_menu);
            float blur = lerp(base_blur, 0.50, edge2) * dpi * lerp(0.45, 1.0, frost_mix) * geometry.z;
            // Control Center's modules are thicker glass than a menu: more frost behind their
            // labels, as macOS draws them.
            blur *= tiles_info.x > 0.5 ? 1.7 : 1.0;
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
                float2 split = offset * (dock_optics.y * (1.0 - u * u));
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
            through = saturate(lerp(dot(through, weights), through, 1.19 * dock_optics.w));
            float level = dock_pill.w;
            if (material.y > 0.5) {
                // The dynamic styles: the tint follows what is behind, as the Dock's does.
                float ambient = dot((ring_in + ring_out) * 0.125, weights);
                float brightness = smoothstep(0.16, 0.84, ambient);
                float bias = dark ? lerp(-0.30, 2.0, brightness) : lerp(0.80, -0.35, brightness);
                level = saturate(level + level * (1.0 - level) * bias);
                float compression = dark ? lerp(0.22, 0.60, brightness) : lerp(0.36, 0.14, brightness);
                through = lerp(ambient, through, 1.0 - min(level, 0.55) * compression);
            }
            color = dock_tinted(through, dark, level);

            // The one thing a menu's glass does that the Dock's does not: it carries text. Where
            // what is behind would swallow the labels, and only there, it is lit (or, dark,
            // dimmed) just far enough for them; elsewhere it is the Dock's glass as it is. It
            // comes in as the surface leaves the Dock, evenly to its edge: left darker there, the
            // glass would have a dark frame.
            float readable = frost_mix;
            float luma = dot(color, weights);
            if (dark) {
                const float ceiling = 0.34;
                float kept = 0.5 * (luma + ceiling
                    - sqrt((luma - ceiling) * (luma - ceiling) + 0.006));
                color *= lerp(1.0, max(kept, 0.0) / max(luma, 0.001), readable);
            } else {
                // Colour is readable darker than gray is: it keeps more of itself.
                float chroma = max(color.r, max(color.g, color.b)) - min(color.r, min(color.g, color.b));
                // It rises with what is behind, so that still shows through instead of going flat.
                float floor_luma = 0.66 + 0.20 * luma - 0.12 * smoothstep(0.08, 0.35, chroma);
                float kept = 0.5 * (luma + floor_luma
                    + sqrt((luma - floor_luma) * (luma - floor_luma) + 0.006));
                float lit = saturate((kept - luma) / max(1.0 - luma, 0.001));
                color = lerp(color, lerp(saturate(dock_tint.rgb / 0.97), 1.0, 0.5), lit * readable);
            }
        }

        // A lifted piece (hovered or pressed) catches more light, as glass raised toward the eye.
        color = lerp(color, float3(1.0, 1.0, 1.0), lift * (dark ? 0.10 : 0.22));

        color = lerp(color, 1.0, saturate(dock_rim(normal, depth) * (1.0 + 0.8 * lift)));
        glass.rgb = color * (coverage * opacity);
        glass.a += coverage * opacity;
        float accent = highlight * selection.a * coverage;
        glass = float4(selection.rgb * accent, accent) + glass * (1.0 - accent);
    }
    glass *= open_alpha;
    if (stem.z > 0.15 && dock_lip_y > 0.0) {
        // Whenever the virtual Dock shelf half-plane participates in the unified SDF, ALWAYS
        // mask pixels below `dock_lip_y` cleanly at 100% strength so the half-plane never flashes
        // over the Dock as `k_dock` tapers to 0.
        float lip_fade = 1.0 - smoothstep(dock_lip_y - 0.5 * dpi, dock_lip_y + 2.0 * dpi, p.y);
        glass *= lip_fade;
    }
    // Exact subpixel-AA GPU clipping of text/icons/separators inside the unified liquid silhouette
    // + synchronized fade on close (eliminates per-frame CPU mask rasterization & close re-blits!).
    top *= coverage * open_alpha;
    return top + glass * (1.0 - top.a);
}
