// World-space lighting cache.
//
// Sun visibility and sky visibility are stored per lighting texel - one
// voxel face up close, a pixel-sized cell far away - in an open-addressed
// hash table that lives across frames. A texel is traced a few times when
// it first becomes visible and then simply read: lighting cost follows what
// newly comes into view, not the pixel count, and what the eye rests on is
// converged and noise-free.
//
// Keys: 4-slot buckets of 32-bit fingerprints (0 = empty).
// Values: x = sun visibility (lo 16) | sky visibility (hi 16), both UNORM16
//         y = sample count (lo 8) | last-used stamp (next 16) | seeded (bit 24).
//
// A bucket is 64 bytes: its four keys, then its four values (and a
// fourth word per slot for local irradiance). Looking a texel up reads its bucket's keys and then
// its value - both in the one cache line. (As two tables, keys in one and
// values in the other, every hit of every ray missed the cache twice:
// a fifth of the trace pass at rest.)

#ifdef LC_READONLY
layout(std430, binding = 40) readonly buffer EmissionCache { uint lcEmission[]; };
layout(std430, binding = 10) readonly buffer LightCache { uint lc[]; };
#else
layout(std430, binding = 40) buffer EmissionCache { uint lcEmission[]; };
layout(std430, binding = 10) buffer LightCache { uint lc[]; };
#endif
// a slot's key, and the two words of its value
#define LC_KEY(slot) lc[((slot) >> 2) * 16u + ((slot) & 3u)]
#define LC_X(slot) lc[((slot) >> 2) * 16u + 4u + ((slot) & 3u) * 2u]
#define LC_Y(slot) lc[((slot) >> 2) * 16u + 5u + ((slot) & 3u) * 2u]
#define LC_LOCAL(slot) lc[((slot) >> 2) * 16u + 12u + ((slot) & 3u)]
uvec2 lcValue(uint slot) {
    return uvec2(LC_X(slot), LC_Y(slot));
}

const uint LC_SLOTS_LOG2 = 24u;
const uint LC_BUCKET_MASK = (1u << (LC_SLOTS_LOG2 - 2u)) - 1u;
const uint LC_NONE = 0xFFFFFFFFu;
// value was copied from the coarser texel this surface used a moment ago
const uint LC_SEEDED = 1u << 24;
// stamps advance every 8 frames; entries unused this long may be evicted
const uint LC_STALE = 96u;

// The stamp an entry used now would carry. Each slot's turns over on a
// frame of its own out of the eight: all at once, the first frame of
// every eight rewrote every entry on screen and cost a sixth of a
// millisecond more than the rest.
uint lcStamp(uint slot) {
    return ((uint(pc.light.x) + (slot & 7u)) >> 3) & 0xFFFFu;
}

// The normal of the voxel face the primary or reflected ray entered.
// Keep it separately from a smoothed normal so that a shadow ray starts
// on the empty side of a thin wall even in a coarse lighting texel.
uint lcFace(vec3 n) {
    uint axis = n.x != 0.0 ? 0u : (n.y != 0.0 ? 2u : 4u);
    return axis + uint(n.x + n.y + n.z > 0.0);
}
vec3 lcFaceNormal(uint face) {
    vec3 n = vec3(0);
    n[face >> 1u] = (face & 1u) == 0u ? -1.0 : 1.0;
    return n;
}

void lcHash(ivec3 q, uint tag, out uint bucket, out uint fp) {
    uint h = pcgHash(uint(q.x) + pcgHash(uint(q.y) + pcgHash(uint(q.z) + pcgHash(tag ^ (pc.localLights.y * 0x9E3779B9u)))));
    bucket = h & LC_BUCKET_MASK;
    fp = max(pcgHash(h ^ 0x9E3779B9u), 1u);
}

uint lcAge(uint y, uint slot) {
    return (lcStamp(slot) - ((y >> 8) & 0xFFFFu)) & 0xFFFFu;
}

#ifndef LC_READONLY
void lcSeedLocal(uint slot, uint parent) {
    if (usesLocalIrradiance()) LC_LOCAL(slot) = LC_LOCAL(parent);
    if (pc.localLights.z != 0u && pc.localLights.x != 0u) lcEmission[slot] = lcEmission[parent];
}

