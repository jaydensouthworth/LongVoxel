// The same water surface for the pass that sends a ray up
// off it (mirror.comp) and the pass that lights what that ray found
// (shade.comp) - the same surface for both. After frame.glsl (pcgHash).

// Gradient of smooth value noise on the unit lattice. `whole`: what the
// whole cells of the tree's corner come to in the lattice's hash, as for
// svo.glsl's valueNoise2 (corner.rs, `lattice`).
vec2 noiseGrad(vec2 p, uint whole) {
    vec2 i = floor(p);
    vec2 f = p - i;
    vec2 u = f * f * (3.0 - 2.0 * f);
    vec2 du = 6.0 * f * (1.0 - f);
    ivec2 ii = ivec2(i);
    const float k = 1.0 / 4294967295.0;
    uint h = uint(ii.x) * 374761393u + uint(ii.y) * 668265263u + whole;
    float a = float(pcgHash(h)) * k;
    float b = float(pcgHash(h + 374761393u)) * k;
    float c = float(pcgHash(h + 668265263u)) * k;
    float d = float(pcgHash(h + 374761393u + 668265263u)) * k;
    return vec2(du.x * mix(b - a, d - c, u.y), du.y * mix(c - a, d - b, u.x));
}

// The slope of a still lake's surface at a point (metres, from the
// detailed tree's corner): a few scales of fixed ripples, enough to
// break the mirror into glitter. Nothing moves - the image is built up
// over frames, and what changes every frame cannot be. `grain` is how
// much of the surface a pixel covers there (metres): ripples finer than
// that average out, and are faded away rather than left to beat against
// the pixel grid.
// (Fixed in the world: each of the three lattices is handed how far
// along it the corner is - `ripple[i].xy`, with the offset each lattice
// had of its own, 37.1 and 11.9 times i, in it; `rippleK[i]` for its
// hashes. The place itself is an f32 from the corner, a few millimetres
// coarse in a lattice of 19 cm, and is rounded on another grid when the
// window has moved: the finest ripples are where they were to that.)
vec2 rippleSlope(vec2 p, float grain) {
    const float LEN[3] = float[3](1.7, 0.52, 0.19); // metres across
    const float AMP[3] = float[3](0.022, 0.017, 0.012);
    vec2 g = vec2(0.0);
    for (int i = 0; i < 3; i++) {
        float keep = clamp(LEN[i] / (3.0 * grain) - 0.5, 0.0, 1.0);
        if (keep > 0.0) {
            vec2 q = p / LEN[i] + pc.ripple[i].xy;
            g += noiseGrad(q, pc.rippleK[i]) * (AMP[i] * keep);
        }
    }
    return g;
}

// Three trains of long-crested ripples, travelling at different speeds.
// The origin in each lattice includes the movement up to this frame
// (corner::water_lattices). Attenuate by the projected footprint before
// reflecting anything. Directions on both sides of a mirror ray must
// agree, including when it crosses a window boundary.
vec2 movingSlope(vec2 p, float grain) {
    const float LEN[3] = float[3](4.25, 1.125, 0.3125);
    const float AMP[3] = float[3](0.068, 0.047, 0.029);
    vec2 a = pc.wind.xy;
    vec2 b = vec2(-a.y, a.x) * 0.625;
    vec2 at = vec2(dot(a, p), dot(b, p));
    vec2 g = vec2(0.0);
    for (int i = 0; i < 3; ++i) {
        float w = clamp(LEN[i] / (3.0 * grain) - 0.5, 0.0, 1.0);
        if (w > 0.0) {
            vec2 uv = at * (1.0 / LEN[i]) + pc.ripple[i].zw;
            g += noiseGrad(uv, pc.chopK[i]) * (AMP[i] * w);
        }
    }
    return a * g.x + b * g.y;
}

// The surface's normal at `p` (metres, from the corner), `dist` metres from an eye
// that looks along `dir`: the ripples a pixel there can show.
vec3 waterNormal(vec3 p, vec3 dir, float dist, uint materialFlags) {
    // a pixel's reach across the surface, long at a flat look
    float grain = dist * (2.0 * pc.params.x / pc.params.w) / max(-dir.y, 0.02);
    float waves = float(materialFlags >> 24) * (1.0 / 255.0);
    float breeze = clamp(pc.wind.z * 2.4, 0.0, 1.0);
    vec2 g = rippleSlope(p.xz, grain);
    if (waves * breeze > 0.0) {
        g += movingSlope(p.xz, grain) * (waves * sqrt(breeze));
    }
    return normalize(vec3(-g.x, 1.0, -g.y));
}
