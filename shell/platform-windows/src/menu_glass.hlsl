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
    float4 optics;     // IOR, refraction multiplier, bevel width (DIPs), dispersion
    float4 material;   // saturation, rim, shadow, adaptive mode
    float4 tiles_info; // tile count (0: the single `body`), blend radius (px), one sheet (0..1), sheet radius (px)
    float4 tiles[12];  // per tile: center.xy, half-size.xy
    float4 tile_fx[12]; // per tile: corner radius, lift (0..1), unused, unused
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
        + (dark ? 0.14 : 0.12) * tight_sh * tight_sh) * (1.0 - coverage) * lip_shadow_mask * material.z;
    float4 glass = float4(0.0, 0.0, 0.0, shadow_alpha);
    if (coverage > 0.0) {
        float depth = max(-d, 0.0) / dpi;
        float bevel = optics.z;
        const float prism_width = 6.4;
        float edge = saturate(1.0 - depth / bevel);
        float edge2 = edge * edge;

        float3 fallback_card = dark ? float3(0.135, 0.140, 0.158) : float3(0.968, 0.974, 0.988);
        float3 color = lerp(tint.rgb, fallback_card, standard_menu);
        float tint_delta = tint.a - (dark ? 0.07 : 0.08);
        float opacity = saturate(lerp(dark ? 0.67 : 0.58, dark ? 0.88 : 0.92, standard_menu) + tint_delta * 0.55);
        if (sampling.w > 0.0) {
            opacity = 1.0;
            // Snell's law, reduced to the tangent of the difference between the two rays.
            float sin_i = min(edge * (1.20 - 0.20 * edge), 0.985);
            float sin_t = sin_i / optics.x;
            float cos_i = sqrt(1.0 - sin_i * sin_i);
            float cos_t = sqrt(1.0 - sin_t * sin_t);
            float bend = (sin_i * cos_t - cos_i * sin_t) / (cos_i * cos_t + sin_i * sin_t);
            // Smoothly scale optical ray travel with local droplet thickness so small pearls and
            // narrow necks refract proportionally with clean, jewel-like clarity (no dark core).
            float size_scale = saturate(min(shape.z, shape.w) / (34.0 * dpi));
            float ray_scale = lerp(0.58, 1.0, lerp(size_scale, 1.0, y_cont));
            float2 offset = -normal * bend * (38.0 * dpi * ray_scale * optics.y);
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
                float2 split = offset * (optics.w * (1.0 - u * u));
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
            float adaptive = material.w * smoothstep(0.20, 0.80, dot(through, weights));
            if (dark) {
                through = saturate(lerp(dot(through, weights), through, 1.20 * material.x));
                float3 linear_rgb = lerp(
                    to_linear(through),
                    to_linear(tint.rgb),
                    (tint.a * 0.24 + adaptive * tint.a * 0.3) * lerp(0.35, 1.0, frost_mix)
                );
                float luma = dot(linear_rgb, weights);
                // Keep deep colors and limit bright backgrounds behind the white labels.
                float highlights = max(0.0, luma - 0.060);
                float compressed = luma - highlights + 0.11 * highlights / (0.11 + highlights);
                float comp_luma = lerp(luma, compressed, frost_mix);
                linear_rgb *= comp_luma / max(luma, 0.0001);
                color = to_srgb(saturate(linear_rgb));
                if (standard_menu > 0.001) {
                    // Subtle dark frosted lift so Liquid Glass context menus stay legible over
                    // bright/high-contrast app content while keeping the Dock's dark glass look.
                    float3 dark_card = float3(0.115, 0.120, 0.138);
                    color = lerp(color, dark_card, 0.34 * standard_menu * frost_mix);
                }
                if (tiles_info.x > 0.5) {
                    // Control Center's white labels stay legible over a bright backdrop: the
                    // brighter the glass would be, the more it settles toward deep frosted gray.
                    float bright = smoothstep(0.16, 0.72, dot(color, weights));
                    color = lerp(color, float3(0.10, 0.105, 0.12), 0.58 * bright * frost_mix);
                }
            } else {
                // Boost vibrancy and apply a clean optical transmission lift so dark/mid
                // backdrops stay responsive and translucent instead of flattening into gray.
                float luma_srgb = dot(through, weights);
                float3 vivid = saturate(lerp(luma_srgb, through, lerp(1.24, 1.34, frost_mix) * material.x));
                float3 lifted = lerp(vivid, sqrt(max(vivid, 0.0)), lerp(0.20, 0.44, frost_mix));

                // One continuous frost gradient from crystal-clear Dock glass (`0.12`) up into
                // the luminous ice-crystal menu card — richer frosted white on standard Finder
                // menus so Light Mode never looks washed-out or raw transparent over white lists.
                // macOS's light menu material reads as near-white paper over any backdrop: the
                // readable interior is densely frosted, while the curved bevel stays clearer so
                // the refraction and the glass's thickness still show at the edge.
                float3 ice_frost = tint.rgb * float3(0.988, 0.996, 1.0);
                float dock_frost = lerp(0.64, 0.50, edge2 * edge);
                float finder_frost = lerp(0.72, 0.58, edge2 * edge);
                // Dark backdrops (a dark app, a dark wallpaper) get extra frost so the card stays
                // light instead of dimming to gray behind the black labels.
                // Colorful backdrops keep their vibrancy: only neutral ones are lifted.
                float chroma = max(vivid.r, max(vivid.g, vivid.b)) - min(vivid.r, min(vivid.g, vivid.b));
                float dark_backdrop = (1.0 - smoothstep(0.35, 0.85, luma_srgb))
                    * (1.0 - smoothstep(0.08, 0.30, chroma));
                float frost = saturate(lerp(0.12, lerp(dock_frost, finder_frost, standard_menu), frost_mix)
                    + 0.13 * dark_backdrop * (1.0 - 0.5 * edge2) * frost_mix
                    + (tint_delta * 0.86 - adaptive * tint.a * 0.45) * frost_mix);
                bool tiled = tiles_info.x > 0.5;
                if (tiled) {
                    // Control Center's modules are the Dock's clear glass, not a menu's paper:
                    // the backdrop's colour shows through with only a light frost, clearer still
                    // toward the curved rim, so the pieces read as thick lenses with depth.
                    float clear_frost = lerp(0.24, 0.10, edge2 * edge);
                    frost = saturate(lerp(0.10, clear_frost, frost_mix)
                        + 0.18 * dark_backdrop * (1.0 - 0.5 * edge2) * frost_mix
                        + tint_delta * 0.86 * frost_mix);
                    lifted = lerp(vivid, sqrt(max(vivid, 0.0)), 0.12);
                }
                color = lerp(lifted, ice_frost, frost);

                // Curved studio softbox reflection computed smoothly over the unified liquid mass
                // so illumination flows continuously across body, neck, meniscus, and pearl.
                float2 u_cap = clamp((p - shape.xy) / max(shape.zw, 22.0 * dpi), -1.15, 1.15);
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
                // The denser frost leaves less room above it, so the softbox sweep is stronger to
                // keep the same top-left-to-bottom-right depth cue.
                float studio_light = (0.05 + 0.27 * studio_sweep + 0.14 * crescent + counter_bounce)
                    * lerp(0.35, 1.0, frost_mix);
                color = lerp(color, studio_tint, saturate(studio_light * material.y));
                color = lerp(color, ice_edge_tint, saturate(fresnel_bevel * lerp(0.65, 1.0, frost_mix) * material.y));
                if (tiled) {
                    // Only where the backdrop is too dark for black labels does the clear glass
                    // frost up, as macOS's adaptive glass does: bright backdrops stay untouched.
                    float dim = 1.0 - smoothstep(0.40, 0.74, dot(color, weights));
                    color = lerp(color, ice_frost, 0.62 * dim * frost_mix);
                }
            }
        }

        // A lifted piece (hovered or pressed) catches more light, as glass raised toward the eye.
        color = lerp(color, float3(1.0, 1.0, 1.0), lift * (dark ? 0.10 : 0.22));

        // Two-layer thick-glass edge optics unified across the entire liquid surface.
        float across = dot(normal, lighting.xy);
        float diagonal = abs(across);
        float diag2 = diagonal * diagonal;
        float diag4 = diag2 * diag2;
        float corner = saturate(2.0 * abs(normal.x * normal.y));
        float opp_balance = across >= 0.0 ? 1.0 : 0.90;

        float rim_t = saturate(1.0 - depth / (dark ? 1.50 : 1.55));
        float rim_wire = pow(rim_t, 0.78);
        float corner_peak = diag4 * (0.50 + 0.50 * corner) * opp_balance;
        float outer_gloss = (dark ? 1.0 : 1.32) * ((dark ? 0.26 : 0.46) + corner_peak) * rim_wire
            * (1.0 + 0.8 * lift);

        float caustic_t = saturate(1.0 - abs(depth - 5.6) / 4.4);
        float caustic_bell = caustic_t * caustic_t * (3.0 - 2.0 * caustic_t);
        float caustic_focus = (0.16 + 0.84 * diag2) * (0.34 + 0.66 * corner) * opp_balance;
        // Fade inner caustic smoothly with `frost_mix` so narrow necks/pearls stay clean crystal.
        float inner_caustic = (dark ? 0.16 : 0.56) * caustic_bell * caustic_focus
            * smoothstep(0.35, 0.90, frost_mix);

        float3 caustic_tint = dark ? float3(0.94, 0.97, 1.0) : float3(0.985, 0.994, 1.0);
        float3 rim_tint = dark ? float3(1.0, 1.0, 1.0) : float3(0.985, 0.996, 1.0);
        color = lerp(color, caustic_tint, saturate(inner_caustic * material.y));
        color = lerp(color, rim_tint, saturate(outer_gloss * material.y));
        if (standard_menu > 0.001 && !dark) {
            // Subtle macOS Light Mode outer hairline so white frosted menus separate cleanly
            // from Finder's pure white content pane.
            float hairline = saturate(1.0 - depth / 1.15) * standard_menu;
            color = lerp(color, float3(0.76, 0.78, 0.83), hairline * 0.42);
        }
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