// Look a texel up without creating it.
uint lcFind(ivec3 q, uint tag) {
    uint bucket, fp;
    lcHash(q, tag, bucket, fp);
    uint base = bucket * 4u;
    for (uint i = 0u; i < 4u; i++) {
        if (LC_KEY(base + i) == fp) return base + i;
    }
    return LC_NONE;
}

// Find the texel's slot, claiming one if it has none (`claimed` reports
// that this call created it). Returns LC_NONE only when the bucket is
// full of live entries.
uint lcFindOrInsert(ivec3 q, uint tag, out bool claimed) {
    claimed = false;
    uint bucket, fp;
    lcHash(q, tag, bucket, fp);
    uint base = bucket * 4u;
    for (uint i = 0u; i < 4u; i++) {
        if (LC_KEY(base + i) == fp) return base + i;
    }
    for (uint i = 0u; i < 4u; i++) {
        uint k = LC_KEY(base + i);
        if (k != 0u && lcAge(LC_Y(base + i), base + i) < LC_STALE) continue;
        uint prev = atomicCompSwap(LC_KEY(base + i), k, fp);
        if (prev == k) {
            LC_X(base + i) = 0u;
            if (usesLocalIrradiance()) LC_LOCAL(base + i) = 0u;
            if (pc.localLights.z != 0u && pc.localLights.x != 0u) lcEmission[base + i] = 0u;
            LC_Y(base + i) = lcStamp(base + i) << 8;
            claimed = true;
            return base + i;
        }
        if (prev == fp) return base + i; // another pixel of this texel won
    }
    return LC_NONE;
}

void lcTouch(uint slot) {
    uint y = LC_Y(slot);
    uint stamp = lcStamp(slot);
    if (((y >> 8) & 0xFFFFu) != stamp) {
        LC_Y(slot) = (y & 0xFF0000FFu) | (stamp << 8);
    }
}
#endif

// How many samples a coarse texel - a pixel-sized cell of what is far
// off - is given before it is left alone (a near one, a voxel's face,
// gets pc.light.z of them).
//
// While the camera travels, an eighth as many, three at the least: far
// texels come into view all the time then, and are gone again. But three
// samples of a sky half hidden by trees say 0, 1/3, 2/3 or 1, and that is
// what a far forest's light was made of: at rest, 5.9% of the image's
// pixels more than 8/255 from what many samples give them - noise in the
// far trees, new noise at every change of detail. So once the camera
// stands or walks (less than half a voxel a frame: 9 m/s at 300 frames
// a second), far texels go on to as many samples as near ones: 0.25% of
// pixels off, a second or so after stopping, and nothing more to pay
// once they have them. (Twelve for every far texel all the time: 1.3%
// off, and 0.08 ms more of the lighting pass in flight, which a smaller
// budget of samples a frame does not take back. And the three spread
// evenly - the k-th sample to the k-th point of a low-discrepancy
// sequence, turned per texel - instead of at random: no better, 5.97%
// against 5.89%; and with 24, worse, 0.55% against 0.25%.)
float lcCoarseWant() {
    return pc.tops.z < 0.5 ? pc.light.z : max(pc.light.z * 0.125, 3.0);
}

// One queued lighting sample (48 bytes).
struct LightReq {
    vec4 posS;  // xyz = surface point (voxels, tree space), w = texel size
    vec4 nrmC;  // xyz = normal to leave the surface along, w = hit cell size
    uint slot;
    uint flags; // bit 0 = far tree, bit 1 = per-face texel, bit 2 = foliage voxel (posS = its centre)
    uint seed;
    uint pad;
};
layout(std430, binding = 13) buffer LightReqs {
    uint reqCount;     // requests queued this frame (may exceed capacity)
    uint reqRefine;    // of those, refinement samples (drives the odds below)
    uint reqScaleBits; // float: odds multiplier for refinement requests, 0 = unset
    uint reqLastTotal; // last frame's reqCount
    LightReq reqs[];
};

// Odds multiplier that keeps refinement demand near the per-frame budget.
float lcRefineScale() {
    return reqScaleBits == 0u ? 1.0 : uintBitsToFloat(reqScaleBits);
}
