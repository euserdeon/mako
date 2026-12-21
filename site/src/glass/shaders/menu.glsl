// The menus' and panels' glass: a port of `menu_pixel` in
// shell/platform-windows/src/menu_glass.hlsl at rest (open, not pouring out of the Dock, so
// `frost_mix` is 1). Same maths, names and constants. The droplet, neck and meniscus of the
// opening morph are left out, and text is HTML above the glass instead of a texture.
uniform vec4 u[11 + 24];
#define body u[0]       // center.xy, half-size.xy
#define geometry u[1]   // DPI scale, body radius, blur multiplier, dark theme
#define lighting u[2]   // key light.xy
#define tint u[3]       // sRGB, tint strength
#define crop u[4]       // backdrop's top-left and size
#define optics u[5]     // IOR, refraction multiplier, bevel width (DIPs), dispersion
#define material u[6]   // saturation, rim, shadow, standard menu
#define tiles_info u[7] // tile count (0: the single `body`)
#define view u[8]       // drawn region's top-left and height
#define TILES 11        // per tile: center.xy, half-size.xy
#define TILE_FX 23      // per tile: corner radius, lift (0..1)

float rounded_distance(vec2 p, vec2 half_size, float radius, out vec2 normal) {
    vec2 q = abs(p) - half_size + radius;
    vec2 sign_p = step(0.0, p) * 2.0 - 1.0;
    if (min(q.x, q.y) <= 0.0) {
        normal = sign_p * (q.x > q.y ? vec2(1.0, 0.0) : vec2(0.0, 1.0));
        return max(q.x, q.y) - radius;
    }
    float dist2 = length(q);
    vec2 norm2 = q / dist2 * sign_p;
    float d2 = dist2 - radius;
    float round_ratio = radius / max(min(half_size.x, half_size.y), 1.0);
    float sq_mix = 1.0 - smoothstep(0.58, 0.92, round_ratio);
    if (sq_mix <= 0.001) {
        normal = norm2;
        return d2;
    }
    vec2 q2 = q * q;
    float dist4 = sqrt(sqrt(dot(q2, q2)));
    vec2 gradient = q * q2 / (dist4 * dist4 * dist4);
    float slope = length(gradient);
    vec2 norm4 = gradient * sign_p / slope;
    float d4 = (dist4 - radius) / slope;
    normal = normalize(mix(norm2, norm4, sq_mix));
    return mix(d2, d4, sq_mix);
}

float tiles_distance(vec2 p, out vec2 normal, out vec4 shape, out float lift) {
    float best = 1.0e6;
    normal = vec2(0.0, -1.0);
    shape = u[TILES];
    lift = 0.0;
    int count = int(tiles_info.x);
    for (int i = 0; i < 12; i++) {
        if (i >= count) {
            break;
        }
        vec4 tile = u[TILES + i];
        vec2 n;
        float d = rounded_distance(p - tile.xy, tile.zw, u[TILE_FX + i].x, n);
        if (d < best) {
            best = d;
            normal = n;
            shape = tile;
            lift = u[TILE_FX + i].y;
        }
    }
    return best;
}

vec3 to_linear(vec3 rgb) {
    return mix(rgb / 12.92, pow(abs((rgb + 0.055) / 1.055), vec3(2.4)), step(0.04045, rgb));
}

vec3 to_srgb(vec3 rgb) {
    return mix(rgb * 12.92, 1.055 * pow(abs(rgb), vec3(1.0 / 2.4)) - 0.055, step(0.0031308, rgb));
}

