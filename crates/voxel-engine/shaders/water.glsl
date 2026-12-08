// A still lake's surface: its ripples, for the pass that sends a ray up
// off it (mirror.comp) and the pass that lights what that ray found
// (shade.comp) - the same surface for both. After frame.glsl (pcgHash).

// Gradient of smooth value noise on the unit lattice.
vec2 noiseGrad(vec2 p) {
    vec2 i = floor(p);
    vec2 f = p - i;
    vec2 u = f * f * (3.0 - 2.0 * f);
    vec2 du = 6.0 * f * (1.0 - f);
    ivec2 ii = ivec2(i);
    const float k = 1.0 / 4294967295.0;
    float a = float(pcgHash(uint(ii.x) * 374761393u + uint(ii.y) * 668265263u)) * k;
    float b = float(pcgHash(uint(ii.x + 1) * 374761393u + uint(ii.y) * 668265263u)) * k;
    float c = float(pcgHash(uint(ii.x) * 374761393u + uint(ii.y + 1) * 668265263u)) * k;
    float d = float(pcgHash(uint(ii.x + 1) * 374761393u + uint(ii.y + 1) * 668265263u)) * k;
    return vec2(du.x * mix(b - a, d - c, u.y), du.y * mix(c - a, d - b, u.x));
}

// The slope of a still lake's surface at a point (metres): a few scales
// of fixed ripples, enough to break the mirror into glitter. Nothing
// moves - the image is built up over frames, and what changes every
// frame cannot be. `grain` is how much of the surface a pixel covers
// there (metres): ripples finer than that average out, and are faded
// away rather than left to beat against the pixel grid.
vec2 rippleSlope(vec2 p, float grain) {
    const float LEN[3] = float[3](1.7, 0.52, 0.19); // metres across
    const float AMP[3] = float[3](0.022, 0.017, 0.012);
    vec2 g = vec2(0.0);
    for (int i = 0; i < 3; i++) {
        float keep = clamp(LEN[i] / (3.0 * grain) - 0.5, 0.0, 1.0);
        if (keep > 0.0) {
            vec2 q = p / LEN[i] + vec2(37.1, 11.9) * float(i);
            g += noiseGrad(q) * (AMP[i] * keep);
        }
    }
    return g;
}

// The surface's normal at `p` (world metres), `dist` metres from an eye
// that looks along `dir`: the ripples a pixel there can show.
vec3 waterNormal(vec3 p, vec3 dir, float dist) {
    // a pixel's reach across the surface, long at a flat look
    float grain = dist * (2.0 * pc.params.x / pc.params.w) / max(-dir.y, 0.02);
    vec2 g = rippleSlope(p.xz, grain);
    return normalize(vec3(-g.x, 1.0, -g.y));
}
