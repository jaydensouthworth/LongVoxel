// Bodies: things made of voxels that are not part of the world's tree -
// each a small grid of its own, somewhere, turned some way (bodies.rs).

struct BodyInst {
    vec4 pos; // xyz = its centre of mass from the camera (m), w = which model
    vec4 rot; // quaternion: its axes in the world's
    vec4 com; // xyz = its centre of mass from its grid's corner (m), w = its slot (the same from frame to frame)
};

// Models: four words a model (where its voxels begin; its size in voxels,
// x y z), MODEL_HEAD words of those, then the voxels - a material each,
// four to a word, x + dx (y + dy z).
layout(std430, set = 1, binding = 0) readonly buffer BodyModels { uint modelData[]; };
layout(std430, set = 1, binding = 1) readonly buffer BodyInsts { BodyInst insts[]; };

// What light reaches each body past the world (bodylight.comp): LIGHT_WORDS
// words a slot. The body's box is taken as 8 x 8 x 8 cells; word
// x + 8 y + 64 z has in bit 0 whether the sun reaches the middle of cell
// (x, y, z). Bit 8 of each of the first sixteen words: whether one of
// sixteen rays from the body's middle reached the sky.
const uint LIGHT_WORDS = 512u;
#ifdef BODY_LIGHT_WRITE
layout(std430, set = 1, binding = 2) buffer BodyLight { uint bodyLight[]; };
#else
layout(std430, set = 1, binding = 2) readonly buffer BodyLight { uint bodyLight[]; };
#endif
// The bodies whose light is worked out this frame (which of `insts`).
layout(std430, set = 1, binding = 3) readonly buffer BodyRelight { uint relight[]; };

vec3 turn(vec4 q, vec3 v) {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

vec3 unturn(vec4 q, vec3 v) {
    return turn(vec4(-q.xyz, q.w), v);
}

ivec3 modelDims(uint m) {
    return ivec3(modelData[m * 4u + 1u], modelData[m * 4u + 2u], modelData[m * 4u + 3u]);
}

uint modelVoxel(uint m, ivec3 dims, ivec3 c) {
    uint i = uint(c.x + dims.x * (c.y + dims.y * c.z));
    return (modelData[modelData[m * 4u] + (i >> 2)] >> ((i & 3u) * 8u)) & 255u;
}
