cbuffer Place : register(b0) {
    float4 area;      // what is read: centre and half size, in the surface's pixels
    float4 crop;      // the desktop's crop there: top-left and size
    float4 sampling;  // 1 / the texture's size, quarter turns of the display
    float4 cells;     // columns, rows
};
Texture2D desktop : register(t0);
SamplerState bilinear : register(s0);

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

float4 behind(float4 position : SV_Position) : SV_Target {
    float2 cell = floor(position.xy);
    float3 sum = 0.0;
    float squares = 0.0;
    [unroll] for (int y = 0; y < 6; ++y) {
        [unroll] for (int x = 0; x < 6; ++x) {
            // No two in a row or a column: evenly spaced ones may fall between every line of a text.
            float2 tap = float2(x, y) + (float2(y, x) + 0.5) / 6.0;
            float2 at = (cell + tap / 6.0) / cells.xy;
            float3 color = sample_desktop(area.xy + (at * 2.0 - 1.0) * area.zw);
            float bright = dot(color, float3(0.2126, 0.7152, 0.0722));
            sum += color;
            squares += bright * bright;
        }
    }
    float3 mean = sum / 36.0;
    float middle = dot(mean, float3(0.2126, 0.7152, 0.0722));
    return float4(mean, sqrt(max(squares / 36.0 - middle * middle, 0.0)));
}
