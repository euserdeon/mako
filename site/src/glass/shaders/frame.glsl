#version 300 es
//SMOOTH
precision highp float;
precision highp sampler2D;
uniform sampler2D desktop;
out vec4 pixel;

float saturate(float x) { return clamp(x, 0.0, 1.0); }
vec3 saturate(vec3 x) { return clamp(x, 0.0, 1.0); }
// GLSL leaves `smoothstep` undefined when its edges fall; HLSL allows it.
float falling(float hi, float lo, float x) {
    float t = saturate((x - hi) / (lo - hi));
    return t * t * (3.0 - 2.0 * t);
}
#ifdef SMOOTH
// The recorder's: how far around it a sample looks, in pixels.
float spread = 0.0;
#endif
vec3 sample_desktop(vec2 p);

//GLASS

vec3 sample_desktop(vec2 p) {
#ifdef SMOOTH
    if (spread > 1.0) {
        // Four samples between the mip's pixels, so its squares do not show.
        float level = log2(spread);
        vec3 sum = vec3(0.0);
        for (int i = 0; i < 4; i++) {
            vec2 to = (vec2(i & 1, i >> 1) - 0.5) * spread;
            vec2 q = clamp(p + to - crop.xy, vec2(0.5), crop.zw - 0.5);
            sum += textureLod(desktop, q / crop.zw, level).rgb;
        }
        return sum * 0.25;
    }
#endif
    vec2 q = clamp(p - crop.xy, vec2(0.5), crop.zw - 0.5);
    return textureLod(desktop, q / crop.zw, 0.0).rgb;
}

void main() {
    vec2 at = view.xy + vec2(gl_FragCoord.x, view.z - gl_FragCoord.y);
#ifdef TEXT
    // A stroke is a few pixels wide, so each pixel is the mean of four.
    pixel = (glass_pixel(at + vec2(-0.125, -0.375)) + glass_pixel(at + vec2(0.375, -0.125))
        + glass_pixel(at + vec2(0.125, 0.375)) + glass_pixel(at + vec2(-0.375, 0.125))) * 0.25;
    pixel *= text_presence(at);
#else
    pixel = glass_pixel(at);
#endif
}
