cbuffer BlurPass : register(b0) {
    float4 texel;  // 1 / the source's size, the step from one tap to the next
    float4 limits; // the last place with anything to read, the deviation in texels, 1: shrinking
};
Texture2D source : register(t0);
SamplerState bilinear : register(s0);

float3 at(float2 uv) {
    return source.SampleLevel(bilinear, clamp(uv, 0.5 * texel.xy, limits.xy), 0.0).rgb;
}

float4 blur(float4 position : SV_Position) : SV_Target {
    if (limits.w > 0.5) {
        // Four texels across and down in each: every one of them counts, so nothing flickers.
        float2 uv = position.xy * 4.0 * texel.xy;
        float2 d = texel.xy;
        return float4((at(uv - d) + at(uv + d) + at(uv + float2(d.x, -d.y))
            + at(uv + float2(-d.x, d.y))) * 0.25, 1.0);
    }
    float2 uv = position.xy * texel.xy;
    float spread = limits.z;
    float3 sum = at(uv);
    float weights = 1.0;
    int taps = (int)ceil(spread * 1.3);
    [loop] for (int i = 0; i < 24; ++i) {
        if (i >= taps) {
            break;
        }
        // Two texels with each tap, read between them as their weights ask.
        float near = i * 2.0 + 1.0;
        float a = exp(-0.5 * near * near / (spread * spread));
        float b = exp(-0.5 * (near + 1.0) * (near + 1.0) / (spread * spread));
        float2 off = texel.zw * (near + b / (a + b));
        sum += (at(uv + off) + at(uv - off)) * (a + b);
        weights += 2.0 * (a + b);
    }
    return float4(sum / weights, 1.0);
}
