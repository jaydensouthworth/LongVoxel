// What the particle passes share (particles.rs): a draw's parameters, the
// record of where its particles land, and where particle i of it is.
// Requires frame.glsl.

struct ParticleDrawParams {
    vec4 boxOrigin; // xyz = the box's centre, in boxes (fraction only); w = wander phase
    vec4 boxSize;   // xyz = the box's size (m); w = range (m)
    vec4 boxCentre; // xyz = the box's centre from the camera (m); w = near (m)
    vec4 travel;    // y = fall so far, in sixths of the box's height (fraction only); xz = how far a line has slid at the box's centre height, in boxes (fraction only); w = streak time (s)
    vec4 velocity;  // xyz = m/s; w = width (m)
    vec4 zone;      // xyz = the zone's axis at its floor, from the camera (m); w = radius (m)
    vec4 color;
    vec4 misc;      // x = the zone's height (m), y = wander (m), z = least width (px), w = glow
    ivec4 cell;     // xz = which box the centre is in, y = first entry of its landings (-1: it does not land), w = its first particle's number
    vec4 splash;    // x = size (m), y = time (s), z = size on water (m), w = time on water (s)
    vec4 splashColor;
    vec4 pad;
};

layout(std430, set = 1, binding = 0) readonly buffer ParticleDraws { ParticleDrawParams draws[]; };

// Where each particle of a landing kind meets the world, on the line it
// falls along: x = the height (world metres, a float's bits), y = which
// copy of the line that was found for, and flags.
#ifdef LANDING_WRITE
layout(std430, set = 1, binding = 1) buffer Landings { uvec2 landings[]; };
#else
layout(std430, set = 1, binding = 1) readonly buffer Landings { uvec2 landings[]; };
#endif
const uint LAND_VALID = 1u << 31;
const uint LAND_WATER = 1u << 30;
const uint LAND_LINE = (1u << 28) - 1u;

// A particle's place is a point of a box of space that repeats through
// the world. It keeps to one line - the line a thing falling with the
// kind's velocity follows - and goes down it; the box wraps it round, top
// to bottom and side to side. Where the line is depends on the particle's
// number alone, so it can be found once where that line meets the world.
//
// Particle `n` (its number, the same every frame) of draw `d`: where it
// is, from the camera (m); `line`: which copy of its line it is on just
// now; `k`: its speed, in sixths of the kind's; `h`: bits of its own.
vec3 particleAt(ParticleDrawParams d, uint n, out uint line, out float k, out uint h) {
    uint h0 = pcgHash(n * 3u);
    uint h1 = pcgHash(h0 + 1u);
    uint h2 = pcgHash(h1 + 1u);
    h = pcgHash(h2 + 1u);
    vec3 u = vec3(float(h0), float(h1), float(h2)) * (1.0 / 4294967296.0);
    // (speeds in whole sixths: only then is the fraction of the distance
    // fallen the fraction of a multiple of what was passed in)
    k = 5.0 + float(h % 3u);
    vec3 size = d.boxSize.xyz;
    float y = (fract(u.y + k * d.travel.y - d.boxOrigin.y + 0.5) - 0.5) * size.y;
    // its line, at that height
    vec2 slope = d.velocity.xz / (abs(d.velocity.y) > 1e-4 ? d.velocity.y : 1.0);
    vec2 q = u.xz + d.travel.xz + slope * y / size.xz;
    vec2 r = fract(q - d.boxOrigin.xz + 0.5) - 0.5;
    ivec2 copy = d.cell.xz + ivec2(round(d.boxOrigin.xz + r - fract(q)));
    // (... of which zone's particles: a record may be left from another's)
    line = (uint(copy.x) & 0xFFFu) | ((uint(copy.y) & 0xFFFu) << 12) | ((uint(d.pad.x) & 15u) << 24);
    return vec3(r.x * size.x, y, r.y * size.z) + d.boxCentre.xyz;
}
