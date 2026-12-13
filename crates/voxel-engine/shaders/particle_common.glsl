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

// ---- Simulated particles (effects.rs: ParticleEffect) ----
// Kept in a ring: new ones are written after the last, the oldest are
// overwritten if there is no room, and the frame works on the stretch of
// the ring that can still hold a live one.

struct Particle {
    vec4 posAge;  // xyz = where it is, from the particles' origin (m); w = its age (s)
    vec4 velLife; // xyz = velocity (m/s); w = how long it lives (s; 0: it is dead)
    vec4 misc;    // x = which effect, y = a number of its own (22 bits), z = 1: at rest, 2: afloat, w = its size against the effect's
    vec4 aux;     // x = the share of the sun that reaches it, y = how deep the water it began on is (m), z = how long yet before it can meet the world (s)
};

struct EffectParams {
    vec4 shape;     // xyz = half-sizes, or x = radius; w = 0 point, 1 ball, 2 box, 3 disc
    vec4 dir;       // xyz = the way it sets out; w = spread (0..1)
    vec4 speedLife; // xy = speed between (m/s); zw = life between (s)
    vec4 forces;    // x = gravity (m/s2, down), y = drag (1/s), z = share of the wind, w = wandering (m/s2)
    vec4 size;      // x = at first, y = at last (m); z = streak (s); w = glow
    vec4 color0;    // at first,
    vec4 color1;    // at keys.x of its life,
    vec4 color2;    // at last
    vec4 flags;     // x = on meeting the world: 0 nothing, 1 dies, 2 sticks, 3 bounces; y = share of speed kept; z = begins: 0 where emitted, 1 on what is below, 2 on foliage, 3 on water, 4 on shallows; w = 1: lies flat
    vec4 more;      // x = how much it is lit by the scene (0: it shines), y = 1: floats on water, z = how far down it looks for its surface (m), w = how near the eye it meets the world (m)
    vec4 keys;      // x = when in its life it is color1, y = 1: drawn as a spreading ring, z = how deep shallows are (m), w = how much of it is lost out of the sun
    vec4 extra;     // x = begins only where a gust is at least this, y = swash: metres of depth to a wave (0: none), z = waves a second, w = tumbling (turns a second)
    vec4 subs;      // what it leaves where it strikes: x = which effect (-1: nothing), y = how many; where it ends: z, w
    vec4 view;      // x = it fades away within this distance of the eye (m; 0: no), y = lying flat, the share of its voxels that show, z = how long after it begins before it can meet the world (s), w = how long it lasts at most once at rest on something solid (s; 0: its life out)
    vec4 meet;      // x = 1: it goes through foliage; y = a square facing the eye shows only against what stands within this far behind it (m; 0: against anything), z = soften a camera-facing particle
};

struct SimEntry {
    vec4 posScale; // xyz = the emitter, from the origin (m); w = its scale
    uvec4 ids;     // x = which effect, y = a seed
};

struct SimFrame {
    vec4 shiftDt;  // xyz = how far the origin has moved (to add to every place); w = the frame's time step (s)
    vec4 camTime;  // xyz = the camera, from the origin (m); w = time (s)
    vec4 origin;   // xyz = the origin (bits: voxels of the world, whole, in 32 bits - simOrigin has it in metres); w = the wind's speed (m/s)
    uvec4 window;  // x = how many of the ring's newest particles may be alive, y = how many are to begin, z = the ring's size less one, w = the frame's number
    SimEntry entries[64];
    uint spawn[8192]; // for each particle to begin: which entry
};

// The most particles that particles themselves may leave in a frame.
const uint SUB_CAP = 1024u;

layout(std430, set = 1, binding = 2) readonly buffer EffectTable { EffectParams effectTable[]; };
layout(std430, set = 1, binding = 3) readonly buffer SimFrames { SimFrame simFrames[2]; };

// The particles' origin, in metres from the detailed tree's corner: where
// the tree is walked for them, and where the wind is asked. It is the
// world's own place - the camera's, to the nearest 256 m - and is handed
// over as that, in whole voxels: what it is from the tree's corner is
// worked out here, from the corner the frame is drawn with, which the
// particles' frame was made without knowing. (A whole number of voxels
// less a whole number of them, both in 32 bits: the difference is within
// the window, and exact however far out both are. With the corner at the
// world's origin it is the number that was handed over as metres.)
vec3 simOrigin(uint which) {
    return vec3(floatBitsToInt(simFrames[which].origin.xyz) - pc.corner[0].xyz) * VOXEL_M;
}
// The ring, and how far it has been filled: `simHead` particles have
// begun in all (each took the next place, round and round); `simSnap` is
// that number as the frame's work on the ring began; `simSubs` counts
// what particles have left this frame; `simReport` is for the CPU.
#ifdef PARTICLES_WRITE
layout(std430, set = 1, binding = 4) buffer ParticlePool { Particle pool[]; };
layout(std430, set = 1, binding = 5) buffer SimState {
    uint simHead;
    uint simSnap;
    uint simSubs;
    uint simPad;
    uint simReport[2];
};
#else
layout(std430, set = 1, binding = 4) readonly buffer ParticlePool { Particle pool[]; };
layout(std430, set = 1, binding = 5) readonly buffer SimState {
    uint simHead;
    uint simSnap;
    uint simSubs;
    uint simPad;
    uint simReport[2];
};
#endif
