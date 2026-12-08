// What water mirrors, between the passes that have a part in it:
// mirrorlist.comp lists the rays that met a mirroring surface, mirror.comp
// sends a ray up off the surface for each, and shade.comp lights what
// those rays found. After frame.glsl.

#ifdef MIRROR_LIST
// The pixels to send a mirrored ray for, in two lists: those whose ray is
// walked from the water, from the front of the buffer, and those whose
// walk begins part-way out (mirrorHint, below), from the back. Each list's
// head is the dispatch of mirror.comp over it (groups of 64, 1, 1 - the
// renderer sets the ones, and zeroes the rest, each frame), so that a
// frame with no water in it sends none. There is room for every ray a
// frame can trace, and a ray is in one list or the other.
//
// (Two, because a group of lanes takes as long as the longest walk in it.
// In one list, as the pixels come, every group had a ray or two to walk
// from the water: sparing seven rays in ten the walk, and starting half
// the rest part-way, left the pass exactly as long as it was.)
struct MirrorRay {
    // which ray: its cell of the traced grid (x | y << 12), or - bit 31
    // set - its place among the holes; and in bits 23 to 30 where its
    // walk may begin (mirrorHint, below)
    uint ray;
    float tS; // where it met the surface (near voxels)
};
layout(std430, binding = 35) buffer MirrorList {
    uint mirrorGroups;
    uint mirrorOnes[2];
    uint mirrorCount;
    uint mirrorGroupsB;
    uint mirrorOnesB[2];
    uint mirrorCountB;
    MirrorRay mirrorRays[];
};
#endif

// How much a level surface of a material that mirrors `f0` head-on would
// mirror, seen along `dir`. No ray is sent for a pixel where that is under
// MIRROR_ASK, and the shade pass looks for no image under MIRROR_SHOW:
// the two a little apart, so that what one pass's arithmetic makes of a
// pixel on the line never has the other read what was not written. (The
// surface's ripples tip the true figure either way: the image is faded in
// between 0.04 and 0.08 of it - shade.comp - which no ripple brings a
// surface under MIRROR_ASK to.)
float mirrorLevel(vec3 dir, float f0) {
    float up = 1.0 + dir.y;
    float up2 = up * up;
    return f0 + (1.0 - f0) * up2 * up2 * up;
}
const float MIRROR_ASK = 0.024;
const float MIRROR_SHOW = 0.025;

// Where a mirrored ray's walk may begin, by what the rays off the same
// water met last frame (mirrorlist.comp), in eight bits: 0, at the
// surface - nothing is known; 1, nowhere - they met nothing, and nor will
// it; else 10 cm * 1.0565^(code - 2) out, to 110 km. (Down to the code
// below: a walk begun early costs turns, one begun late misses what it
// began behind.)
uint mirrorHint(float metres) {
    return 2u + uint(clamp(floor(log(max(metres, 0.1) * 10.0) * (1.0 / 0.0549644)), 0.0, 253.0));
}
float mirrorHintMetres(uint code) {
    return 0.1 * exp(float(code - 2u) * 0.0549644);
}

// How far off the image stands, in nine bits: 0 for no image (the ray
// met nothing: sky), else 5 cm * 1.03^(code - 1), to 175 km.
uint mirrorDistCode(float metres) {
    return 1u + uint(clamp(log(max(metres, 0.05) * 20.0) * (1.0 / 0.0295588), 0.0, 510.0) + 0.5);
}
float mirrorDistMetres(uint code) {
    return 0.05 * exp(float(code - 1u) * 0.0295588);
}

// What a mirrored ray met, in the two words kept of it - at its pixel, for
// whichever pixel shows the same water next (see mirror.comp: the walk is
// a frame behind the picture):
//   r: albedo, 8 bits a channel (its square root) | sun reaching it << 24
//   g: normal, octahedral 7 + 7 bits | sky reaching it << 14
//      | mirrorDistCode << 22 | foliage << 31
// `light`: its lighting texel's value (sun | sky << 16).
uvec2 packMirror(vec3 albedo, vec3 n, uint light, float metres, bool foliage) {
    uvec3 a = uvec3(sqrt(clamp(albedo, 0.0, 1.0)) * 255.0 + 0.5);
    uint sun = min((light & 0xFFFFu) + 128u, 65535u) >> 8;
    uint sky = min((light >> 16) + 128u, 65535u) >> 8;
    n /= (abs(n.x) + abs(n.y) + abs(n.z));
    vec2 e = n.z >= 0.0 ? n.xy : (1.0 - abs(n.yx)) * vec2(n.x >= 0.0 ? 1.0 : -1.0,
                                                           n.y >= 0.0 ? 1.0 : -1.0);
    uvec2 q = uvec2(clamp(e * 0.5 + 0.5, 0.0, 1.0) * 127.0 + 0.5);
    return uvec2(a.x | (a.y << 8) | (a.z << 16) | (sun << 24),
                 q.x | (q.y << 7) | (sky << 14) | (mirrorDistCode(metres) << 22)
                     | (foliage ? 1u << 31 : 0u));
}
vec3 mirrorAlbedo(uvec2 m) {
    vec3 a = vec3(float(m.x & 255u), float((m.x >> 8) & 255u), float((m.x >> 16) & 255u))
        * (1.0 / 255.0);
    return a * a;
}
vec3 mirrorNormal(uvec2 m) {
    vec2 e = vec2(float(m.y & 127u), float((m.y >> 7) & 127u)) * (2.0 / 127.0) - 1.0;
    vec3 n = vec3(e, 1.0 - abs(e.x) - abs(e.y));
    float t = max(-n.z, 0.0);
    n.x += n.x >= 0.0 ? -t : t;
    n.y += n.y >= 0.0 ? -t : t;
    return normalize(n);
}
