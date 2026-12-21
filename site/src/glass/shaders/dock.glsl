// The Dock's glass: a port of `dock_pixel` in shell/platform-windows/src/dock_glass.hlsl.
// Same maths, names and constants, in physical pixels. Left out because a web page has no use
// for them: the pointer baked into a desktop capture, screen rotation, Docks on the left or
// right edge, and the live luminance meter of the two "adaptive" glass styles.
uniform vec4 u[9];
#define pill u[0]       // center.xy, half-size.xy
#define geometry u[1]   // radius, smoothing, DPI scale, lens travel
#define optics u[2]     // refractive index, dispersion, blur spread, tint level
#define lighting u[3]   // direction.xy, specular strength, shadow opacity
#define tint u[4]       // neutral RGB, mix
#define crop u[5]       // backdrop's top-left and size
#define hover u[6]      // pointer in pill-normalized xy, spring amount, spring speed
#define material u[7]   // bevel width (DIPs), saturation multiplier, dark
#define view u[8]       // drawn region's top-left and height

float pill_distance(vec2 p, out vec2 normal) {
    float radius = min(geometry.x, min(pill.z, pill.w));
    vec2 q = abs(p) - pill.zw + radius;
    vec2 corner = max(q, 0.0);
    vec2 side = step(0.0, p) * 2.0 - 1.0;
    if (min(q.x, q.y) <= 0.0) {
        normal = (q.x >= q.y ? vec2(1.0, 0.0) : vec2(0.0, 1.0)) * side;
        return max(q.x, q.y) - radius;
    }
    float length2 = length(corner);
    float length3 = pow(dot(corner * corner, corner), 1.0 / 3.0);
    float corner_length = mix(length2, length3, geometry.y);
    normal = normalize(corner * mix(vec2(1.0), corner / max(length3, 0.001), geometry.y)) * side;
    float gradient = length(mix(corner / length2, corner * corner / (length3 * length3), geometry.y));
    return (corner_length - radius) / gradient;
}

float liquid_distance(vec2 p, out vec2 normal) {
    float base = pill_distance(p, normal);
    if (hover.z <= 0.001) {
        return base;
    }
    float scale = geometry.z;
    float radius = (12.0 + 4.0 * hover.w) * scale * hover.z;
    float smoothing = (7.0 + 4.0 * hover.w) * scale * hover.z;
    float hover_x = (hover.x * 2.0 - 1.0) * pill.z;
    if (abs(p.x - hover_x) > radius * 2.0 + smoothing + 14.0
        || abs(p.y + pill.w) > radius * 1.6 + smoothing + 14.0) {
        return base;
    }
    vec2 probe = vec2(hover_x, -pill.w);
    float depth_t = hover.y;
    vec2 outward;
    float edge = pill_distance(probe, outward);
    vec2 center = probe - outward * (edge + radius * mix(0.53, 0.78, depth_t));
    vec2 tangent = vec2(-outward.y, outward.x);
    vec2 local = p - center;
    vec2 stretch = vec2(1.10 + 0.42 * hover.w, 1.0 - 0.12 * hover.w);
    vec2 q = vec2(dot(local, tangent), dot(local, outward)) / stretch;
    float q_len = length(q);
    vec2 gradient = q / max(q_len, 0.001) / stretch;
    float grad_len = max(length(gradient), 0.58);
    float drop_distance = (q_len - radius) / grad_len;
    vec2 drop_normal = (gradient.x * tangent + gradient.y * outward) / grad_len;
    float blend = saturate(0.5 + 0.5 * (drop_distance - base) / smoothing);
    vec2 blended = mix(drop_normal, normal, blend);
    normal = blended * inversesqrt(max(dot(blended, blended), 0.0001));
    return mix(drop_distance, base, blend) - smoothing * blend * (1.0 - blend);
}

//MARK

vec4 glass_pixel(vec2 position) {
    vec2 normal;
#ifdef MARK
    float d = mark_distance(position - pill.xy, normal);
#else
    float d = liquid_distance(position - pill.xy, normal);
#endif
    float coverage = saturate(0.5 - d);
    float dpi = geometry.z;
    float shadow = saturate(1.0 - max(0.0, d / dpi - normal.y * 4.0) / 24.0);
    shadow = 0.34 * lighting.w * shadow * shadow * shadow * (1.0 - coverage);
    vec4 glass = vec4(0.0, 0.0, 0.0, shadow);
    if (coverage > 0.0) {
        float depth = max(-d, 0.0) / dpi;
        const float prism_width = 5.88;
        float edge = saturate(1.0 - depth / material.x);
        bool light = material.z <= 0.5;
        float level = optics.w;
        // tan(thetaI - thetaT) from Snell's law, without trig in the pixel shader.
        float sin_i = min(edge * (1.18 - 0.18 * edge), 0.985);
        float sin_t = sin_i / optics.x;
        float cos_i = sqrt(1.0 - sin_i * sin_i);
        float cos_t = sqrt(1.0 - sin_t * sin_t);
        float bend = (sin_i * cos_t - cos_i * sin_t) / (cos_i * cos_t + sin_i * sin_t);
        vec2 offset = -normal * bend * geometry.w;
        vec2 center = position + offset;
        vec2 blur = optics.z * mix(1.32, 0.83, edge) * vec2(1.0, 0.62);
        vec3 middle = sample_desktop(center);
        vec3 soft = sample_desktop(center + blur) + sample_desktop(center - blur);
        if (depth < prism_width) {
            float x = depth / prism_width;
            vec2 split = offset * (optics.y * (1.0 - x * x));
            middle.r = sample_desktop(center + split).r;
            middle.b = sample_desktop(center - split).b;
        }
        float sharpness = mix(0.59, 0.86, edge);
        vec3 refracted = middle * sharpness + soft * ((1.0 - sharpness) * 0.5);
        float luminance = dot(refracted, vec3(0.2126, 0.7152, 0.0722));
        refracted = saturate(mix(vec3(luminance), refracted, 1.19 * material.y));
        float tint_strength = level * mix(light ? 0.52 : 0.60, 1.0, level);
        vec3 base = mix(refracted, tint.rgb, light ? 0.42 * tint.a : tint_strength);
        if (light) {
            vec3 screen_tint = saturate(tint.rgb / 0.97);
            base = sqrt(mix(base * base, screen_tint * screen_tint, tint_strength));
        }
        float alignment = dot(normal, lighting.xy);
        float diagonal = alignment * alignment;
        float corner = saturate(2.0 * abs(normal.x * normal.y));
        float directional = diagonal * diagonal;
        directional *= (0.49 + 0.51 * corner) * (alignment >= 0.0 ? 1.0 : 0.88);
        float rim = saturate(1.0 - depth / 1.55);
        float specular = lighting.z * rim * (0.22 + 1.15 * directional);
        base = mix(base, vec3(1.0), saturate(specular));
        glass.rgb = base * coverage;
        glass.a += coverage;
    }
    return glass;
}