vec4 glass_pixel(vec2 p) {
    float dpi = geometry.x;
    bool dark = geometry.w > 0.5;
    bool tiled = tiles_info.x > 0.5;
    float standard_menu = material.w;
    vec2 normal;
    vec4 shape = body;
    float lift = 0.0;
    float d;
    if (tiled) {
        d = tiles_distance(p, normal, shape, lift);
    } else {
        d = rounded_distance(p - body.xy, body.zw, geometry.y, normal);
    }
    float coverage = saturate(0.5 - d);
    float d_dip = d / dpi;
    float wide_sh = saturate(1.0 - max(0.0, d_dip - normal.y * 4.5) / 27.0);
    float tight_sh = saturate(1.0 - max(0.0, d_dip - normal.y * 2.0) / 10.5);
    float shadow_alpha = ((dark ? 0.24 : 0.26) * wide_sh * wide_sh * wide_sh
        + (dark ? 0.14 : 0.12) * tight_sh * tight_sh) * (1.0 - coverage) * material.z;
    vec4 glass = vec4(0.0, 0.0, 0.0, shadow_alpha);
    if (coverage <= 0.0) {
        return glass;
    }
    float depth = max(-d, 0.0) / dpi;
    const float prism_width = 6.4;
    float edge = saturate(1.0 - depth / optics.z);
    float edge2 = edge * edge;
    float tint_delta = tint.a - (dark ? 0.07 : 0.08);

    // Snell's law, reduced to the tangent of the difference between the two rays.
    float sin_i = min(edge * (1.20 - 0.20 * edge), 0.985);
    float sin_t = sin_i / optics.x;
    float cos_i = sqrt(1.0 - sin_i * sin_i);
    float cos_t = sqrt(1.0 - sin_t * sin_t);
    float bend = (sin_i * cos_t - cos_i * sin_t) / (cos_i * cos_t + sin_i * sin_t);
    vec2 offset = -normal * bend * (38.0 * dpi * optics.y);
    vec2 center = p + offset;

    float base_blur = mix(dark ? 2.8 : 3.8, dark ? 3.8 : 4.6, standard_menu);
    float blur = mix(base_blur, 0.50, edge2) * dpi * geometry.z;
    blur *= tiled ? 1.7 : 1.0;
#ifdef SMOOTH
    // Nine points of a sky full of stars are a lattice of stars; nine areas are a blur.
    spread = blur * 0.6;
#endif
    vec2 d_in = vec2(0.48) * blur;
    vec2 d_flip = vec2(d_in.x, -d_in.y);
    vec3 middle = sample_desktop(center);
    vec3 ring_in = sample_desktop(center + d_in) + sample_desktop(center - d_flip)
        + sample_desktop(center + d_flip) + sample_desktop(center - d_in);
    vec3 ring_out = sample_desktop(center + vec2(blur, 0.0)) + sample_desktop(center - vec2(blur, 0.0))
        + sample_desktop(center + vec2(0.0, blur)) + sample_desktop(center - vec2(0.0, blur));
    if (depth < prism_width) {
        float x = depth / prism_width;
        vec2 split = offset * (optics.w * (1.0 - x * x));
        middle.r = sample_desktop(center + split).r;
        middle.b = sample_desktop(center - split).b;
        vec2 red = center + split * 0.65;
        vec2 blue = center - split * 0.65;
        ring_in.r = sample_desktop(red + d_in).r + sample_desktop(red - d_flip).r
            + sample_desktop(red + d_flip).r + sample_desktop(red - d_in).r;
        ring_in.b = sample_desktop(blue + d_in).b + sample_desktop(blue - d_flip).b
            + sample_desktop(blue + d_flip).b + sample_desktop(blue - d_in).b;
    }
    float w_center = mix(0.20, 0.68, edge2);
    float w_rem = 1.0 - w_center;
    vec3 through = middle * w_center + ring_in * (w_rem * 0.145) + ring_out * (w_rem * 0.105);
    const vec3 weights = vec3(0.2126, 0.7152, 0.0722);
    vec3 color;
    if (dark) {
        through = saturate(mix(vec3(dot(through, weights)), through, 1.20 * material.x));
        vec3 linear_rgb = mix(to_linear(through), to_linear(tint.rgb), tint.a * 0.24);
        float luma = dot(linear_rgb, weights);
        float highlights = max(0.0, luma - 0.060);
        float compressed = luma - highlights + 0.11 * highlights / (0.11 + highlights);
        linear_rgb *= compressed / max(luma, 0.0001);
        color = to_srgb(saturate(linear_rgb));
        color = mix(color, vec3(0.115, 0.120, 0.138), 0.34 * standard_menu);
        if (tiled) {
            float bright = smoothstep(0.16, 0.72, dot(color, weights));
            color = mix(color, vec3(0.10, 0.105, 0.12), 0.58 * bright);
        }
    } else {
        float luma_srgb = dot(through, weights);
        vec3 vivid = saturate(mix(vec3(luma_srgb), through, 1.34 * material.x));
        vec3 lifted = mix(vivid, sqrt(max(vivid, 0.0)), 0.44);
        vec3 ice_frost = tint.rgb * vec3(0.988, 0.996, 1.0);
        float dock_frost = mix(0.64, 0.50, edge2 * edge);
        float finder_frost = mix(0.72, 0.58, edge2 * edge);
        float chroma = max(vivid.r, max(vivid.g, vivid.b)) - min(vivid.r, min(vivid.g, vivid.b));
        float dark_backdrop = (1.0 - smoothstep(0.35, 0.85, luma_srgb))
            * (1.0 - smoothstep(0.08, 0.30, chroma));
        float frost = saturate(mix(dock_frost, finder_frost, standard_menu)
            + 0.13 * dark_backdrop * (1.0 - 0.5 * edge2) + tint_delta * 0.86);
        if (tiled) {
            frost = saturate(mix(0.24, 0.10, edge2 * edge)
                + 0.18 * dark_backdrop * (1.0 - 0.5 * edge2) + tint_delta * 0.86);
            lifted = mix(vivid, sqrt(max(vivid, 0.0)), 0.12);
        }
        color = mix(lifted, ice_frost, frost);

        // Curved studio softbox reflection.
        vec2 u_cap = clamp((p - shape.xy) / max(shape.zw, vec2(22.0 * dpi)), -1.15, 1.15);
        float diag_tl = u_cap.x * 0.56 + u_cap.y * 0.83;
        float curved_arc = diag_tl + 0.28 * (u_cap.x * u_cap.x - 0.35) + 0.14 * (u_cap.y * u_cap.y);
        float studio_sweep = falling(0.65, -1.15, curved_arc);
        studio_sweep *= studio_sweep;
        float crescent = falling(0.60, 0.0, abs(curved_arc + 0.56));
        crescent = crescent * crescent * falling(0.40, -0.68, u_cap.y);
        float counter_bounce = 0.045 * smoothstep(0.10, 1.25, diag_tl) * edge;
        float fresnel_bevel = 0.14 * edge2
            * (0.50 + 0.50 * saturate(-normal.y * 0.65 - normal.x * 0.35 + 0.35));
        float studio_light = 0.05 + 0.27 * studio_sweep + 0.14 * crescent + counter_bounce;
        color = mix(color, vec3(0.975, 0.992, 1.0), saturate(studio_light * material.y));
        color = mix(color, vec3(0.91, 0.968, 1.0), saturate(fresnel_bevel * material.y));
        if (tiled) {
            float dim = 1.0 - smoothstep(0.40, 0.74, dot(color, weights));
            color = mix(color, ice_frost, 0.62 * dim);
        }
    }
    color = mix(color, vec3(1.0), lift * (dark ? 0.10 : 0.22));

    // Two-layer thick-glass edge optics.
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
    float inner_caustic = (dark ? 0.16 : 0.56) * caustic_bell * caustic_focus;
    vec3 caustic_tint = dark ? vec3(0.94, 0.97, 1.0) : vec3(0.985, 0.994, 1.0);
    vec3 rim_tint = dark ? vec3(1.0) : vec3(0.985, 0.996, 1.0);
    color = mix(color, caustic_tint, saturate(inner_caustic * material.y));
    color = mix(color, rim_tint, saturate(outer_gloss * material.y));
    if (standard_menu > 0.001 && !dark) {
        float hairline = saturate(1.0 - depth / 1.15) * standard_menu;
        color = mix(color, vec3(0.76, 0.78, 0.83), hairline * 0.42);
    }
    glass.rgb = color * coverage;
    glass.a += coverage;
    return glass;
}
