// Dock glass. Pixel positions and optical parameters are in physical pixels.
// The squared meniscus slope follows the optical model in Liquid Glass Studio.
cbuffer Glass : register(b0) {
    float4 pill;       // center.xy, half-size.xy in the Dock canvas
    float4 geometry;   // radius, smoothing, thickness, backdrop gap
    float4 optics;     // refractive index, dispersion, blur spread, dark edge
    float4 lighting;   // direction.xy, specular strength, shadow opacity
    float4 tint;       // neutral RGB, mix
    float4 crop;       // top-left in the Dock canvas, captured width and height
    float4 sampling;   // inverse texture size.xy, quarter-turns, available
};

Texture2D<float4> desktop : register(t0);
Texture2D<float4> foreground : register(t1);
SamplerState bilinear : register(s0);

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
        normal = (q.x >= q.y ? float2(1.0, 0.0) : float2(0.0, 1.0))
            * (step(0.0, p) * 2.0 - 1.0);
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

float2 desktop_uv(float2 p) {
    float2 q = clamp(p - crop.xy, 0.5, crop.zw - 0.5);
    if (sampling.z == 1.0) {
        q = float2(q.y, crop.z - q.x);
    } else if (sampling.z == 2.0) {
        q = crop.zw - q;
    } else if (sampling.z == 3.0) {
        q = float2(crop.w - q.y, q.x);
    }
    return q * sampling.xy;
}

float3 sample_desktop(float2 p) {
    return desktop.SampleLevel(bilinear, desktop_uv(p), 0.0).rgb;
}

float4 dock_pixel(float4 position : SV_Position) : SV_Target {
    float4 top = foreground.Load(int3(int2(position.xy), 0));
    if (top.a >= 1.0) {
        return top;
    }
    float2 normal;
    float d = pill_distance(position.xy - pill.xy, normal);
    float coverage = saturate(0.5 - d);
    float shadow = lighting.w * saturate(1.0 - max(0.0, d - normal.y * 3.0) / 13.0);
    shadow *= shadow * (1.0 - coverage);
    float4 glass = float4(0.0, 0.0, 0.0, shadow);
    if (coverage > 0.0) {
        float depth = max(-d, 0.0);
        float edge = saturate(1.0 - depth / geometry.z);
        float3 base = tint.rgb;
        float opacity = 0.30;
        if (sampling.w > 0.0) {
            opacity = 1.0;
            // tan(thetaI - thetaT) from Snell's law, without trig in the pixel shader.
            float sin_i = min(edge * edge, 0.985);
            float sin_t = sin_i / optics.x;
            float cos_i = sqrt(1.0 - sin_i * sin_i);
            float cos_t = sqrt(1.0 - sin_t * sin_t);
            float bend = (sin_i * cos_t - cos_i * sin_t) / (cos_i * cos_t + sin_i * sin_t);
            float2 offset = -normal * bend * (geometry.w + geometry.z * 0.45);
            float2 center = position.xy + offset;
            float2 blur = optics.z * float2(1.0, 0.55);
            float3 middle = sample_desktop(center);
            float3 soft = sample_desktop(center + blur) + sample_desktop(center - blur);
            if (edge > 0.02) {
                float2 split = offset * optics.y;
                middle.r = sample_desktop(center + split).r;
                middle.b = sample_desktop(center - split).b;
            }
            base = lerp(middle * 0.56 + soft * 0.22, tint.rgb, tint.a);
        }
        float alignment = dot(normal, lighting.xy);
        float facing = max(alignment, 0.0);
        float opposite = max(-alignment, 0.0);
        float directional = facing * facing + 0.23 * opposite * opposite;
        float rim = saturate(1.0 - depth / 2.4);
        float sheen = edge * edge * (0.26 + 0.74 * directional);
        float specular = lighting.z * (rim * (0.18 + 0.82 * directional) + sheen * 0.28);
        float inner = saturate(1.0 - abs(depth - geometry.z * 0.58) / (geometry.z * 0.42));
        base *= 1.0 - optics.w * inner * (0.35 + 0.65 * (1.0 - facing));
        base = lerp(base, 1.0, saturate(specular));
        glass.rgb = base * (coverage * opacity);
        glass.a += coverage * opacity;
    }
    return top + glass * (1.0 - top.a);
}
