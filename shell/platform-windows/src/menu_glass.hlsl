cbuffer MenuGlass : register(b0) {
    float4 body;       // center.xy, half-size.xy of the morphing menu body
    float4 stem;       // dock_origin_x (an arrow's corner radius), dock_lip_y, k_dock (capillary meniscus radius), k_neck (body-pearl merge radius); with a lip below 0, the body comes out of the top edge, round which it curves by k_dock
    float4 geometry;   // DPI scale, body radius, blur multiplier, dark theme
    float4 hover;      // center.xy, half-size.xy
    float4 lighting;   // key light.xy, hover radius, hover amount
    float4 tint;       // sRGB, tint strength
    float4 selection;  // sRGB blue, opacity
    float4 crop;       // desktop crop origin relative to popup, width and height
    float4 sampling;   // reciprocal texture size, rotation, has desktop
    float4 morph_fx;   // open_alpha (0..1), mat_t (0..1), meniscus_active (0..1), standard_menu (0..1)
    float4 bead;       // unified liquid pearl inside/detaching from neck: center.xy, radius, 1 = a tip that stays, 2 = an arrow, a square on its corner of half that size (see menu_distance)
    float4 material;   // shadow, adaptive mode, how much of the Blur setting's wide blur it has, light text on it (0/1)
    float4 tiles_info; // tile count (0: the single `body`), blend radius (px), one sheet (0..1), sheet radius (px)
    float4 tiles[12];  // per tile: center.xy, half-size.xy
    float4 tile_fx[12]; // per tile: corner radius, lift (0..1), how much of the dye (`aside.yzw`) it has, how pale that is (0..1)
    float4 dock_pill;   // drawn just as the Dock (0/1), the Dock's lens travel (px), blur spread (px), tint level
    float4 dock_optics; // the Dock's IOR, dispersion, bevel width (DIPs), saturation
    float4 dock_tint;   // the Dock's tint sRGB, mix
    float4 dock_light;  // the Dock's specular, shadow opacity, opacity without a backdrop, how much of the light its text takes is left at this tone (0..1)
    float4 dock_edge;   // the light on the Dock's edge: where it falls (0 top and foot, 1 all round, 2 nowhere), how bright, how wide (DIPs), the rim light setting
    float4 dock_own;    // the Dock's own glass: how wide its lens is (DIPs), how far its lip looks in (px), its blur (px), whether this is drawn with it (0/1)
    float4 drop_lead;   // a drop of glass on it (`GlassDrop`): its front's centre.xy, half-size.xy
    float4 drop_tail;   // its back's centre.xy, half-size.xy
    float4 drop_neck;   // its waist's half height, y the foreground shows without glass from (0: none), front corner radius, alpha (0: none)
    float4 drop_optics; // lens travel (px), bevel (DIPs), back corner radius, how far what is scrolled fades at the bottom of the page
    float4 fuse_pill;   // the Dock this glass has grown out of (`GlassFuse`): centre.xy, half-size.xy (0: none)
    float4 fuse_neck;   // the neck joining the two: centre.xy, half-size.xy
    float4 fuse_fx;     // the Dock's corner radius, blend radius (px), the neck's corner radius, light text on it (0/1)
    float4 fuse_content; // the foreground while it moves: the point drawn at the body's centre.xy, zoom (0: as it is), opacity
    float4 fuse_lens;   // the raised drop under the selection: centre.xy, half-size.xy
    float4 fuse_lens_fx; // its corner radius, how much of it is there (0..1), lens travel (px), how far what is scrolled fades at the top of the page
    float4 frost;       // how much of what is behind is blurred, and around the glass; from its pixels to `blurred`'s place
    float4 glow;        // the light under the pointer (`GlassFace`): centre.xy, radius, amount
    float4 page;        // the part of the foreground that turns: left, top, right, bottom
    float4 page_fx;     // how far right of its place it is, its opacity, how many cards, the blur's deviation (px)
    float4 views;       // the top and the bottom of what scrolls in the page, and in the one turned away from
    float4 going;       // the page turned away from: how far right of its place, its opacity (0: gone), how far what is scrolled fades at the top and the bottom of it
    float4 tip;         // a name shown over the page, which does not turn with it, nor on a menu ends with the glass: left, top, right, bottom
    float4 aside;       // how far the glass is macOS's Spotlight's (`GlassFace::calm`), the colour of the dyed cards
    float4 turn_fx;     // how far pages fade out at the sides of their place as they slide past them (px), whether it is a popover's glass (0/1), how much of the launcher's glass is its theme's own (0..1)
    float4 cards[32];   // per raised card: centre.xy, half-size.xy
    float4 card_fx[32]; // its corner radius, lift (0..1), whether it stays (0), turns with the page (1) or is cut where its view ends too (2), or goes with the page turned away from (3, 4), or stays and gives way to what splits (5); how much of the dye it has (0..1)
    float4 split_room;  // where what splits into drops is (`GlassSplit`), with its shadow: left, top, right, bottom
    float4 split_fx;    // how many pieces, how far apart they still run into each other (px), how much there is of the cards that give way to them
    float4 split[6];    // per piece: centre.xy, radius, lift (0..1)
    float4 split_dye[6]; // its colour, and how much of that it has (0..1)
};

Texture2D<float4> desktop : register(t0);
Texture2D<float4> foreground : register(t1);
Texture2D<float4> blurred : register(t2);
// The page turned away from, where it was.
Texture2D<float4> gone : register(t3);
// What is behind blurred farther still, a quarter of `blurred`'s size: only for the calm glass.
Texture2D<float4> far_blurred : register(t4);
SamplerState bilinear : register(s0);

// Which side a place within the straight part of a piece faces, `q` from where its corners begin:
// a little of both near the line between them, where a wide bevel would show a crease.
float2 side_normal(float2 q) {
    float turn = max(-max(q.x, q.y), 0.0) * 1.5 + 0.5;
    float across = saturate(0.5 + (q.x - q.y) / (2.0 * turn));
    return normalize(float2(across, 1.0 - across));
}

