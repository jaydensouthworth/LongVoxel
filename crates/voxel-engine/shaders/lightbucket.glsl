// One 64-byte std430 bucket. A single aligned read fetches all four
// fingerprints. Values and local irradiance share their cache line.
// x = sun and sky visibility, UNORM16 each. y = sample count (low 8),
// last-used stamp (next 16), seed and recheck flags (bits 24/25)
// a gradual sun change's refinement counter (bits 26..30) and
// a pending point-light update (bit 31).
struct LightBucket {
    uvec4 key;
    uvec2 value[4];
    uvec4 local;
};
#ifdef LC_READONLY
layout(std430, binding = 10) readonly buffer LightCache { LightBucket lc[]; };
#else
layout(std430, binding = 10) buffer LightCache { LightBucket lc[]; };
#endif

const uint LC_NONE = 0xFFFFFFFFu;
#define LC_KEY(slot) lc[(slot) >> 2].key[(slot) & 3u]
#define LC_X(slot) lc[(slot) >> 2].value[(slot) & 3u].x
#define LC_Y(slot) lc[(slot) >> 2].value[(slot) & 3u].y
#define LC_LOCAL(slot) lc[(slot) >> 2].local[(slot) & 3u]
uvec2 lcValue(uint slot) { return lc[slot >> 2].value[slot & 3u]; }
