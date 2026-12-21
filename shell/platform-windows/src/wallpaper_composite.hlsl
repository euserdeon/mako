cbuffer CompositeParams : register(b0) {
    uint4 params; // x = src_left, y = src_top, z = wp_max_x, w = wp_max_y
    int4 overlay_rect; // desktop texels x0, y0, x1, y1 the overlay's frame covers (empty: none)
    int4 overlay_origin; // xy = the desktop texel of the frame's texel (0, 0)
    int4 clear_rect; // desktop texels x0, y0, x1, y1 where no window is seen (empty: none)
};
Texture2D<float4> desktop_fg : register(t0);
Texture2D<float4> wallpaper_bg : register(t1);
Texture2D<float4> overlay_fg : register(t2);

float4 composite_vs(uint vertex : SV_VertexID) : SV_Position {
    float2 p = float2((vertex << 1) & 2, vertex & 2);
    return float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

float4 composite_ps(float4 pos : SV_Position) : SV_Target {
    int2 src = int2(params.xy) + int2(pos.xy);
    float4 fg = desktop_fg.Load(int3(src, 0));
    // A strip windows are kept out of has the wallpaper behind it, whatever reaches into it.
    if (all(src >= clear_rect.xy) && all(src < clear_rect.zw)) {
        fg = float4(0.0, 0.0, 0.0, 0.0);
    }
    int2 wp = clamp(src, int2(0, 0), int2(params.zw));
    float3 bg = wallpaper_bg.Load(int3(wp, 0)).rgb;
    float3 c = saturate(fg.rgb + bg * (1.0 - fg.a));
    // The window-animation overlay's frame (premultiplied), over everything.
    if (all(src >= overlay_rect.xy) && all(src < overlay_rect.zw)) {
        float4 ov = overlay_fg.Load(int3(src - overlay_origin.xy, 0));
        c = saturate(ov.rgb + c * (1.0 - ov.a));
    }
    return float4(c, 1.0);
}
