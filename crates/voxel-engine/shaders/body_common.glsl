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

// Depth among the bodies: 1 - BODY_NEAR / (metres along the eye's
// forward): what a triangle's own depth is, drawn with the eye's plane
// that near (body.vert), and what a fragment writes for what it found
// (body.frag).
const float BODY_NEAR = 0.02;
float bodyDepth(float forwardM) {
    return 1.0 - BODY_NEAR / max(forwardM, BODY_NEAR);
}

ivec3 modelDims(uint m) {
    return ivec3(modelData[m * 4u + 1u], modelData[m * 4u + 2u], modelData[m * 4u + 3u]);
}

// Of the 8 x 8 x 8 cells a body's box is lit in, how many across are
// worked out - every one, every second, every fourth: a piece of rubble
// eight voxels long is lit as two cells each way, not eight (512 rays
// toward the sun for it, every frame it moved, were most of what a heap
// of falling pieces cost to light). The cell to read for another is the
// one below it that is worked out: `lightCell`.
int lightStep(ivec3 dims) {
    int most = max(dims.x, max(dims.y, dims.z));
    return most <= 8 ? 4 : (most <= 16 ? 2 : 1);
}

uint lightCell(ivec3 dims, ivec3 lc) {
    int s = lightStep(dims);
    lc = (lc / s) * s;
    return uint(lc.x + 8 * lc.y + 64 * lc.z);
}

uint modelVoxel(uint m, ivec3 dims, ivec3 c) {
    uint i = uint(c.x + dims.x * (c.y + dims.y * c.z));
    return (modelData[modelData[m * 4u] + (i >> 2)] >> ((i & 3u) * 8u)) & 255u;
}
