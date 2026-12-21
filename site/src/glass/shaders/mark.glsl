// The outline of Mako's face, for the Dock's glass: two eyes, each open or winking, in the logo's
// own proportions (the logo is 100 units wide). `geometry.x` is pixels per unit, `hover` is how
// far each eye was pulled (pixels), `geometry.y` and `material.w` how open each one is, and
// `pill.zw` their sizes.
const float SIZE = 8.4;
const float WINK_HALF_WIDTH = 2.9;
const vec2 WINK_END = vec2(0.9511, 0.3090); // sine and cosine of 72 degrees
const float MERGE = 4.0;

// A wink is an arc; closing that arc into a point while it thickens makes the round eye, so one
// melts into the other. `q` is in logo units from the eye's centre.
float eye_distance(vec2 q, float open, float size, out vec2 normal) {
    q /= size;
    q.y -= 3.4 * (1.0 - open);
    float radius = SIZE * max(1.0 - open, 0.0);
    float half_width = mix(WINK_HALF_WIDTH, SIZE, open);
    vec2 v = vec2(abs(q.x), -q.y);
    vec2 outward;
    float d;
    if (radius < 0.01 || WINK_END.y * v.x > WINK_END.x * v.y) {
        vec2 cap = v - WINK_END * radius;
        float reach = length(cap);
        d = reach - half_width;
        outward = cap / max(reach, 0.001);
    } else {
        float reach = length(v);
        d = abs(reach - radius) - half_width;
        outward = v / max(reach, 0.001) * (reach < radius ? -1.0 : 1.0);
    }
    normal = vec2(outward.x * (q.x < 0.0 ? -1.0 : 1.0), -outward.y);
    return d * size;
}

float mark_distance(vec2 p, out vec2 normal) {
    float unit = geometry.x;
    // Two winks are wider than two eyes: they make room, or their tips would merge at rest.
    float room = 1.9 * (1.0 - geometry.y) * (1.0 - material.w);
    vec2 other;
    float a = eye_distance((p - hover.xy) / unit + vec2(13.15 + room, 0.0), geometry.y, pill.z, normal);
    float b = eye_distance((p - hover.zw) / unit - vec2(10.85 + room, 0.0), material.w, pill.w, other);
    // Drops that come close run into each other, as the Dock's own drop does.
    float blend = saturate(0.5 + 0.5 * (b - a) / MERGE);
    vec2 blended = mix(other, normal, blend);
    normal = blended * inversesqrt(max(dot(blended, blended), 0.0001));
    return (mix(b, a, blend) - MERGE * blend * (1.0 - blend)) * unit;
}
