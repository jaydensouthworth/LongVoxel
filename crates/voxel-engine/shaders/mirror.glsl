// What water mirrors, between the passes that have a part in it:
// mirrorlist.comp lists the rays that met a mirroring surface, mirror.comp
// sends a ray up off the surface for each, and shade.comp lights what
// those rays found. After frame.glsl.

#ifdef MIRROR_LIST
// The pixels to send a mirrored ray for, in two lists: those whose walk is
// begun just short of what the same water mirrored last - a few turns -
// from the back of the buffer, and the rest from the front. Each list's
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
    // set - its place among the holes; and in bits 23 and 24 what is to
    // be kept of a walk that runs out of turns (MIRROR_SEARCH and after)
    uint ray;
    float tS;   // where it met the surface (near voxels)
    float from; // where its walk begins (the same measure)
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

// The eye's ray through the middle of a pixel - without the offset within
// the pixel that the frame's own rays have (frame.glsl, pixelRay). The
// rays up off water go from where this one meets the surface: the same
// place every time the pixel is traced, so that a still camera has a
// still image. (From the frame's own ray, a different point of the
// ripples each time, each pixel of a lake that mirrors trees was by
// turns a tree and the sky: a picture that never settled.)
vec3 pixelMiddleRay(uvec2 pix) {
    vec2 uv = (vec2(pix) + 0.5) / pc.params.zw * 2.0 - 1.0;
    uv.y = -uv.y;
    return cameraRay(uv);
}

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

// A mirrored ray's walk has a limit of turns (svo.glsl, traceClear), and
// may not get to what there is to meet in one frame's worth of them. So
// two things are kept at a pixel: what the ray off its water last met
// (below; both words 0 for nothing), which is what the pixel shows - and,
// in an image of its own, how far a walk not yet done has got without
// meeting anything (metres from the surface; 0: there is none in hand).
// The next walk goes on from there, and the pixel shows what it showed
// until one is done. Both go with the water: the pass that lists a
// pixel's ray (mirrorlist.comp) brings them to the pixel from where its
// water was in last frame's picture.
//
// What a walk that runs out of turns leaves:
const uint MIRROR_SEARCH = 0u; // how far it got: to be gone on from
const uint MIRROR_KEEP = 1u;   // nothing (it was only looking for something nearer than what is kept)
const uint MIRROR_OWN = 2u;    // nothing - unless it began just short of what is kept and is now
                               // well past it: then how far it got, for what is there instead

// How far off the image stands, in nine bits: 0 for no image (the ray
// met nothing: sky), else 5 cm * 1.03^(code - 1), to 175 km.
uint mirrorDistCode(float metres) {
    return 1u + uint(clamp(log(max(metres, 0.05) * 20.0) * (1.0 / 0.0295588), 0.0, 510.0) + 0.5);
}
float mirrorDistMetres(uint code) {
    return 0.05 * exp(float(code - 1u) * 0.0295588);
}

// What a mirrored ray met, in the two words kept of it at its pixel:
//   r: albedo, 8 bits a channel (its square root) | sun reaching it << 24
//   g: normal, octahedral 7 + 7 bits | sky reaching it << 14
//      | mirrorDistCode << 22 | foliage << 31
// `light`: its lighting texel's value (sun | sky << 16).
// All four corners of the octahedral map encode -Z. Reserve one for
// RGB9E5 radiance in the first word. Distance survives in either form.
const uint MIRROR_RADIANCE = 0x3FFFu;
uvec2 packMirror(vec3 albedo, vec3 n, uint light, float metres, bool foliage) {
    uvec3 a = uvec3(sqrt(clamp(albedo, 0.0, 1.0)) * 255.0 + 0.5);
    uint sun = min((light & 0xFFFFu) + 128u, 65535u) >> 8;
    uint sky = min((light >> 16) + 128u, 65535u) >> 8;
    n /= (abs(n.x) + abs(n.y) + abs(n.z));
    vec2 e = n.z >= 0.0 ? n.xy : (1.0 - abs(n.yx)) * vec2(n.x >= 0.0 ? 1.0 : -1.0,
                                                           n.y >= 0.0 ? 1.0 : -1.0);
    uvec2 q = uvec2(clamp(e * 0.5 + 0.5, 0.0, 1.0) * 127.0 + 0.5);
    if (all(equal(q, uvec2(127u)))) q = uvec2(0u);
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
