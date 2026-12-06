// Mako2 GPU Window Animation Shaders v2 (Direct3D 11 SM 4.0)
// Supports:
//   mode 0.0: Authentic 2-Stage Apple Genie Minimize (window -> Dock icon)
//   mode 1.0: Authentic 2-Stage Apple Genie Restore  (Dock icon -> window)
//   mode 2.0: Apple Top-to-Bottom Proportional Scale Open
//   mode 3.0: Apple Top-to-Bottom Proportional Scale Close
//   mode 4.0: Apple Top-to-Bottom Scale Maximize / Unmaximize (live cross-morph)

static const float PI = 3.14159265359;

cbuffer AnimParams : register(b0) {
    float4 viewport;      // x = overlay_x, y = overlay_y, z = overlay_w, w = overlay_h
    float4 src_rect;      // x, y, w, h in physical screen px
    float4 dst_rect;      // x, y, w, h in physical screen px
    float4 uv_bounds;     // u_min, v_min, u_max, v_max (half-texel clamped)
    float4 params0;       // x = progress [0..1], y = mode, z = master_alpha, w = entry_y
    float4 params1;       // x = crossfade_mix, y = has_second_tex, z = reserved, w = reserved
    float4 backdrop_rect; // x, y, w, h of backdrop patch in physical screen px
    float4 extra;         // x = inv_overlay_w, y = inv_overlay_h, z = reserved, w = reserved
};

Texture2D tex_primary    : register(t0);
Texture2D tex_secondary  : register(t1);
Texture2D tex_backdrop   : register(t2);
SamplerState samp_aniso  : register(s0);

struct BackdropOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

// Pass 1: 4-vertex triangle strip covering `backdrop_rect` (used only for Open / Maximize).
BackdropOut backdrop_vs(uint vid : SV_VertexID) {
    float2 corner = float2((vid & 1u) ? 1.0 : 0.0, (vid & 2u) ? 1.0 : 0.0);
    float2 world = backdrop_rect.xy + corner * backdrop_rect.zw;
    float2 rel = (world - viewport.xy) * extra.xy;

    BackdropOut o;
    o.pos = float4(rel.x * 2.0 - 1.0, 1.0 - rel.y * 2.0, 0.0, 1.0);
    o.uv = saturate(rel);
    return o;
}

float4 backdrop_ps(BackdropOut i) : SV_Target {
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
        // Authentic 2-Stage Apple macOS Genie ("Magic Lamp"):
        //   Stage 1 (p: 0.00 -> 0.42): Top stays pinned & full width; bottom pours down to `entry_y`
        //                              forming a lush cosine S-curve funnel with vertical tangents.
        //   Stage 2 (p: 0.24 -> 1.00): Top glides through the stationary S-curve neck while content
        //                              streams into the Dock icon at 1:1 vertical scale (no squashing!).
        float p;
        if (mode < 0.5) {
            // Minimize: smooth launch, graceful acceleration into the Dock.
            p = progress;
        } else {
            // Restore: energetic emerge from Dock icon, velvety Apple deceleration to rest.
            p = 1.0 - (1.0 - pow(1.0 - progress, 2.5));
        }

        float src_left = src_rect.x;
        float src_top = src_rect.y;
        float src_w = max(src_rect.z, 1.0);
        float src_h = max(src_rect.w, 1.0);
        float src_right = src_left + src_w;
        float src_bot = src_top + src_h;

        float dst_left = dst_rect.x;
        float dst_right = dst_rect.x + max(dst_rect.z, 1.0);

        // Stage 1: Pour spout (0.00 -> 0.42).
        float t_bend = smootherstep(p / 0.42);
        // Stage 2: Slide through stationary funnel (0.24 -> 1.00).
        float u_slide = saturate((p - 0.24) / 0.76);
        float t_slide = u_slide * u_slide * (2.3 - 1.3 * u_slide);

        float y_top = lerp(src_top, entry_y, t_slide);
        float y_bot = lerp(src_bot, entry_y, t_bend);
        float raw_span = entry_y - src_top;
        // Never invert y_top past y_bot near p = 1.0 (supports secondary monitors below Dock too).
        if (raw_span >= 0.0) {
            y_top = min(y_top, y_bot);
        } else {
            y_bot = max(y_bot, y_top);
        }

        float y = lerp(y_top, y_bot, v);

        // Stream bottom of the window INTO the Dock icon at 1:1 natural scale instead of squashing.
        float vis_h = abs(y_bot - y_top);
        float vis_frac = saturate(vis_h / src_h);
        tex_uv = float2(u, v * vis_frac);

        // Stationary S-curve horizontal profile with zero-slope tangents at `src_top` and `entry_y`.
        float s = (abs(raw_span) > 4.0) ? saturate((y - src_top) / raw_span) : v;
        float bell = pow(0.5 - 0.5 * cos(PI * s), 1.10);

        float left_x = lerp(src_left, dst_left, bell * t_bend);
        float right_x = lerp(src_right, dst_right, bell * t_bend);
        float x = lerp(left_x, right_x, u);

        world = float2(x, y);
        anim_alpha *= (1.0 - smoothstep(0.86, 1.0, p));
        lip_amount = t_bend;
    } else if (mode < 2.5) {
        // Mode 2: Top-to-Bottom Proportional Scale Open (pivot at top-center, zero aspect distortion).
        float e = 1.0 - pow(1.0 - progress, 3.2);
        float sc = lerp(0.90, 1.0, e);
        float y_off = (1.0 - e) * (-8.0);
        float cx = src_rect.x + src_rect.z * 0.5;
        float top_y = src_rect.y + y_off;

        float x = cx + (u - 0.5) * src_rect.z * sc;
        float y = top_y + v * src_rect.w * sc;
        world = float2(x, y);
        anim_alpha *= smoothstep(0.0, 0.35, progress);
    } else if (mode < 3.5) {
        // Mode 3: Top-to-Bottom Proportional Scale Close (pivot at top-center).
        float e = pow(progress, 2.2);
        float sc = lerp(1.0, 0.90, e);
        float y_off = e * (-6.0);
        float cx = src_rect.x + src_rect.z * 0.5;
        float top_y = src_rect.y + y_off;

        float x = cx + (u - 0.5) * src_rect.z * sc;
        float y = top_y + v * src_rect.w * sc;
        world = float2(x, y);
        anim_alpha *= (1.0 - smoothstep(0.15, 1.0, progress));
    } else {
        // Mode 4: Top-to-Bottom Scale Maximize / Unmaximize.
        // Top, left and right follow Apple quartic ease-out; bottom unfolds slightly behind.
        float e = 1.0 - pow(1.0 - progress, 3.6);
        float e_bot = pow(e, 1.12);

        float cur_left = lerp(src_rect.x, dst_rect.x, e);
        float cur_top = lerp(src_rect.y, dst_rect.y, e);
        float cur_right = lerp(src_rect.x + src_rect.z, dst_rect.x + dst_rect.z, e);
        float cur_bottom = lerp(src_rect.y + src_rect.w, dst_rect.y + dst_rect.w, e_bot);

        world = float2(lerp(cur_left, cur_right, u), lerp(cur_top, cur_bottom, v));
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

    // Analytical boundary anti-aliasing (zero MSAA overhead).
    float2 fw = max(fwidth(i.edge_uv), float2(1e-4, 1e-4));
    float2 edge = smoothstep(0.0, fw * 1.15, i.edge_uv) * smoothstep(0.0, fw * 1.15, 1.0 - i.edge_uv);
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