float rounded_distance(float2 p, float2 half_size, float radius, bool squircle, out float2 normal) {
    float min_half = max(min(half_size.x, half_size.y), 1.0);
    float r0 = clamp(radius, 0.0, min_half);
    // Automatically morph from a true spherical water drop / capsule (exponent 2) when radius
    // approaches the half-size into a crisp continuous exponent-4 squircle (with 1.35x lead-in
    // span) as the droplet blooms into a card or menu.
    float round_ratio = r0 / min_half;
    float sq_mix = squircle ? (1.0 - smoothstep(0.72, 0.94, round_ratio)) : 0.0;
    float r = min(r0 * (1.0 + 0.35 * sq_mix), min_half);
    float2 q = abs(p) - half_size + r;
    float2 sign_p = step(0.0, p) * 2.0 - 1.0;
    if (min(q.x, q.y) <= 0.0) {
        normal = side_normal(q) * sign_p;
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
//
// How much of the lens there is at a point: none in an arrow, too narrow for it.
static float lens_there = 1.0;

float menu_distance(float2 p, out float2 normal) {
    // Continuous squircle corners, matched by the concentric hover selection inside.
    // The island's corners are parts of a circle, as a notch's are.
    float d = rounded_distance(p - body.xy, body.zw, geometry.y, stem.y >= 0.0, normal);
    if (stem.y < 0.0 && stem.z > 0.15) {
        // The island: where it meets the top edge it widens along a quarter of a circle on either
        // side, which lies outside it.
        float turn = stem.z;
        float side = p.x >= body.x ? 1.0 : -1.0;
        float2 from = float2(abs(p.x - body.x) - body.z - turn, p.y - turn);
        if (from.x < 0.0 && from.x > -2.0 * turn && from.y < 0.0) {
            float len = max(length(from), 0.0001);
            float around = turn - len;
            if (around < d) {
                d = around;
                normal = float2(-from.x * side, -from.y) / len;
            }
        } else if (from.x >= 0.0) {
            // Past the curve what is nearest is its very end, at the edge.
            float2 end = float2(from.x, p.y);
            float len = max(length(end), 0.0001);
            if (len < d) {
                d = len;
                normal = float2(end.x * side, end.y) / len;
            }
        }
    }
    if (bead.w > 1.5) {
        // An arrow to what the glass is about: a corner of a square standing on it.
        const float HALF_TURN = 0.70710678;
        float2 off = p - bead.xy;
        float2 turned = float2(off.x + off.y, off.y - off.x) * HALF_TURN;
        float2 n;
        float arrow = rounded_distance(turned, bead.zz, stem.x, false, n);
        n = float2(n.x - n.y, n.x + n.y) * HALF_TURN;
        lens_there = saturate(0.5 + 0.5 * (arrow - d) / (4.0 * geometry.x));
        d = smin_with_normal(d, normal, arrow, n, stem.w, normal);
    } else if (bead.z > 0.15) {
        float2 offset = p - bead.xy;
        float len = max(length(offset), 0.0001);
        float bead_d = len - bead.z;
        float2 bead_n = offset / len;
        if (bead.w > 0.0) {
            // The tip of a bubble is there to stay, and thinner than the glass is bent from its
            // edge: where its sides meet they bend nothing, or the middle of it would show as a dot.
            float h = saturate(0.5 + 0.5 * (bead_d - d) / max(stem.w, 0.05));
            float2 bent = lerp(bead_n * smoothstep(0.0, 1.0, len / bead.z), normal, h);
            float bent_len = length(bent);
            d = smin_with_normal(d, normal, bead_d, bead_n, stem.w, normal);
            normal = bent / max(bent_len, 1.0);
        } else {
            d = smin_with_normal(d, normal, bead_d, bead_n, stem.w, normal);
        }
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
static float tile_dye = 0.0;
static float tile_even = 0.0;
// How far the nearest piece is a card: under an even coat with nothing of the glass left in it.
static float tile_card = 0.0;

float tiles_distance(float2 p, out float2 normal, out float4 shape, out float lift) {
    float best = 1.0e6;
    normal = float2(0.0, -1.0);
    shape = tiles[0];
    lift = 0.0;
    float blend = tiles_info.y;
    float merged = 1.0e6;
    float2 merged_n = normal;
    int count = (int)tiles_info.x;
    // Apart, only the pieces near enough to be the nearest are worked out whole: a box's distance
    // is never more than its rounded piece's, so the box nearest is worked out first, and a piece
    // whose box is no nearer than that is left alone.
    bool apart = blend <= 0.05;
    if (apart) {
        float nearest = 1.0e6;
        int first = 0;
        [loop] for (int k = 0; k < 12; k++) {
            if (k >= count) {
                break;
            }
            float2 off = abs(p - tiles[k].xy) - tiles[k].zw;
            float box = length(max(off, 0.0)) + min(max(off.x, off.y), 0.0);
            if (box < nearest) {
                nearest = box;
                first = k;
            }
        }
        float2 n0;
        // Round corners, not a squircle's: macOS 27's pieces have their rim on one circle all the
        // way round a corner (measured on Display's, 22 pt).
        best = rounded_distance(p - tiles[first].xy, tiles[first].zw, tile_fx[first].x, false, n0);
        normal = n0;
        shape = tiles[first];
        lift = tile_fx[first].y;
        tile_dye = tile_fx[first].z;
        tile_even = tile_fx[first].w;
    }
    // Inside a piece no other is nearer: they do not overlap.
    int others = apart && best < 0.0 ? 0 : count;
    [loop] for (int i = 0; i < 12; i++) {
        if (i >= others) {
            break;
        }
        float4 tile = tiles[i];
        if (apart) {
            float2 off = abs(p - tile.xy) - tile.zw;
            if (length(max(off, 0.0)) + min(max(off.x, off.y), 0.0) >= best) {
                continue;
            }
        }
        float2 n;
        float d = rounded_distance(p - tile.xy, tile.zw, tile_fx[i].x, false, n);
        if (d < best) {
            best = d;
            normal = n;
            shape = tile;
            lift = tile_fx[i].y;
            tile_dye = tile_fx[i].z;
            tile_even = tile_fx[i].w;
        }
        if (blend > 0.05) {
            merged = smin_with_normal(merged, merged_n, d, n, blend, merged_n);
        }
    }
    float dist = best;
    tile_card = tile_even * smoothstep(0.75, 1.0, tile_dye);
    // It keeps to its own piece: not over the bridges to the next, nor on the one sheet they were.
    tile_dye *= saturate(1.0 - best / (3.0 * geometry.x)) * (1.0 - saturate(tiles_info.z));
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

// What splits into drops: round pieces that run into each other as evenly as `split_fx.y` pixels have
// it, however many of them lie on one another (so no crease is left where a third one joins two).
// `piece` is the box of the nearest, `dye` its colour and how much of it there is, run into those of
// the ones beside it as the glass itself does.
float split_distance(float2 p, out float2 normal, out float4 piece, out float lift, out float4 dye) {
    float best = 1.0e6;
    float d[6] = { 1.0e6, 1.0e6, 1.0e6, 1.0e6, 1.0e6, 1.0e6 };
    float2 n[6] = { 0.0.xx, 0.0.xx, 0.0.xx, 0.0.xx, 0.0.xx, 0.0.xx };
    normal = float2(0.0, -1.0);
    piece = split[0].xyzz;
    lift = 0.0;
    float3 colour = 0.0;
    float coloured = 0.0;
    float dyed = 0.0;
    float weights = 0.0;
    int count = (int)split_fx.x;
    [loop] for (int i = 0; i < 6; ++i) {
        if (i >= count) {
            break;
        }
        float2 from = p - split[i].xy;
        float len = max(length(from), 0.0001);
        d[i] = len - split[i].z;
        n[i] = from / len;
        if (d[i] < best) {
            best = d[i];
            normal = n[i];
            piece = split[i].xyzz;
        }
        float near = len / split[i].z;
        float weight = exp(-3.4 * near * near);
        float much = weight * split_dye[i].w;
        colour += split_dye[i].rgb * much;
        coloured += much;
        dyed += much;
        lift += weight * split[i].w;
        weights += weight;
    }
    weights = max(weights, 1.0e-12);
    dye = float4(colour / max(coloured, 1.0e-12), dyed / weights);
    lift /= weights;
    if (split_fx.y <= 0.05) {
        return best;
    }
    float all_of = 0.0;
    float2 faces = 0.0;
    [loop] for (int j = 0; j < 6; ++j) {
        float part = exp((best - d[j]) / split_fx.y);
        all_of += part;
        faces += n[j] * part;
    }
    normal = faces * rsqrt(max(dot(faces, faces), 1.0e-6));
    return best - split_fx.y * log(all_of);
}

// What is behind, blurred far and wide (`glass_blur.rs`).
float3 sample_blurred(float2 p) {
    return blurred.SampleLevel(bilinear, desktop_place(p) * frost.zw, 0.0).rgb;
}

float3 sample_far_blurred(float2 p) {
    float2 size;
    far_blurred.GetDimensions(size.x, size.y);
    return far_blurred.SampleLevel(bilinear, desktop_place(p) / (16.0 * size), 0.0).rgb;
}

// The same without the grid of its pixels, four times as large as the display's: between them it goes
// by a curve (a cubic B-spline, in four reads) and not by straight lines, whose bends show.
float3 sample_smooth(float2 p) {
    float2 used = (sampling.z == 1.0 || sampling.z == 3.0 ? crop.wz : crop.zw) * 0.25;
    float2 at = desktop_place(p) * 0.25 - 0.5;
    float2 whole = floor(at);
    float2 t = at - whole;
    float2 t2 = t * t;
    float2 t3 = t2 * t;
    float2 w0 = (1.0 - t) * (1.0 - t) * (1.0 - t) / 6.0;
    float2 w1 = (4.0 - 6.0 * t2 + 3.0 * t3) / 6.0;
    float2 w3 = t3 / 6.0;
    float2 near = w0 + w1;
    float2 far = 1.0 - near;
    float2 last = max(ceil(used) - 0.5, 0.5);
    float2 lo = clamp(whole - 0.5 + w1 / near, 0.5, last) * 4.0 * frost.zw;
    float2 hi = clamp(whole + 1.5 + w3 / far, 0.5, last) * 4.0 * frost.zw;
    return (blurred.SampleLevel(bilinear, lo, 0.0).rgb * near.x
            + blurred.SampleLevel(bilinear, float2(hi.x, lo.y), 0.0).rgb * far.x) * near.y
        + (blurred.SampleLevel(bilinear, float2(lo.x, hi.y), 0.0).rgb * near.x
            + blurred.SampleLevel(bilinear, hi, 0.0).rgb * far.x) * far.y;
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

// A bevel squeezes what is seen through it, and would show a blur squeezed as much: next to sharp at
// the very edge. How much further than elsewhere (times the blur) what is behind has to be blurred
// along the bend, `edge` into a bevel `bevel` DIPs wide that bends a ray by `travel` pixels.
float bevel_smear(float edge, float travel, float bevel) {
    if (edge <= 0.0) {
        return 0.0;
    }
    const float h = 0.04;
    float slope = (dock_bend(edge) - dock_bend(max(edge - h, 0.0))) / h;
    float squeezed = 1.0 - slope * travel / max(bevel * geometry.x, 1.0);
    return min(sqrt(max(squeezed * squeezed - 1.0, 0.0)), 7.0);
}

// How far (pixels) a sheet of the Dock's glass bends what is seen through it (the Dock itself:
// `dock_own_lens`), `depth` DIPs in from its edge, as measured on macOS 27's: at its rim what is behind is looked for 13.5 DIPs further in, less and less
// so to nothing 7.5 DIPs in, at the default bevel, refraction and index (1.52). `size`: how much thicker the glass
// is than the Dock's. Seen sharp, squeezed as it bends: it is not smeared along.
float dock_lens(float depth, float size) {
    float u = saturate(1.0 - depth / (1.25 * dock_optics.z * size));
    return 0.84 * dock_pill.y * size * (dock_optics.x - 1.0) / 0.52 * pow(u, 1.3);
}

// The Dock's own (`lens_of` in `dock_glass.hlsl`): how far (pixels) its glass bends what is seen through it, `depth` DIPs in from its edge, as
// measured on macOS Tahoe's Dock: its edge is a quarter of a circle 20 DIPs wide, whose lip looks 60
// further in and whose foot looks straight through (`DockTheme::dock_lens`).
float dock_own_lens(float depth) {
    float2 pane = fuse_pill.z > 0.0 ? fuse_pill.zw : body.zw;
    float wide = max(min(dock_own.x, min(pane.x, pane.y) / geometry.x), 0.01);
    float u = saturate(1.0 - depth / wide);
    return dock_own.y * (1.0 - sqrt(1.0 - u * u));
}

// The same for a menu (`shape`: its centre and half size), as measured on macOS 27's: deeper glass,
// whose foot shows what is 19 DIPs further in, less and less so to nothing 15 DIPs in, so that what
// is behind bends round its edge and its corners; along its top a little less. `up`: how much it
// faces up there. On a small one, at most as on Control Center's.
float menu_lens(float4 shape, float depth, float up) {
    float across = 2.0 * min(shape.z, shape.w);
    float band = max(min(0.24 * across, 2.5 * dock_optics.z * geometry.x), 1.0);
    float reach = min(0.9 * across, 1.19 * dock_pill.y * (dock_optics.x - 1.0) / 0.52);
    return reach * (1.0 - 0.3 * up) * saturate(1.0 - depth * geometry.x / band);
}

// Whether that is all there is to see there, and so worth reading evenly (`sample_smooth`).
static bool evenly = false;

// What is behind at `center`, blurred far and wide, `along` pixels (a deviation) further that way,
// and its colours `split` apart.
float3 smeared(float2 center, float2 along, float2 split) {
    if (dot(along, along) + dot(split, split) < 0.25) {
        return evenly ? sample_smooth(center) : sample_blurred(center);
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

// How far (pixels) a piece of Control Center (`shape`: centre and half size) bends what is seen
// through it, `depth` DIPs in from its edge, as measured on macOS 27's: a lens like a rod's, which
// at its very rim shows what is behind its far side, upside down, and next to nothing a quarter of
// its width in. Within a band 0.24 of its narrow side wide (at most 15 DIPs at the default bevel),
// reaching 0.9 of that side at the rim (at most 57 DIPs at the default refraction).
float piece_lens(float4 shape, float depth) {
    float across = 2.0 * min(shape.z, shape.w);
    float band = max(min(0.24 * across, 0.625 * dock_optics.z * geometry.x), 1.0);
    float reach = min(0.9 * across, 1.875 * dock_pill.y);
    float u = saturate(1.0 - depth * geometry.x / band);
    return reach * u * u * u;
}

// The light on the rim of a piece of Control Center, as measured on macOS 27's: a line a DIP wide
// along its top and its foot with a faint glow a few DIPs into the glass, going on round its corners
// (0.3 as bright at 45 degrees, 0.1 at 60) and gone at its sides. It is light added to what is seen there, so
// it keeps its colour: over blue it is a bright blue, never white paint.
float3 piece_rim(float3 color, float2 normal, float depth, float much) {
    // The foot's line is as bright as the top's (both about +95 over what is under, measured on
    // the Sound module, which has plain wallpaper behind).
    float lobe = pow(abs(normal.y), 3.5);
    float core = saturate(1.0 - depth / 1.6);
    float glow = 0.22 * exp(-depth / 3.0);
    float lip = lobe * (core + glow);
    float brightest = max(max(color.r, color.g), max(color.b, 0.05));
    float3 light = lerp(float3(1.0, 1.0, 1.0), color / brightest, 0.35);
    return saturate(color + light * (0.62 * lip * much));
}

// How much of a pixel lies less than `t` pixels past its middle, along the way the outline of the
// glass faces. Where that turns (`turns`, 0 along a side to 1 round a corner) a pixel is taken to be
// a little wider and softer than it is: a line about a pixel wide, shared out among those it crosses
// by their bare shares, still comes and goes from one to the next.
float share(float t, float turns) {
    float s = clamp(t, -1.0, 1.0);
    return lerp(saturate(0.5 + t), 0.5 + s - 0.5 * s * abs(s), turns);
}

// Of the glass there is in a pixel, `d` pixels out from the edge, how much lies in the first `wide`
// pixels from it.
float along_edge(float d, float wide, float turns) {
    float glass = share(-d, turns);
    return saturate((glass - share(-d - wide, turns)) / max(glass, 0.0001));
}

// The light on the rim of a menu, `depth` DIPs in from where it faces `normal`, as measured on macOS
// 27's: a line a DIP wide (two pixels at 2x), a third of the way to white. On dark glass as strong all
// round; on light glass strongest along its foot, less along its top, from where it glows on a few
// DIPs into the glass, and faint at its sides; above its foot, where the light that falls through
// gathers, it glows most 3 to 4 DIPs in. `much`: the rim light setting, 1 at its default.
// `line_there`: how much of the glass here is that line (`along_edge`). Asked of the depth alone it
// was a row of dashes round the corners.
float3 menu_rim(
    float3 color, float2 normal, float depth, float line_there, bool dark, float much) {
    float lit;
    if (dark) {
        lit = 0.37 * line_there;
    } else {
        float faced = smoothstep(0.2, 0.8, abs(normal.y));
        float strength = lerp(0.14, normal.y > 0.0 ? 0.62 : 0.40, faced);
        lit = strength * line_there + faced * 0.42 * exp(-depth / 2.5) * (1.0 - line_there);
        float foot = smoothstep(0.2, 0.8, normal.y);
        lit += foot * 0.13 * smoothstep(1.0, 3.5, depth) * exp(-max(depth - 3.5, 0.0) / 4.0);
    }
    return lerp(color, float3(1.0, 1.0, 1.0), saturate(lit * much / (dark ? 0.825 : 0.935)));
}

// The light on the edge of a piece of glass lying on the launcher's: brightest along its top, a faint
// answer along its foot, next to none at its sides. On one `sunken` into the glass, as the search
// field is, it is the other way round.
float3 piece_light(float3 color, float2 normal, float depth, float much, float sunken) {
    float above = saturate(0.5 - normal.y * 4.0);
    float toward = lerp(above, 1.0 - above, sunken);
    return edge_light(color, normal, depth, much * lerp(0.45, 1.25, toward), 0.10);
}

// The fine dark line along a pane, `d` DIPs out from it: on the Dock only at its sides, where no
// light falls (half of what is behind is left there on macOS 27's), and all along a menu (`around`).
float contact(float2 normal, float d, float around) {
    float side = max(saturate((abs(normal.x) - 0.26) / 0.74), around);
    return 0.49 * side * saturate(1.0 - abs(d - 0.25) / 0.60);
}

// The fine dark line all around a menu, as measured on macOS 27's: half a DIP wide, as strong at the
// sides as above and below, and much fainter on light glass. `d` pixels out from it, `shadow` what it
// lies on. It is what the line has of the whole pixel: none of it is under the glass.
float hairline(float d, float turns, bool dark, float shadow) {
    float there = share(0.5 * geometry.x - d, turns) - share(-d, turns);
    return (dark ? 0.80 : 0.17) * there * (1.0 - shadow);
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

// The glass of macOS Tahoe's Spotlight and Apps, as measured on them over a chart of colours and over a
// photo: a light of its own, less than a third of how light what is behind is, and two thirds of its
// colour, which so looks more than twice as strong as there. `c` is what is behind as it is, blurred, and
// two fifths of it from far around (`far_blurred`); `colour` the theme's tint, which it takes as
// `glass_face` does.
float3 calm_face(float3 c, bool dark, float4 colour) {
    float luma = dot(c, float3(0.2126, 0.7152, 0.0722));
    float3 hue = 0.655 * (c - luma);
    if (dark) {
        float3 face = 0.050 + 0.045 * colour.rgb / 0.055 + 0.281 * luma + hue;
        return saturate(lerp(face, colour.rgb, colour.a));
    }
    return saturate((0.692 + 0.316 * luma + hue) * lerp(1.0, colour.rgb / 0.97, 0.55));
}

// The light on its rim, `depth` DIPs in: a line as strong all round, added to what is seen there and
// more in its colour, with next to nothing after it. And the dark line and the short soft shadow around
// it, `d` pixels out from where it faces `normal`: most of that below, next to none above.
float3 calm_rim(float3 color, float depth, bool dark, float much) {
    float there = exp(-2.1 * max(depth - 0.5, 0.0));
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    float3 light = dark ? 0.26 + 0.60 * (color - luma) : 0.10;
    return saturate(color + max(light, 0.0) * there * much);
}

float calm_around(float2 normal, float d, bool dark, float much) {
    float dpi = geometry.x;
    float line_there = saturate(max(0.5 * dpi, 1.0) + 0.5 - d) * (dark ? 0.86 : 0.32);
    float far = saturate(1.0 - max(d, 0.0) / (20.0 * dpi));
    float cast = (0.1225 + 0.0625 * normal.y) * far * far * much;
    return 1.0 - (1.0 - line_there) * (1.0 - cast);
}

// What the glass lets through, tinted at `level`.
float3 dock_tinted(float3 refracted, bool dark, float level) {
    return glass_face(refracted, dark, level, dock_tint);
}

// The Dock's outline: straight sides and round corners.
float dock_outline(float2 p, float2 half_size, float radius, out float2 normal) {
    return rounded_distance(p, half_size, radius, true, normal);
}

// Which way a piece of glass (centre and half size `piece`) bends what is seen through it at `p`,
// `depth` DIPs in: as its outline has it at the edge, and further in by how near each side is, so
// that the way turns evenly all through a wide bevel's corner, with no crease down the middle.
float2 lens_normal(float2 p, float4 piece, float2 normal, float depth) {
    float2 from = p - piece.xy;
    float2 away = max(piece.zw - abs(from), 1.0);
    float2 near = (away.yx * away.yx) * (step(0.0, from) * 2.0 - 1.0);
    return normalize(lerp(normal, normalize(near), smoothstep(0.5, 6.0, depth)));
}

// How much of what is behind is blurred where `dock_pill_pixel` draws: none of it on the Dock.
static float frosted = 0.0;
// What a raised piece of glass there smears it by (`bevel_smear`), and which way.
static float2 raised_smear = float2(0.0, 0.0);
// How much larger than the Dock's its lens is: a large sheet of glass is a thicker one.
static float lens_size = 1.0;
// How much of that a pane has (the Dock and what is on it: none).
static float edge_clear = 0.0;
// Whether it is lit here, or by whoever draws it, once done with what is seen through it.
static bool lit_here = true;
// How much of it is `calm_face`.
static float calm_here = 0.0;

// A surface drawn just as the Dock is: its lens, blur, tint, rim light and shadow. `shift` moves
// where it looks through (a drop lying on it).
float4 dock_pill_pixel(float2 p, float d, float2 normal, bool dark, float2 shift) {
    float coverage = saturate(0.5 - d);
    float dpi = geometry.x;
    float shadow = saturate(1.0 - max(0.0, d / dpi - normal.y * 4.0) / 24.0);
    float dark_line = contact(normal, d / dpi, 0.0) * (dock_edge.x < 0.5 ? 1.0 : edge_clear);
    shadow = (0.34 * dock_light.y * shadow * shadow * shadow + dark_line) * (1.0 - coverage);
    float4 glass = float4(0.0, 0.0, 0.0, shadow);
    if (coverage <= 0.0) {
        return glass;
    }
    float depth = max(-d, 0.0) / dpi;
    float prism_width = 5.88 * lens_size;
    float3 base = dock_tint.rgb;
    float opacity = dock_light.z;
    if (sampling.w > 0.0) {
        opacity = 1.0;
        // The Dock's own glass, or a thicker sheet's (`edge_clear`).
        float own_glass = dock_own.w * (1.0 - edge_clear);
        float2 offset = -normal
            * lerp(dock_lens(depth, lens_size), dock_own_lens(depth), own_glass);
        float2 center = p + offset + shift;
        float level = dock_pill.w;
        float spread = lerp(dock_pill.z, dock_own.z, own_glass);
        float ambient = dock_light.w;
        float contrast = 1.0;
        if (material.y > 0.5 && ambient > 0.0) {
            // The dynamic styles, as the Dock has them.
            float brightness = smoothstep(0.16, 0.84, ambient);
            float bias = dark ? lerp(-0.30, 2.0, brightness) : lerp(0.80, -0.35, brightness);
            level = saturate(level + level * (1.0 - level) * bias);
            spread *= 1.0 + min(level, 0.20)
                * (dark ? lerp(0.45, 1.65, brightness) : lerp(1.55, 0.55, brightness));
            contrast -= min(level, 0.55)
                * (dark ? lerp(0.22, 0.60, brightness) : lerp(0.36, 0.14, brightness));
        }
        // Only a raised piece of glass on it smears what it bends (`bevel_smear`).
        float2 smear = raised_smear;
        float2 split = float2(0.0, 0.0);
        if (depth < prism_width) {
            float u = depth / prism_width;
            float apart = max(dock_optics.y - 0.18, 0.0) * dpi;
            float2 sheet_split = offset * dock_optics.y - normal * apart * 20.0;
            split = lerp(sheet_split, -normal * apart * 36.0, own_glass) * (1.0 - u * u);
        }
        float3 refracted = 0.0;
        float3 as_it_is = 0.0;
        // Right at the edge of a large pane the blur gives way a little, so that what it bends is seen.
        float soften = max(frosted, material.z) * (1.0 - 0.22 * edge_clear * exp(-depth / 5.0));
        // Where the wide blur covers it whole, less than half a step of this one would be seen.
        [branch] if (soften < 0.998) {
            refracted = softened(center, spread, smear * spread, split);
        } else {
            soften = 1.0;
        }
        if (soften > 0.0) {
            refracted = lerp(refracted, smeared(center, smear * page_fx.w, split), soften);
            as_it_is = refracted;
            // Blurring greys what is many-coloured: some of its colour back.
            float grey = dot(refracted, float3(0.2126, 0.7152, 0.0722));
            refracted = saturate(lerp(grey, refracted, 1.0 + 0.25 * frosted));
        }
        float luminance = dot(refracted, float3(0.2126, 0.7152, 0.0722));
        refracted = lerp(luminance, refracted, 1.25 * dock_optics.w);
        float3 sheet = lerp(ambient, saturate(refracted), contrast);
        float3 docks = lerp(ambient, refracted, contrast);
        base = lerp(dock_tinted(sheet, dark, level), dock_face(docks, dark, level, dock_tint),
            own_glass);
        [branch] if (calm_here > 0.0) {
            float3 all_through = lerp(as_it_is, sample_far_blurred(center), 0.4);
            base = lerp(base, calm_face(all_through, dark, dock_tint), calm_here);
        }
    }
    // Deeper in no light of the rim is left.
    [branch] if (lit_here && depth < 16.0) {
        base = dock_rim(base, normal, depth * dpi, dpi, dock_light.x, dark);
    }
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
    raised_smear = n * bevel_smear(edge, drop_optics.x, drop_optics.y);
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

// The launcher's glass: the body, its neck and the Dock's own edge as one liquid, at distance `d`
// from the body alone. Only near the neck does it take the Dock in: everywhere else that edge
// stays the Dock's. `dock_d` is the distance from the Dock, `near` how much of its edge (0..1) is
// taken in there.
float fused_distance(float2 p, float d, inout float2 normal, out float dock_d, out float near) {
    float k = fuse_fx.y;
    float2 neck_n;
    float neck = rounded_distance(p - fuse_neck.xy, fuse_neck.zw, fuse_fx.z, false, neck_n);
    if (fuse_neck.z <= 0.0) {
        // It has let go and drawn back into the Dock.
        neck = 1.0e6;
    }
    float own = smin_with_normal(d, normal, neck, neck_n, k, normal);
    float2 dock_n;
    dock_d = dock_outline(p - fuse_pill.xy, fuse_pill.zw, fuse_fx.x, dock_n);
    near = 1.0 - smoothstep(0.96 * k, 1.1 * k, neck);
    if (near <= 0.0) {
        return own;
    }
    // Less and less of it away from the neck, so the Dock's edge is its own again by the time
    // it is left alone.
    float2 merged_n;
    float merged = smin_with_normal(
        own, normal, dock_d, dock_n, k * (1.0 - smoothstep(0.0, 0.96 * k, neck)), merged_n);
    if (dock_d < 0.0) {
        // Inside the Dock it is the Dock's glass through and through, and fades by `near`.
        normal = merged_n;
        return merged;
    }
    float2 n = lerp(normal, merged_n, near);
    normal = n * rsqrt(max(dot(n, n), 0.0001));
    return lerp(own, merged, near);
}

// How much of `picture` at `at` is a letter: as light, or as dark, as the text is. Icons may be as
// dark, and are marked (`as_picture` in `menu_glass_gpu.rs`), so it is read as it is, unfiltered.
float text_ink(Texture2D<float4> picture, float2 at, bool light_text) {
    float4 top = picture.Load(int3(int2(floor(at)), 0));
    uint3 last = uint3(round(top.rgb * 255.0)) & 1;
    if (last.r == 1 && last.g == 0 && last.b == 1) {
        return 0.0;
    }
    float3 color = top.rgb / max(top.a, 0.02);
    float off = light_text ? 1.0 - min(color.r, min(color.g, color.b))
                           : max(color.r, max(color.g, color.b));
    return saturate(top.a * 2.4 - 0.9) * saturate(1.6 - 4.0 * off);
}

// What is seen through glass that carries text, brought within the text's reach: under dark text
// lifted, under light text dimmed, each place only as far as it needs and keeping its own colour,
// so the glass stays as varied as what is behind it. Light glass is light over anything, and dark
// glass dark. `floor_of`: how light the former is at the least, and how much of what is behind
// that takes with it.
// Then how much of its colour. A menu is light over the darkest wallpaper, yet a pane of glass and
// not a card, so its edges have something to stand out from: the lists inside the windows are the
// same (`draw_open_list`). Control Center's pieces are thinner (`TILES_FLOOR`).
static const float3 MENU_FLOOR = float3(0.48, 0.60, 0.57);
static const float3 SHEET_FLOOR = float3(0.62, 0.34, 1.25);
static const float3 TILES_FLOOR = float3(0.58, 0.28, 1.0);
float3 within_reach(float3 color, bool light_text, float3 floor_of) {
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    float3 hue = color - luma;
    float kept;
    if (light_text) {
        const float most = 0.39;
        kept = max(0.5 * (luma + most - sqrt((luma - most) * (luma - most) + 0.012)), 0.0);
        hue *= lerp(1.10, 0.62, saturate(luma * 1.6));
    } else {
        float least = floor_of.x + floor_of.y * luma;
        kept = 0.5 * (luma + least + sqrt((luma - least) * (luma - least) + 0.004));
        hue *= lerp(1.60, 1.0, saturate(luma * 1.6)) * floor_of.z;
    }
    return saturate(kept + hue);
}

// A dark menu, as measured on macOS 27's over backdrops seen beside it: never as dark as what is
// behind. The glass has a grey light of its own, and half of what is behind comes through on top of
// it, so it stands out from a black window as from a wallpaper; over the brightest it stops where
// white text still reads. Faint colours come through whole, and strong ones a little quieter.
float3 night_glass(float3 color) {
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    float3 hue = color - luma;
    float strong = max(hue.r, max(hue.g, hue.b)) - min(hue.r, min(hue.g, hue.b));
    const float most = 0.46;
    float lit = 0.19 + 0.58 * luma;
    float kept = 0.5 * (lit + most - sqrt((lit - most) * (lit - most) + 0.003));
    return saturate(kept + hue * lerp(1.05, 0.74, saturate(strong)));
}

// A popover, as measured on macOS 26's: denser than a menu, a quarter of how light it is behind on top
// of a tone of its own, dark or light, with the colours nearly whole. `color` is the glass of the
// theme's own tone (`glass_face`).
float3 popover_glass(float3 color, bool dark) {
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    float kept = dark ? 0.073 + 0.329 * luma : 0.695 + 0.304 * luma;
    return saturate(kept + (color - luma) * (dark ? 0.42 : 0.62));
}

// Glass of the theme that carries text: light glass is lifted and dark glass dimmed, as far as the
// tone asks for (`dock_light.w`). With less of it the glass is clear, its text follows what is
// behind (`glass_ink.rs`), and only where that goes against the text is it helped: a little on clear
// glass, more on glass half way, which is neither dark nor light of itself.
// `night`: a menu's in the dark theme (`night_glass`), and a popover's has its own.
float3 for_text(float3 color, bool dark, float light_text, float3 floor_of, bool night) {
    float3 own = turn_fx.y > 0.5 ? popover_glass(color, dark)
        : night ? night_glass(color) : within_reach(color, dark, floor_of);
    color = lerp(color, own, dock_light.w);
    float help = lerp(0.35, 0.72, smoothstep(0.15, 0.50, dock_light.w)) * (1.0 - dock_light.w);
    float3 helped = lerp(within_reach(color, false, floor_of), within_reach(color, true, floor_of), light_text);
    return lerp(color, helped, help);
}

// Clear glass under light text, as macOS 27's Control Center is, measured over backdrops beside it:
// what is dark behind comes through as it is, and what is brighter is held under a soft ceiling, so
// white text still reads over white (about 11 darker over 170 of 255, 40 over 195, and 160 at most).
float3 under_light_text(float3 color) {
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    const float most = 0.63;
    float kept = 0.5 * (luma + most - sqrt((luma - most) * (luma - most) + 0.004));
    return saturate(kept + (color - luma) * lerp(1.0, 0.75, saturate((luma - most) * 3.0)));
}

// Glass brought a little nearer to its text, only where what is behind goes against that.
// `light_text`: 1 under light text, 0 under dark, and between the two as one turns into the other.
float3 for_ink(float3 color, float light_text) {
    // What is lighter behind stays lighter: a help that came and went would leave rings around it.
    float luma = dot(color, float3(0.2126, 0.7152, 0.0722));
    float2 edge = float2(0.47 + 0.22 * luma, 0.47);
    float2 off = luma - edge;
    float2 bend = sqrt(off * off + 0.003) * float2(1.0, -1.0);
    float2 held = 0.5 * (luma + edge + bend);
    return saturate(color + (lerp(held.x, held.y, light_text) - luma) * 0.85);
}

// The launcher's: a menu's glass, a little clearer. Light in the light theme and dark in the dark one
// as far as the tone asks for (`turn_fx.z`); with less of it the glass is clear, and what is still
// against its text is helped.
float3 for_sheet(float3 color, bool dark, float light_text) {
    return for_ink(lerp(color, within_reach(color, dark, SHEET_FLOOR), turn_fx.z), light_text);
}

// How light what is behind is around `p`: far and wide, so that no shape of it is left.
float light_around(float2 p) {
    float3 sum = 0.0;
    [unroll] for (int i = 0; i < 24; ++i) {
        float2 way;
        sincos(2.39996 * i, way.y, way.x);
        float2 tap = p + way * sqrt((i + 0.5) / 24.0) * 52.0 * geometry.x;
        sum += frost.x > 0.0 ? sample_blurred(tap) : sample_desktop(tap);
    }
    return dot(sum / 24.0, float3(0.2126, 0.7152, 0.0722));
}

// Glass of the colour of a cover (`aside.yzw`), `much` of it: deep and even under its text, with a
// little of what is behind, more of it where it bends at the edge, and lit through where the light
// that falls on it gathers, at its lower edge. As far as `even` has it, it is a plain coat instead,
// the same from its top to its foot and to its very edge, as those of macOS 27's widgets are.
float3 dyed_glass(float3 color, float light, float depth, float2 normal, float down, float much, float even) {
    float near_edge = saturate(1.0 - depth / 26.0);
    near_edge *= near_edge;
    float3 colour = aside.yzw * lerp(0.86, 1.08, light) * lerp(1.14, 0.86, down);
    float pool = near_edge * saturate(dot(normal, float2(0.50, 0.87)));
    float sheen = near_edge * saturate(dot(normal, float2(-0.50, -0.87)));
    colour += (aside.yzw + 0.10) * 0.50 * pool + 0.16 * sheen;
    colour = lerp(color, saturate(colour), much * lerp(0.93, 0.78, near_edge));
    return lerp(colour, lerp(color, aside.yzw, much), even);
}

// A drop of coloured glass, `much` of it: full of its colour, lighter toward its foot, where the light
// that falls in gathers, and clearer at its very edge.
float3 drop_glass(float3 color, float3 colour, float light, float depth, float down, float much) {
    float3 lit = colour * lerp(0.95, 1.05, light);
    lit = lerp(lit, 1.0, 0.26 * down * down + 0.05 * (1.0 - down));
    float rim = exp(-depth / 1.8);
    return lerp(color, saturate(lit), much * lerp(0.94, 0.80, rim));
}

// The launcher: the glass of macOS's Spotlight (`calm_face`), the Dock's own (`dock_pill_pixel`) where it
// runs into it, its raised cards and its page on it.
float4 launcher_pixel(float2 p) {
    float dpi = geometry.x;
    bool dark = geometry.w > 0.5;
    float light_text = fuse_fx.w;
    float open_alpha = morph_fx.x > 0.0 ? saturate(morph_fx.x) : 1.0;

    // Round while it is a drop, with the Dock's corners once it is big enough for them.
    float2 normal;
    float d = menu_distance(p, normal);
    float round_ratio = geometry.y / max(min(body.z, body.w), 1.0);
    float square = 1.0 - smoothstep(0.62, 0.95, round_ratio);
    float2 outline_n;
    float outline = dock_outline(p - body.xy, body.zw, geometry.y, outline_n);
    d = lerp(d, outline, square);
    normal = normalize(lerp(normal, outline_n, square));
    float dock_d;
    float dock_near;
    d = fused_distance(p, d, normal, dock_d, dock_near);
    float coverage = saturate(0.5 - d);

    // The display around it, softened: all of it, as it is seen through the glass too. The Dock,
    // in front, does the same with what is behind it (`Pouring`).
    float4 around = 0.0;
    if (frost.y > 0.0 && coverage < 1.0) {
        around = float4(sample_blurred(p), 1.0) * frost.y;
    }
    if (coverage <= 0.0 && d > 62.0 * dpi) {
        return around;
    }

    // The page grows with the glass, and turns within its own part of it.
    float2 size;
    foreground.GetDimensions(size.x, size.y);
    float2 still = p;
    float shown = 1.0;
    bool grows = fuse_content.z > 0.0;
    if (grows) {
        still = fuse_content.xy + (p - body.xy) / fuse_content.z;
        shown = fuse_content.w;
    }
    float2 q = still;
    float4 top = 0.0;
    // Where pages are shown, the one there is and the one turned away from go by as one strip,
    // melting away at either side as far as they are on their way past it.
    bool paged = all(still >= page.xy) && all(still < page.zw);
    bool named = all(still >= tip.xy) && all(still < tip.zw);
    bool turns = going.y > 0.0;
    float edge = min(turn_fx.x, min(abs(page_fx.x), abs(going.x)));
    float aside_of = 1.0;
    if (edge > 0.0) {
        aside_of = smoothstep(0.0, edge, still.x - page.x) * smoothstep(0.0, edge, page.z - still.x);
    }
    // What is scrolled past an end of its view fades out there.
    float faded = 1.0;
    float gone_faded = 1.0;
    if (still.y >= views.x && still.y < views.y) {
        faded = smoothstep(0.0, max(fuse_lens_fx.w, 0.01), still.y - views.x)
            * smoothstep(0.0, max(drop_optics.w, 0.01), views.y - still.y);
    }
    if (still.y >= views.z && still.y < views.w) {
        gone_faded = smoothstep(0.0, max(going.z, 0.01), still.y - views.z)
            * smoothstep(0.0, max(going.w, 0.01), views.w - still.y);
    }
    // How much of each page's picture is seen here.
    float of_page = 1.0;
    float of_gone = 0.0;
    if (paged && !named) {
        of_page = faded;
        if (turns) {
            q.x -= page_fx.x;
            // Nor does what lies under it come along with the page.
            bool under = all(q >= tip.xy) && all(q < tip.zw);
            of_page *= page_fx.y * aside_of * (q.x >= page.x && q.x < page.z && !under ? 1.0 : 0.0);
            float from = still.x - going.x;
            of_gone = going.y * aside_of * (from >= page.x && from < page.z ? 1.0 : 0.0);
        }
    }
    if (grows || turns) {
        top = foreground.SampleLevel(bilinear, q / size, 0.0) * (of_page * shown);
        if (of_gone > 0.0) {
            top += gone.SampleLevel(bilinear, (still - float2(going.x, 0.0)) / size, 0.0)
                * (of_gone * shown);
        }
    } else {
        top = foreground.Load(int3(int2(p), 0)) * of_page;
    }

    // The card here, if there is one, and the shadow of those beside it.
    float raised = 0.0;
    float raised_depth = 0.0;
    float raised_lift = 0.0;
    float raised_down = 0.0;
    float raised_dyed = 0.0;
    float2 raised_n = float2(0.0, -1.0);
    float cast = 0.0;
    if (coverage > 0.0) {
        int count = (int)page_fx.z;
        [loop] for (int c = 0; c < 32; ++c) {
            if (c >= count) {
                break;
            }
            float4 card = cards[c];
            float4 fx = card_fx[c];
            float2 r = still - card.xy;
            float here = shown;
            if (fx.z > 4.5) {
                here *= split_fx.z;
            } else if (fx.z > 0.5) {
                // It goes with its page, and is cut where that ends.
                bool left = fx.z > 2.5;
                bool scrolled = left ? fx.z > 3.5 : fx.z > 1.5;
                r.x -= left ? going.x : page_fx.x;
                here *= left ? going.y : page_fx.y;
                if (turns) {
                    here *= paged ? aside_of : 0.0;
                }
                if (scrolled) {
                    float2 view = left ? views.zw : views.xy;
                    here *= (left ? gone_faded : faded)
                        * (still.y >= view.x && still.y < view.y ? 1.0 : 0.0);
                }
            }
            if (here <= 0.0 || any(abs(r) > card.zw + 14.0 * dpi)) {
                continue;
            }
            float2 n;
            float cd = rounded_distance(r, card.zw, fx.x, true, n);
            float in_it = saturate(0.5 - cd) * here;
            float far = saturate((cd - n.y * 3.5 * dpi) / (13.0 * dpi));
            cast = max(cast, (1.0 - far) * (1.0 - far) * here * (0.7 + 0.6 * fx.y));
            if (in_it > 0.0 && in_it >= raised) {
                raised = in_it;
                raised_depth = max(-cd, 0.0) / dpi;
                raised_lift = fx.y;
                raised_dyed = fx.w;
                raised_down = saturate(r.y / max(card.w * 2.0, 1.0) + 0.5);
                raised_n = n;
            }
        }
    }

    // What splits into drops lies over them.
    float4 split_colour = 0.0;
    if (coverage > 0.0 && split_fx.x > 0.5 && all(still > split_room.xy) && all(still < split_room.zw)) {
        float2 n;
        float4 piece;
        float lift;
        float4 dye;
        float sd = split_distance(still, n, piece, lift, dye);
        float far = saturate((sd - n.y * 3.5 * dpi) / (13.0 * dpi));
        cast = max(cast, (1.0 - far) * (1.0 - far) * shown * (0.7 + 0.6 * lift));
        float in_it = saturate(0.5 - sd) * shown;
        if (in_it > 0.0 && in_it >= raised) {
            raised = in_it;
            raised_depth = max(-sd, 0.0) / dpi;
            raised_lift = lift;
            raised_dyed = 0.0;
            raised_down = saturate((still.y - piece.y) / max(piece.w * 2.0, 1.0) + 0.5);
            raised_n = n;
            split_colour = dye;
        }
    }

    // The raised drops, under the selection and under the chosen tab: each bends what is behind
    // at its own edge, as the cards do.
    float travel = fuse_lens_fx.z;
    float raised_edge = saturate(1.0 - raised_depth / 15.0);
    float2 shift = -raised_n * dock_bend(raised_edge) * travel * raised;
    raised_smear = raised_n * bevel_smear(raised_edge, travel, 15.0) * raised;
    float lens = 0.0;
    float lens_depth = 0.0;
    float2 lens_n = float2(0.0, -1.0);
    if (fuse_lens_fx.y > 0.001 && all(abs(p - fuse_lens.xy) < fuse_lens.zw + 1.0)) {
        float lens_d = rounded_distance(
            p - fuse_lens.xy, fuse_lens.zw, fuse_lens_fx.x, true, lens_n);
        lens = fuse_lens_fx.y * saturate(0.5 - lens_d);
        lens_depth = max(-lens_d, 0.0) / dpi;
        float lens_edge = saturate(1.0 - lens_depth / 12.0);
        shift -= lens_n * dock_bend(lens_edge) * travel * lens;
        raised_smear += lens_n * bevel_smear(lens_edge, travel, 12.0) * lens;
    }
    float tab = 0.0;
    float tab_cast = 0.0;
    float tab_depth = 0.0;
    float tab_down = 0.0;
    float2 tab_n = float2(0.0, -1.0);
    float2 tab_lo = min(drop_lead.xy - drop_lead.zw, drop_tail.xy - drop_tail.zw) - 2.0;
    float2 tab_hi = max(drop_lead.xy + drop_lead.zw, drop_tail.xy + drop_tail.zw) + 2.0;
    float tab_reach = 10.0 * dpi;
    if (drop_neck.w > 0.001 && all(still >= tab_lo - tab_reach) && all(still <= tab_hi + tab_reach)) {
        float td = drop_distance(still);
        float2 e = float2(1.0, 0.0);
        float2 g = float2(
            drop_distance(still + e.xy) - drop_distance(still - e.xy),
            drop_distance(still + e.yx) - drop_distance(still - e.yx)) * 0.5;
        float slope = length(g);
        if (slope > 1e-4) {
            tab_n = g / slope;
            td /= max(slope, 1.0);
        }
        tab = drop_neck.w * shown * saturate(0.5 - td);
        float far = saturate((td - tab_n.y * 2.0 * dpi) / (8.0 * dpi));
        tab_cast = drop_neck.w * shown * (1.0 - far) * (1.0 - far);
        tab_depth = max(-td, 0.0) / dpi;
        tab_down = saturate((still.y - tab_lo.y) / max(tab_hi.y - tab_lo.y, 1.0));
        float tab_edge = saturate(1.0 - tab_depth / 12.0);
        shift -= tab_n * dock_bend(tab_edge) * travel * tab;
        raised_smear += tab_n * bevel_smear(tab_edge, travel, 12.0) * tab;
    }

    // Frosted all over but by the Dock, whose clear glass it runs into for as long as a neck
    // joins the two.
    float joined = saturate(fuse_fx.y / (30.0 * dpi));
    float own = lerp(1.0, smoothstep(-4.0 * dpi, 46.0 * dpi, dock_d), joined);
    float frost_here = max(frost.x * own, frost.y);
    frosted = frost_here;
    lens_size = lerp(1.0, 3.2, own);
    edge_clear = own;
    lit_here = false;
    // macOS's Spotlight's glass, but where it runs into the Dock's.
    float calm = aside.x * own;
    calm_here = calm;
    float4 glass = dock_pill_pixel(p, d, normal, dark, shift);
    if (coverage < 1.0) {
        // One piece of glass casts no shadow on itself.
        float body_a = coverage * (sampling.w > 0.0 ? 1.0 : dock_light.z);
        // The Dock casts none, and so large a pane a wide soft one, as macOS's: most of it below.
        float fall = clamp(1.0 - (d / dpi - normal.y * 19.0) / 42.0, 0.0, 1.45);
        float cast_on = glass.a - body_a + 0.18 * fall * fall * material.x * own * (1.0 - coverage);
        glass.a = body_a + cast_on * smoothstep(0.0, 20.0 * dpi, dock_d);
        glass.a = lerp(glass.a, body_a + (1.0 - coverage) * calm_around(normal, d, dark, material.x), calm);
    }
    if (coverage > 0.0) {
        float depth = max(-d, 0.0) / dpi;
        // The light under the pointer, which the edges near it catch.
        float light = 0.0;
        if (glow.w > 0.0) {
            float away = length(p - glow.xy) / max(glow.z, 1.0);
            light = glow.w * exp(-3.2 * away * away);
        }
        float3 lit = glass.rgb / max(glass.a, 0.001);
        // What is seen through it, before anything is done for the text.
        float3 clear_here = lit;
        if (own > 0.0) {
            float3 through = for_sheet(lit, dark, light_text);
            // Light falls on it from above.
            float down = saturate((p.y - body.y) / max(body.w * 2.0, 1.0) + 0.5);
            through = lerp(through, 1.0, (1.0 - down) * (1.0 - down) * 0.04);
            // The calm one is within its text's reach as it is.
            through = lerp(through, lit, aside.x);
            lit = lerp(lit, through, own);
        }
        // Where it runs into the Dock its edge is the Dock's.
        float3 rim = edge_light(lit, normal, depth, dock_light.x, 0.0);
        if (own < 1.0) {
            rim = lerp(dock_rim(lit, normal, depth * dpi, dpi, dock_light.x, dark), rim, own);
        }
        rim = lerp(rim, calm_rim(lit, depth, dark, dock_light.x), calm);
        glass.rgb = rim * glass.a;
        // Its edge splits the light: cool where it comes from, warm across.
        float fringe = saturate(1.0 - depth / 7.0);
        fringe *= fringe * frost_here * dock_optics.y * 1.1 * (1.0 - calm);
        float side = dot(normal, float2(-0.60, -0.80));
        glass.rgb += fringe * abs(side) * glass.a
            * (side > 0.0 ? float3(-0.03, 0.01, 0.10) : float3(0.09, 0.01, -0.04));

        // Its pieces lie a little above it: a soft shadow, no heavier than it takes to see that.
        glass.rgb *= 1.0 - lerp(0.10, 0.24, light_text) * cast * (1.0 - raised) * (1.0 - calm);
        float dyed = raised * raised_dyed;
        if (dyed > 0.0) {
            float light_there = sampling.w > 0.0 ? light_around(p) : 0.5;
            glass.rgb = dyed_glass(glass.rgb / max(glass.a, 0.001), light_there, raised_depth,
                raised_n, raised_down, dyed, 0.0) * glass.a;
        }
        if (split_colour.w > 0.0) {
            float light_there = sampling.w > 0.0 ? light_around(p) : 0.5;
            glass.rgb = drop_glass(glass.rgb / max(glass.a, 0.001), split_colour.rgb, light_there,
                raised_depth, raised_down, raised * split_colour.w) * glass.a;
            raised_dyed = split_colour.w;
            dyed = raised * split_colour.w;
        }
        // On the calm glass they are only a little lighter than it, flat, and the chosen one is marked
        // as what is pointed at is.
        float mark = lerp(-0.10, 0.165, light_text);
        float3 flat_piece = glass.rgb
            + raised * glass.a * lerp(0.067, mark, saturate(raised_lift)) * (1.0 - raised_dyed);
        if (raised > 0.0) {
            float sunken = saturate(-raised_lift);
            float fill = lerp(0.36, 0.13, light_text) * (1.0 - 0.75 * raised_dyed);
            fill *= lerp(1.30 - 0.60 * raised_down, 1.05, sunken);
            fill = lerp(fill, lerp(0.58, 0.34, light_text) * (1.12 - 0.26 * raised_down), saturate(raised_lift));
            glass.rgb = lerp(glass.rgb, glass.aaa, raised * fill);
            // The panel's own shadow falls into what is sunken, from above.
            float shade = sunken * saturate(-raised_n.y) * exp(-raised_depth / 3.2);
            glass.rgb *= 1.0 - raised * shade * lerp(0.13, 0.26, light_text);
            glass.rgb = lerp(glass.rgb, piece_light(glass.rgb / max(glass.a, 0.001), raised_n,
                raised_depth, dock_light.x, sunken) * glass.a, raised);
            float rim = saturate(1.0 - raised_depth / 1.4) * light * 0.35;
            glass.rgb = lerp(glass.rgb, glass.aaa, raised * saturate(rim));
            glass.rgb = lerp(glass.rgb, flat_piece, calm);
        }
        glass.rgb *= 1.0 - lerp(0.12, 0.28, light_text) * tab_cast * raised * (1.0 - tab) * (1.0 - calm);
        if (tab > 0.0) {
            // A lens sliding in the bar: clear, and bright along its top from within.
            float fill = lerp(0.48, 0.19, light_text) * (1.35 - 0.70 * tab_down);
            float3 marked = glass.rgb + tab * mark * glass.a;
            glass.rgb = lerp(glass.rgb, glass.aaa, tab * fill);
            glass.rgb = lerp(glass.rgb, piece_light(glass.rgb / max(glass.a, 0.001), tab_n,
                tab_depth, 1.15 * dock_light.x, 0.0) * glass.a, tab);
            glass.rgb = lerp(glass.rgb, marked, calm);
        }
        if (lens > 0.0) {
            float down = saturate((p.y - fuse_lens.y) / max(fuse_lens.w * 2.0, 1.0) + 0.5);
            float fill = lerp(0.32, 0.15, light_text) * (1.14 - 0.28 * down);
            float3 marked = glass.rgb + lens * mark * glass.a;
            glass.rgb = lerp(glass.rgb, glass.aaa, lens * fill);
            glass.rgb = lerp(glass.rgb, edge_light(glass.rgb / max(glass.a, 0.001), lens_n,
                lens_depth, 0.85 * dock_light.x, 0.12) * glass.a, lens);
            glass.rgb = lerp(glass.rgb, marked, calm);
        }
        if (calm > 0.0) {
            glass.rgb = clamp(glass.rgb, 0.0, glass.a);
        }
        light *= lerp(0.06, 0.035, light_text) * (1.0 + 3.0 * saturate(1.0 - depth / 1.8)) * (1.0 - calm);
        glass.rgb = lerp(glass.rgb, glass.aaa, saturate(light));

        // Clear glass shows what is behind as it is. Right around the letters, and only there, it
        // is smoothed out: over something even nothing of it is seen. Frosted glass needs none of it.
        [branch] if (sampling.w > 0.0 && frost_here < 0.95) {
            float ink = 0.0;
            float weights = 0.0;
            float3 soft = 0.0;
            [unroll] for (int i = 0; i < 56; ++i) {
                float2 way;
                sincos(2.39996 * i, way.y, way.x);
                float far = sqrt((i + 0.5) / 56.0);
                float weight = exp(-3.0 * far * far);
                float2 tap = way * far * 9.5 * dpi;
                if (of_page > 0.0) {
                    ink += weight * of_page
                        * text_ink(foreground, q + tap, light_text > 0.5);
                }
                if (of_gone > 0.0) {
                    float2 from = still - float2(going.x, 0.0) + tap;
                    ink += weight * of_gone
                        * text_ink(gone, from, light_text > 0.5);
                }
                weights += weight;
                soft += sample_desktop(p + shift + way * far * 18.0 * dpi);
            }
            float near_ink = saturate(ink / weights * 6.5);
            near_ink *= near_ink * (3.0 - 2.0 * near_ink) * shown;
            if (near_ink > 0.0) {
                soft /= 56.0;
                float soft_luma = dot(soft, float3(0.2126, 0.7152, 0.0722));
                soft = saturate(lerp(soft_luma, soft, 1.25 * dock_optics.w));
                float3 even = dock_tinted(soft, dark, dock_pill.w);
                float much = near_ink * 0.80 * (1.0 - 0.35 * max(lens, tab)) * (1.0 - frost_here) * (1.0 - dyed);
                // Only what differs from its surroundings goes, so even glass stays as it is.
                glass.rgb = saturate(glass.rgb + much * glass.a
                    * (for_sheet(even, dark, light_text) - for_sheet(clear_here, dark, light_text)));
            }
        }
        if (frost_here > 0.0) {
            // Finer than the display's steps, so its wide soft gradients show no bands.
            float grain = frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715)))) - 0.5;
            glass.rgb = saturate(glass.rgb + grain * glass.a / 255.0);
        }
    }
    // Over the Dock itself it only covers the edge it joins, melting into the Dock's own glass
    // before its icons.
    float over = smoothstep(-6.0 * dpi, -0.5 * dpi, dock_d) * (dock_d < 0.0 ? dock_near : 1.0);
    // White and dark ink on the calm glass: light added to it, or taken from it, so that it is in the
    // glass's own colour. What is all there, as a picture is, stays as it is.
    float inked = 0.0;
    if (calm > 0.0 && top.a > 0.0) {
        float3 ink = top.rgb / max(top.a, 0.02);
        float off = light_text > 0.5 ? 1.0 - min(ink.r, min(ink.g, ink.b)) : max(ink.r, max(ink.g, ink.b));
        inked = calm * saturate(1.6 - 4.0 * off);
    }
    glass *= open_alpha * over;
    top *= coverage * open_alpha * over;
    glass += around * (1.0 - glass.a);
    float4 seen = top + glass * (1.0 - top.a);
    if (inked > 0.0) {
        float3 added = seen.a - max(seen.a - glass.rgb - top.a, 0.0) - (top.a - top.rgb);
        float3 taken = max(glass.rgb - top.a, 0.0) + top.rgb;
        seen.rgb = lerp(seen.rgb, clamp(lerp(taken, added, light_text), 0.0, seen.a), inked);
    }
    return seen;
}

float4 menu_pixel(float4 position : SV_Position) : SV_Target {
    float2 p = position.xy;
    if (fuse_pill.z > 0.0) {
        return launcher_pixel(p);
    }
    float4 top;
    if (fuse_content.z > 0.0) {
        // Shrinking as it closes, all of it.
        float2 size;
        foreground.GetDimensions(size.x, size.y);
        float2 at = fuse_content.xy + (p - body.xy) / fuse_content.z;
        top = all(at >= 0.0) && all(at < size) ? foreground.SampleLevel(bilinear, at / size, 0) : 0.0;
    } else {
        top = foreground.Load(int3(int2(p), 0));
    }
    float highlight = 0.0;
    if (lighting.w > 0.001 && all(abs(p - hover.xy) < hover.zw + 0.5)) {
        float2 hover_normal;
        float hd = rounded_distance(p - hover.xy, hover.zw, lighting.z, true, hover_normal);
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
        tile_dye = tile_fx[0].z;
        tile_even = tile_fx[0].w;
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
    float turns = smoothstep(0.0, 0.1, 2.0 * abs(normal.x * normal.y));
    float coverage = share(-d, turns);
    float d_dip = d / dpi;
    // Wide, soft outer elevation shadow + subtle contact shadow. Softly suppress shadow right
    // along the Dock's top bevel while the capillary meniscus is fused into the Dock so there
    // is never a dark smudge separating the emerging glass from the Dock lip.
    // Control Center's pieces: round them all alike, not leaning down. Outside them `normal` is the
    // nearest piece's, and it turns at once where another becomes the nearest: a shade leaning on it
    // would be cut there in a straight line.
    float lean = tiles_info.x > 0.5 ? 0.0 : 1.0;
    float wide_sh = saturate(1.0 - max(0.0, d_dip - lean * normal.y * 8.0) / 23.5);
    float tight_sh = saturate(1.0 - max(0.0, d_dip - lean * normal.y * 2.0) / 10.5);
    float lip_shadow_mask = (dock_lip_y > 0.0 && meniscus_active > 0.001)
        ? lerp(1.0, smoothstep(dock_lip_y + 1.0 * dpi, dock_lip_y - 10.0 * dpi, p.y), meniscus_active)
        : 1.0;
    // Thicker glass lies further above what is under it.
    // Control Center's pieces cast next to none, as macOS 27's: a faint shade close round them.
    bool in_pieces = tiles_info.x > 0.5;
    float cast = in_pieces
        ? 0.05 * wide_sh * wide_sh * wide_sh + 0.03 * tight_sh * tight_sh
        : (dark ? 0.34 : 0.40) * wide_sh * wide_sh * wide_sh
            + (dark ? 0.14 : 0.12) * tight_sh * tight_sh;
    // A menu's shadow is faint, as measured on macOS 27's, and falls a little downward: on dark glass
    // a heavy one would be a black frame round it, and light glass casts as little (a seventh of
    // what is behind 2..4 DIPs below it, a twentieth above).
    if (tiles_info.x <= 0.5) {
        float faint = saturate(1.0 - max(d_dip, 0.0) / (dark ? 16.0 + 5.0 * normal.y : 18.0 + 6.0 * normal.y));
        float own = dark ? 0.13 + 0.07 * normal.y : 0.14 + 0.05 * normal.y;
        cast = lerp(cast, own * faint * faint, frost_mix);
    }
    // A card's is as macOS 27's widgets have it, the same all round (a sixth of what is behind in the
    // first two DIPs with the line below, a twenty-fifth in the next two, none past nine).
    float card_sh = saturate(1.0 - max(0.0, d_dip) / 9.0);
    cast = lerp(cast, 0.09 * card_sh * card_sh, tile_card);
    // The Dock's line while it pours out of it, and a menu's once it is out; Control Center's pieces
    // keep theirs, at their sides only: above and below, where the light falls, and round their
    // corners, macOS 27 has none.
    float side_x = normal.x * normal.x;
    float line_there = in_pieces
        ? 0.45 * lerp(side_x * side_x, 1.0, tile_card) * hairline(d, turns, true, cast)
        : lerp(contact(normal, d_dip, 0.0) * (1.0 - coverage), hairline(d, turns, dark, cast),
            frost_mix);
    float shadow_alpha = (cast * (1.0 - coverage) + line_there) * lip_shadow_mask * material.x;
    if (stem.y < 0.0) {
        // The island's: its own shape a little lower and rounder, the same all the way round, with
        // no line along its sides and none where it meets the top edge.
        float2 unused;
        float low = rounded_distance(
            p - body.xy - float2(0.0, 8.0 * dpi), body.zw, geometry.y + 10.0 * dpi, false, unused);
        float soft = saturate(1.0 - max(0.0, low / dpi + 6.0) / 34.0);
        soft = soft * soft * (3.0 - 2.0 * soft);
        shadow_alpha = 0.34 * soft * soft * (1.0 - coverage) * material.x
            * smoothstep(0.0, 44.0 * dpi, p.y);
    }
    float4 glass = float4(0.0, 0.0, 0.0, shadow_alpha);
    if (coverage > 0.0) {
        // How deep the glass there is in this pixel lies, not its middle, which may be outside.
        float depth = max(d > -0.5 ? 0.25 - 0.5 * d : -d, 0.0) / dpi;
        const float prism_width = 5.88;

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
            float2 bent = meniscus_active > 0.001 ? normal : lens_normal(p, shape, normal, depth);
            // The Dock's lens while it pours out of it, a menu's once it is out.
            float2 offset = -bent * lerp(dock_lens(depth, 1.0) * ray_scale,
                menu_lens(shape, depth, saturate(-bent.y)) * lens_there, frost_mix);
            bool pieces = tiles_info.x > 0.5;
            if (pieces) {
                offset = -bent * piece_lens(shape, depth);
            }
            float2 center = p + offset;

            // Gaussian-weighted frosted blur (a spiral of taps, so nothing behind lines up with
            // them), as wide at its edge as anywhere, tightening smoothly toward the Dock's crystal clarity as the droplet emerges or re-absorbs.
            float base_blur = lerp(dark ? 2.8 : 3.8, dark ? 3.8 : 4.6, standard_menu);
            float blur = base_blur * dpi * lerp(0.45, 1.0, frost_mix) * geometry.z;
            // Control Center's modules are thicker glass than a menu: more frost behind their
            // labels, as macOS draws them.
            blur *= tiles_info.x > 0.5 ? 1.7 : 1.0;
            // The lens is seen sharp, squeezed as it bends, as macOS 27's is: not smeared along.
            float2 along = bent * blur;
            float2 across = float2(-bent.y, bent.x) * blur;
            // Subtle RGB chromatic dispersion confined to the outer curved squircle lip. macOS 27's
            // pieces have none: what their rims bend keeps its colours.
            float2 split = float2(0.0, 0.0);
            if (depth < prism_width && !pieces) {
                float u = depth / prism_width;
                split = (offset * dock_optics.y - normal * max(dock_optics.y - 0.18, 0.0) * 20.0 * dpi) * (1.0 - u * u);
            }
            float3 through = 0.0;
            // Where the wide blur covers it whole, nothing of this one would be seen.
            [branch] if (material.z < 1.0) {
                float taken = 0.0;
                [branch] if (dot(split, split) > 0.01) {
                    [unroll] for (int i = 0; i < 32; ++i) {
                        float2 way;
                        sincos(2.39996 * i, way.y, way.x);
                        float far = sqrt((i + 0.5) / 32.0) * 1.5;
                        float weight = exp(-1.75 * far * far);
                        float2 tap = center + (along * way.x + across * way.y) * far;
                        through += weight * float3(sample_desktop(tap + split).r,
                            sample_desktop(tap).g, sample_desktop(tap - split).b);
                        taken += weight;
                    }
                } else {
                    [unroll] for (int j = 0; j < 32; ++j) {
                        float2 way;
                        sincos(2.39996 * j, way.y, way.x);
                        float far = sqrt((j + 0.5) / 32.0) * 1.5;
                        float weight = exp(-1.75 * far * far);
                        through += weight
                            * sample_desktop(center + (along * way.x + across * way.y) * far);
                        taken += weight;
                    }
                }
                through /= taken;
            }
            float3 weights = float3(0.2126, 0.7152, 0.0722);
            if (material.z > 0.0) {
                evenly = material.z >= 1.0;
                through = lerp(through, smeared(center, float2(0.0, 0.0), split), material.z);
            }
            // Blurring greys what is many-coloured: some of its colour back, as the launcher has it.
            float colourful = 1.25 * dock_optics.w * (1.0 + 0.25 * material.z);
            through = saturate(lerp(dot(through, weights), through, colourful));
            // A piece of Control Center is clear glass: four tenths of the theme's tone.
            float level = dock_pill.w * (tiles_info.x > 0.5 ? 0.25 : 1.0);
            if (material.y > 0.5) {
                // The dynamic styles: the tint follows what is behind, as the Dock's does.
                float ambient = dot(through, weights);
                float brightness = smoothstep(0.16, 0.84, ambient);
                float bias = dark ? lerp(-0.30, 2.0, brightness) : lerp(0.80, -0.35, brightness);
                level = saturate(level + level * (1.0 - level) * bias);
                float compression = dark ? lerp(0.22, 0.60, brightness) : lerp(0.36, 0.14, brightness);
                through = lerp(ambient, through, 1.0 - min(level, 0.55) * compression);
            }
            color = dock_tinted(through, dark, level);

            // The one thing a menu's glass does that the Dock's does not: it carries text, and is
            // brought within its reach as far as each place needs. That comes in as the surface
            // leaves the Dock, evenly to its edge: left darker there, the glass would have a dark
            // frame.
            float3 floor_of = tiles_info.x > 0.5 ? TILES_FLOOR : MENU_FLOOR;
            bool night = dark && tiles_info.x <= 0.5;
            if (tiles_info.x > 0.5 && dock_light.w < 0.5) {
                // A piece of clear glass under its light text, as macOS 27's: as light as what is
                // behind up to a ceiling, never past it, however bright that is.
                color = lerp(color, under_light_text(color), frost_mix * material.w);
            } else {
                float helped = tiles_info.x > 0.5 ? 0.45 : 1.0;
                color = lerp(color, for_text(color, dark, material.w, floor_of, night), frost_mix * helped);
            }
        }

        if (tile_dye > 0.0) {
            float light_there = sampling.w > 0.0 ? light_around(p) : 0.5;
            float down = saturate((p.y - shape.y) / max(shape.w * 2.0, 1.0) + 0.5);
            color = dyed_glass(color, light_there, depth, lens_normal(p, shape, normal, depth), down, tile_dye, tile_even);
            opacity = lerp(opacity, 1.0, tile_dye);
        }

        // A lifted piece (hovered or pressed) catches more light, as glass raised toward the eye.
        color = lerp(color, float3(1.0, 1.0, 1.0), lift * (dark ? 0.10 : 0.22));

        // While it pours out of the Dock its edge is the Dock's, and a menu's once it is out;
        // Control Center's pieces have macOS 27's: a fine bright line above and below.
        float rim_much = dock_light.x * (1.0 + 0.3 * lift);
        if (tiles_info.x > 0.5) {
            color = piece_rim(color, normal, depth, rim_much);
            // At their sides the glass itself goes darker along its very edge, as macOS 27's does:
            // the shade outside is lost over something light, and this line still draws them there
            // (30 to 42 darker than the glass over a light wallpaper, measured).
            color *= 1.0 - 0.39 * (1.0 - tile_card) * side_x * side_x * saturate(1.0 - depth / 0.6);
        } else [branch] if (depth < 18.0) {
            // Deeper in no light of the rim is left.
            float line_wide = max(0.89 * dpi, 1.0);
            float3 rim = menu_rim(
                color, normal, depth, along_edge(d, line_wide, turns), dark, rim_much);
            [branch] if (frost_mix < 1.0) {
                rim = lerp(edge_light(color, normal, depth, rim_much, 0.0), rim, frost_mix);
            }
            color = rim;
        }
        // Finer than the display's steps, so its wide soft gradients show no bands.
        float grain = frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715)))) - 0.5;
        color = saturate(color + grain * material.z / 255.0);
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
    bool over = all(p >= tip.xy) && all(p < tip.zw);
    top *= (over ? 1.0 : coverage) * open_alpha;
    return top + glass * (1.0 - top.a);
}
