// Mako2 GPU Window Animation Shaders v2 (Direct3D 11 SM 4.0)
// Supports:
//   mode 0.0: Authentic 2-Stage Apple Genie Minimize (window -> Dock icon)
//   mode 1.0: Authentic 2-Stage Apple Genie Restore  (Dock icon -> window)
//   mode 2.0: Apple Top-to-Bottom Proportional Scale Open
//   mode 3.0: Apple Top-to-Bottom Proportional Scale Close
//   mode 4.0: Apple Top-to-Bottom Scale Maximize / Unmaximize (live cross-morph)
//   mode 5.0: Activate (a window behind others brought forward: grows in about its bottom)

static const float PI = 3.14159265359;
// Genie progress from which the window fades into the Dock icon.
static const float GENIE_MELT_FROM = 0.85;
// Activation progress by which the window is drawn solid (`activate_frame` mirrors it).
static const float ACTIVATE_SOLID_AT = 0.35;

cbuffer AnimParams : register(b0) {
    float4 viewport;      // x = overlay_x, y = overlay_y, z = overlay_w, w = overlay_h
    float4 src_rect;      // x, y, w, h in physical screen px
    float4 dst_rect;      // x, y, w, h in physical screen px
    float4 uv_bounds;     // u_min, v_min, u_max, v_max of the texture the mesh spans
    float4 params0;       // x = progress [0..1], y = mode, z = master_alpha, w = entry_y
    float4 params1;       // x = crossfade_mix, y = has_second_tex, z = reserved, w = reserved
    float4 backdrop_rect; // x, y, w, h of backdrop patch in physical screen px
    float4 extra;         // x = inv_overlay_w, y = inv_overlay_h, z = reserved, w = reserved
    float4 hole_rect;     // x, y, w, h (screen px) the backdrop leaves clear; w = 0: none
    float4 patch_rect;    // x, y, w, h (screen px) `tex_patch` covers inside the hole; w = 0: none
    float4 backdrop_uv;   // u_min, v_min, u_max, v_max of `tex_backdrop` covered by `backdrop_rect`
};

Texture2D tex_primary    : register(t0);
Texture2D tex_secondary  : register(t1);
Texture2D tex_backdrop   : register(t2);
Texture2D tex_patch      : register(t3);
SamplerState samp_aniso  : register(s0);

struct BackdropOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

// Pass 1: 4-vertex triangle strip covering `backdrop_rect` (Open / Maximize / Activate).
// `backdrop_uv` maps the quad directly into `tex_backdrop`'s coordinate space (`[0, 0, 1, 1]` when
// `tex_backdrop` covers `backdrop_rect` alone, or `backdrop_rect` normalized against
// `anim.monitor_bounds` when `tex_backdrop` is a full-monitor backdrop). Drawn opaque.
BackdropOut backdrop_vs(uint vid : SV_VertexID) {
    float2 corner = float2((vid & 1u) ? 1.0 : 0.0, (vid & 2u) ? 1.0 : 0.0);
    float2 world = backdrop_rect.xy + corner * backdrop_rect.zw;
    float2 rel = (world - viewport.xy) * extra.xy;

    BackdropOut o;
    o.pos = float4(rel.x * 2.0 - 1.0, 1.0 - rel.y * 2.0, 0.0, 1.0);
    o.uv = saturate(lerp(backdrop_uv.xy, backdrop_uv.zw, corner));
    return o;
}

