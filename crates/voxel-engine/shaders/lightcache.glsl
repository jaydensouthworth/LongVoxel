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
//         y = sample count (lo 8) | last-used stamp (next 16).

layout(std430, binding = 10) buffer LcKeys { uint lcKeys[]; };
layout(std430, binding = 11) buffer LcVals { uvec2 lcVals[]; };

const uint LC_SLOTS_LOG2 = 24u;
const uint LC_BUCKET_MASK = (1u << (LC_SLOTS_LOG2 - 2u)) - 1u;
const uint LC_NONE = 0xFFFFFFFFu;
// stamps advance every 8 frames; entries unused this long may be evicted
const uint LC_STALE = 96u;

void lcHash(ivec3 q, uint tag, out uint bucket, out uint fp) {
    uint h = pcgHash(uint(q.x) + pcgHash(uint(q.y) + pcgHash(uint(q.z) + pcgHash(tag))));
    bucket = h & LC_BUCKET_MASK;
    fp = max(pcgHash(h ^ 0x9E3779B9u), 1u);
}

uint lcAge(uint y) {
    return (uint(pc.light.x) - ((y >> 8) & 0xFFFFu)) & 0xFFFFu;
}

// Find the texel's slot, claiming one if it has none. Returns LC_NONE only
// when the bucket is full of live entries.
uint lcFindOrInsert(ivec3 q, uint tag) {
    uint bucket, fp;
    lcHash(q, tag, bucket, fp);
    uint base = bucket * 4u;
    for (uint i = 0u; i < 4u; i++) {
        if (lcKeys[base + i] == fp) return base + i;
    }
    uint stamp = (uint(pc.light.x) & 0xFFFFu) << 8;
    for (uint i = 0u; i < 4u; i++) {
        uint k = lcKeys[base + i];
        if (k != 0u && lcAge(lcVals[base + i].y) < LC_STALE) continue;
        uint prev = atomicCompSwap(lcKeys[base + i], k, fp);
        if (prev == k) {
            lcVals[base + i] = uvec2(0u, stamp);
            return base + i;
        }
        if (prev == fp) return base + i; // another pixel of this texel won
    }
    return LC_NONE;
}

void lcTouch(uint slot) {
    uint y = lcVals[slot].y;
    uint stamp = uint(pc.light.x) & 0xFFFFu;
    if (((y >> 8) & 0xFFFFu) != stamp) {
        lcVals[slot].y = (y & 0xFF0000FFu) | (stamp << 8);
    }
}

// One queued lighting sample (48 bytes).
struct LightReq {
    vec4 posS;  // xyz = surface point (voxels, tree space), w = texel size
    vec4 nrmC;  // xyz = normal to leave the surface along, w = hit cell size
    uint slot;
    uint flags; // bit 0 = far tree, bit 1 = per-face texel
    uint seed;
    uint pad;
};
layout(std430, binding = 13) buffer LightReqs {
    uint reqCount;
    uint reqPad[3];
    LightReq reqs[];
};
