// The outline of a line of text, for the Dock's glass. `geometry.x` is half a stroke's width in
// pixels, `geometry.y` the seconds since the words began to form, `hover.x` pixels per unit of
// the field. The words surface from left to right on a swell that passes under them and dies.
#define TEXT
uniform sampler2D letters;

float forming(vec2 p) {
    return max(geometry.y - (p.x / (pill.z * 2.0) + 0.5) * 0.4, 0.0);
}

float text_presence(vec2 p) {
    return smoothstep(0.0, 0.4, forming(p - pill.xy));
}

float mark_distance(vec2 p, out vec2 normal) {
    float time = forming(p);
    p.y -= geometry.x * 1.5 * exp(-5.0 * time) * cos(8.0 * time);
    vec4 field = textureLod(letters, clamp(p / (pill.zw * 2.0) + 0.5, 0.0, 1.0), 0.0);
    // Where a stroke's two sides meet there is no way out: the glass is flat.
    normal = field.yz / max(length(field.yz), 0.6);
    return field.x * hover.x;
}
