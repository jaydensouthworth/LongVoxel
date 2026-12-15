// One 64-byte std430 bucket. A single aligned read fetches all four
// fingerprints. Values and local irradiance share their cache line.
// x = sun and sky visibility, UNORM16 each. y = sample count (low 8),
// last-used stamp (next 16), seed and recheck flags (bits 24/25)
// a gradual sun change's refinement counter (bits 26..30) and
// a pending point-light update (bit 31).
struct LightBucket {
    uvec4 key;
    // Put the most common slot (0) and all four keys in the first
    // 32-byte sector. Words 1..4 hold the visibility and state pairs.
    // Words 0 and 5 hold local irradiance for slots 0/1 and 2/3.
    uvec2 words[6];
};
#ifdef LC_READONLY
layout(std430, binding = 10) readonly buffer LightCache { LightBucket lc[]; };
#else
layout(std430, binding = 10) buffer LightCache { LightBucket lc[]; };
#endif

const uint LC_NONE = 0xFFFFFFFFu;
#define LC_KEY(slot) lc[(slot) >> 2].key[(slot) & 3u]
#define LC_X(slot) lc[(slot) >> 2].words[1u + ((slot) & 3u)].x
#define LC_Y(slot) lc[(slot) >> 2].words[1u + ((slot) & 3u)].y
#define LC_LOCAL(slot) lc[(slot) >> 2].words[((slot) & 2u) == 0u ? 0u : 5u][(slot) & 1u]
uvec2 lcValue(uint slot) { return lc[slot >> 2].words[1u + (slot & 3u)]; }

// Prior to the first lamp, LC_LOCAL holds indirect light alone. Keep
// using it until the first update that also includes direct light.
// localPack never emits zero mantissas with a nonzero shared exponent.
const uint LC_INDIRECT_IN_LOCAL = 0x08000000u;
uint lcStoredIndirect(uint slot, uint word) {
    return word == LC_INDIRECT_IN_LOCAL ? LC_LOCAL(slot) : word;
}