float4 backdrop_ps(BackdropOut i) : SV_Target {
    // The Dock's glass: a screen copy has the Dock in it; left clear, the glass sees what is
    // really behind it instead of a copy of itself.
    float2 world = i.pos.xy + viewport.xy;
    if (hole_rect.z > 0.0 && all(world >= hole_rect.xy) && all(world < hole_rect.xy + hole_rect.zw)) {
        // What the glass saw there before the window moved (its own capture, without the Dock):
        // the glass keeps showing it, with the window growing in over it, instead of the real
        // window that is already in front under the overlay.
        if (patch_rect.z > 0.0 && all(world >= patch_rect.xy) && all(world < patch_rect.xy + patch_rect.zw)) {
            float2 puv = (world - patch_rect.xy) / patch_rect.zw;
            return float4(tex_patch.Sample(samp_aniso, puv).rgb, 1.0);
        }
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    float4 bg = tex_backdrop.Sample(samp_aniso, i.uv);
    return float4(bg.rgb, 1.0);
}

struct MeshIn {
    float2 uv : TEXCOORD0; // static 64x64 grid in [0, 1]^2
};

struct MeshOut {
    float4 pos        : SV_Position;
    float2 tex_uv     : TEXCOORD0; // texture sample UV (streams naturally into Dock in Genie)
    float2 edge_uv    : TEXCOORD1; // mesh boundary UV for analytical anti-aliasing
    float2 world      : TEXCOORD2;
    float  alpha      : TEXCOORD3;
    float  lip_amount : TEXCOORD4;
};

float smootherstep(float x) {
    float t = saturate(x);
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

// Critically-damped spring (zeta = 1.0, omega = 6.2), normalized so s(0) = 0 and s(1) = 1:
// zero initial velocity (no hard launch snap), smooth acceleration, and soft landing.
float scale_spring(float t) {
    float p = saturate(t);
    const float w = 6.2;
    float norm = 1.0 - (1.0 + w) * exp(-w);
    return (1.0 - (1.0 + w * p) * exp(-w * p)) / norm;
}

MeshOut mesh_vs(MeshIn inp) {
    float u = inp.uv.x;
    float v = inp.uv.y;

    float mode = params0.y;
    float progress = saturate(params0.x);
    float entry_y = params0.w;

    float2 world = float2(0.0, 0.0);
    float2 tex_uv = float2(u, v);
    float anim_alpha = params0.z;
    float lip_amount = 0.0;

    if (mode < 1.5) {
        // macOS Dock genie (bottom Dock). One parameter `p` on a linear 500 ms clock; restore is
        // the exact time reverse of minimize. The window's side edges follow a half-cosine profile
        // anchored at `base`, which first narrows to the target width (`e1`) while its leading
        // edge travels toward the Dock (`e2`). The far edge is held at the target's near edge, and
        // past it the window sits at the target width. Texture rows map linearly onto the span.
        float p = (mode < 0.5) ? progress : 1.0 - progress;

        float wx = src_rect.x;
        float wy = src_rect.y;
        float ww = max(src_rect.z, 1.0);
        float wh = max(src_rect.w, 1.0);
        float tx = dst_rect.x;
        float ty = dst_rect.y;
        float tw = max(dst_rect.z, 1.0);
        float th = max(dst_rect.w, 1.0);

        // Travel direction: down when the window starts above the target (the usual case).
        bool down = wy <= ty;
        float L0 = tx - wx;
        float R0 = (tx + tw) - (wx + ww);
        float K, E, S0, F, D, A;
        if (down) {
            K = wh; E = ty; S0 = wy; F = ty + th;
            D = min(ty - (wy + wh), 0.0);
            A = (D >= 0.0) ? ty - wy : wh;
        } else {
            K = -wh; E = ty + th; S0 = wy + wh; F = ty;
            D = max(E - wy, 0.0);
            A = (D <= 0.0) ? E - S0 : -wh;
        }
        if (abs(A) < 5.0) {
            A = down ? 5.0 : -5.0;
        }

        // Split the clock between the narrowing and the travel, from the distances involved.
        float gap = abs(A - K);
        float m = max((abs(R0) + abs(L0)) * 0.125, abs(D + D));
        float n1 = floor(log(abs(m) * 0.5 + 1.0)) * 50.0;
        float n2 = max(floor(log(abs(A) * 0.5 + 1.0)) * 50.0, 1.0);
        float xg = saturate(gap / abs(A));
        float a = (acos(clamp(1.0 - (xg + xg), -1.0, 1.0)) / PI) * n2;
        float shift = (a < n1) ? n1 - a : 0.0;
        float T1 = max(max(a, n1), 1e-3);
        float N = n2 + shift;
        // One continuous motion: the travel starts while the narrowing is still under way
        // (Apple's split runs them back to back, and the window visibly stops in between).
        float k1 = saturate(T1 / N);
        float s2 = (shift / N) * 0.4;
        float e1 = 0.5 - 0.5 * cos(PI * saturate(p / max(k1, 1e-3)));
        float e2 = 0.5 - 0.5 * cos(PI * saturate((p - s2) / (1.0 - s2)));

        float Lx = L0 * e1;
        float Rx = R0 * e1;
        float base = e1 * D + S0;
        float len = trunc(A + 0.5);
        if (abs(len) < 1.0) {
            len = down ? 1.0 : -1.0;
        }
        float lead = base + A * e2;
        float trail = K + lead;
        float trail_c = trail;
        if (e2 > 0.0) {
            bool keep = down ? (trail < E) : (E < trail);
            if (!keep) {
                trail_c = E;
            }
        }
        bool has_head = gap < abs(A * e2);
        float head = down ? min(trail, F) : max(trail, F);
        float last = has_head ? head : trail_c;

        // The leading edge only ever moves toward the Dock. Apple's math first lifts the whole
        // window clear of the Dock when it sits behind it (base moves by D), which reads as a
        // hop; instead the leading edge goes straight to its end on the travel clock, and the
        // part behind the Dock is gathered in by the trailing edge (which keeps Apple's path).
        float lead_mono = S0 + (D + A) * e2;

        // Grid rows run top to bottom of the window texture.
        float y_top = down ? lead_mono : last;
        float y_bot = down ? last : lead_mono;
        float y = lerp(y_top, y_bot, v);

        bool in_head = has_head && (down ? (y > trail_c) : (y < trail_c));
        float el_trail = 0.5 - 0.5 * cos(PI * (trail_c - base) / len);
        float edge_k;
        if (in_head) {
            float span = head - trail_c;
            float f = (abs(span) > 1e-3) ? saturate((y - trail_c) / span) : 1.0;
            edge_k = lerp(el_trail, 1.0, f);
        } else {
            edge_k = 0.5 - 0.5 * cos(PI * (y - base) / len);
        }
        float x_left = wx + Lx * edge_k;
        float x_right = wx + ww + Rx * edge_k;

        world = float2(lerp(x_left, x_right, u), y);
        tex_uv = float2(u, v);
        lip_amount = 0.0;
        // The last stretch melts into the icon instead of vanishing at full opacity (and a
        // restore, the time reverse, fades in as it leaves the icon).
        anim_alpha *= 1.0 - smoothstep(GENIE_MELT_FROM, 1.0, p);
    } else if (mode < 2.5) {
        // Mode 2: open, as a macOS window ordering in: it grows from a little smaller about its
        // own centre while it fades in, both easing out (the time reverse of mode 3's close).
        float e = 1.0 - pow(1.0 - progress, 3.2);
        float sc = lerp(0.90, 1.0, e);
        float cx = src_rect.x + src_rect.z * 0.5;
        float cy = src_rect.y + src_rect.w * 0.5;

        float x = cx + (u - 0.5) * src_rect.z * sc;
        float y = cy + (v - 0.5) * src_rect.w * sc;
        world = float2(x, y);
        anim_alpha *= smoothstep(0.0, 0.45, progress);
    } else if (mode < 3.5) {
        // Mode 3: close, as a macOS window ordering out: it shrinks a little toward its own
        // centre while it fades, both easing out from the first frame (no hold, no pop).
        float e = 1.0 - (1.0 - progress) * (1.0 - progress);
        float sc = lerp(1.0, 0.93, e);
        float cx = src_rect.x + src_rect.z * 0.5;
        float cy = src_rect.y + src_rect.w * 0.5;

        float x = cx + (u - 0.5) * src_rect.z * sc;
        float y = cy + (v - 0.5) * src_rect.w * sc;
        world = float2(x, y);
        anim_alpha *= 1.0 - e;
    } else if (mode > 4.5) {
        // Mode 5: activate (and an app's window opening). Over the screen as it was, the window
        // grows from `dst_rect` (a little smaller, anchored near its bottom) to its own bounds
        // `src_rect`, easing out. It turns solid early, easing out by a third of the way: faded
        // over the whole animation it stayed see-through for half of it, its glass showing the
        // screen behind as if it had none yet.
        float e = 1.0 - pow(1.0 - progress, 3.4);
        float4 r = lerp(dst_rect, src_rect, e);
        world = r.xy + float2(u, v) * r.zw;
        float solid = 1.0 - saturate(progress / ACTIVATE_SOLID_AT);
        anim_alpha *= 1.0 - solid * solid;
    } else {
        // Mode 4: Critically-Damped Spring Maximize / Unmaximize.
        // All four edges move cohesively on the same spring curve (no initial snap, no vertical shear).
        float e = scale_spring(progress);
        float4 r = lerp(src_rect, dst_rect, e);
        world = r.xy + float2(u, v) * r.zw;
    }

    float2 rel = (world - viewport.xy) * extra.xy;

    MeshOut o;
    o.pos = float4(rel.x * 2.0 - 1.0, 1.0 - rel.y * 2.0, 0.0, 1.0);
    o.tex_uv = tex_uv;
    o.edge_uv = inp.uv;
    o.world = world;
    o.alpha = anim_alpha;
    o.lip_amount = lip_amount;
    return o;
}

float4 mesh_ps(MeshOut i) : SV_Target {
    float2 sample_uv = lerp(uv_bounds.xy, uv_bounds.zw, i.tex_uv);
    float4 c0 = tex_primary.Sample(samp_aniso, sample_uv);
    float4 color = c0;
    if (params1.y > 0.5) {
        float4 c1 = tex_secondary.Sample(samp_aniso, sample_uv);
        color = lerp(c0, c1, saturate(params1.x));
    }

    // Analytical boundary anti-aliasing (zero MSAA overhead): the share of this pixel inside the
    // mesh. A pixel whose centre sits half a pixel in from an edge is fully covered, so a window
    // drawn at its own size keeps a solid outer ring (a smoothstep there faded it to ~40%).
    float2 fw = max(fwidth(i.edge_uv), float2(1e-4, 1e-4));
    float2 edge = saturate(i.edge_uv / fw + 0.5) * saturate((1.0 - i.edge_uv) / fw + 0.5);
    float edge_aa = edge.x * edge.y;

    // Gentle optical melt right at the Dock icon lip (only once spout reaches entry_y).
    float lip_fade = 1.0;
    if (i.lip_amount > 0.01) {
        float entry_y = params0.w;
        float lip = 1.0 - smoothstep(entry_y - 6.0, entry_y + 1.0, i.world.y);
        lip_fade = lerp(1.0, lip, i.lip_amount);
    }

    float fade = saturate(i.alpha * edge_aa * lip_fade);
    // Premultiplied alpha scaling on all 4 channels prevents dark halos on rounded corners.
    return color * fade;
}
