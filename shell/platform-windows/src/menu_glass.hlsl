cbuffer MenuGlass : register(b0) {
    float4 body;       // center.xy, half-size.xy
    float4 stem;       // center.xy, half-size.xy
    float4 geometry;   // DPI scale, body radius, stem smoothing, dark theme
    float4 hover;      // center.xy, half-size.xy
    float4 lighting;   // key light.xy, hover radius, hover amount
    float4 tint;       // sRGB, tint strength
    float4 selection;  // sRGB blue, opacity
    float4 crop;       // desktop crop origin relative to popup, width and height
    float4 sampling;   // reciprocal texture size, rotation, has desktop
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
    if (!squircle) {
        float distance = length(q);
        normal = q / distance * sign_p;
        return distance - radius;
    }
    float2 q2 = q * q;
    float distance = sqrt(sqrt(dot(q2, q2)));
    float2 gradient = q * q2 / (distance * distance * distance);
    float slope = length(gradient);
    normal = gradient * sign_p / slope;
    return (distance - radius) / slope;
}

float menu_distance(float2 p, out float2 normal) {
    float d = rounded_distance(p - body.xy, body.zw, geometry.y, true, normal);
    if (geometry.z > 0.05) {
        float2 stem_normal;
        float stem_d = rounded_distance(p - stem.xy, stem.zw, stem.w, false, stem_normal);
        float h = saturate(0.5 + 0.5 * (stem_d - d) / geometry.z);
        float2 merged = lerp(stem_normal, normal, h);
        normal = merged * rsqrt(max(dot(merged, merged), 0.0001));
        d = lerp(stem_d, d, h) - geometry.z * h * (1.0 - h);
    }
    return d;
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
        if (highlight >= 0.98) {
            top.rgb = top.aaa;
        }
    }
    if (top.a >= 1.0) {
        return top;
    }

    float dpi = geometry.x;
    float2 normal;
    float d = menu_distance(p, normal);
    float coverage = saturate(0.5 - d);
    float shadow = saturate(1.0 - max(0.0, d - normal.y * 2.0 * dpi) / (21.0 * dpi));
    float4 glass = float4(0.0, 0.0, 0.0, 0.13 * shadow * shadow * shadow * (1.0 - coverage));
    if (coverage > 0.0) {
        float depth = max(-d, 0.0) / dpi;
        const float bevel = 20.0;
        const float prism_width = 3.3;
        float edge = saturate(1.0 - depth / bevel);

        float3 color = tint.rgb;
        float opacity = lerp(0.66, 0.67, geometry.w);
        if (sampling.w > 0.0) {
            opacity = 1.0;
            bool dark = geometry.w > 0.5;
            // Snell's law, reduced to the tangent of the difference between the two rays.
            float sin_i = min(edge * (1.18 - 0.18 * edge), 0.985);
            float sin_t = sin_i / 1.52;
            float cos_i = sqrt(1.0 - sin_i * sin_i);
            float cos_t = sqrt(1.0 - sin_t * sin_t);
            float bend = (sin_i * cos_t - cos_i * sin_t) / (cos_i * cos_t + sin_i * sin_t);
            float2 offset = -normal * bend * (32.0 * dpi);
            float2 center = p + offset;
            float blur = (dark ? lerp(2.15, 0.70, edge) : 2.75) * dpi;
            float3 middle = sample_desktop(center);
            float3 soft = sample_desktop(center + float2(blur, 0.72 * blur))
                + sample_desktop(center - float2(blur, 0.72 * blur));
            // Dispersion is confined to the outer curved lip.
            if (depth < prism_width) {
                float u = depth / prism_width;
                float2 split = offset * (0.20 * (1.0 - u * u));
                middle.r = sample_desktop(center + split).r;
                middle.b = sample_desktop(center - split).b;
            }
            float sharpness = dark ? lerp(0.56, 0.85, edge) : 0.85;
            float3 through = middle * sharpness + soft * ((1.0 - sharpness) * 0.5);
            float3 weights = float3(0.2126, 0.7152, 0.0722);
            through = saturate(lerp(dot(through, weights), through, dark ? 1.16 : 1.20));
            float3 linear_rgb = lerp(to_linear(through), to_linear(tint.rgb), tint.a * 0.65);
            if (dark) {
                // Compress incoming highlights evenly over the glass so every white label
                // keeps contrast while the wallpaper retains its hue and deep shadows.
                linear_rgb /= 1.0 + 5.15 * dot(linear_rgb, weights);
            } else {
                linear_rgb = lerp(linear_rgb, 1.0, 0.36);
            }
            color = to_srgb(saturate(linear_rgb));
        }

        float across = dot(normal, lighting.xy);
        float diagonal = abs(across);
        float corner = saturate(2.0 * abs(normal.x * normal.y));
        float rim = saturate(1.0 - depth / 1.65);
        float shine = 0.13 + diagonal * diagonal * diagonal * diagonal
            * (0.35 + 0.38 * corner) * (across >= 0.0 ? 1.0 : 0.88);
        color = lerp(color, 1.0, shine * rim);
        glass.rgb = color * (coverage * opacity);
        glass.a += coverage * opacity;
        float accent = highlight * selection.a * coverage;
        glass = float4(selection.rgb * accent, accent) + glass * (1.0 - accent);
    }
    return top + glass * (1.0 - top.a);
}
