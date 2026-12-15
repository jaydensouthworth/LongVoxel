#version 460
#extension GL_GOOGLE_include_directive : enable
#ifdef OPAQUE_RECEIVE
#define NEAR_RECEIVE
#define OPAQUE
#endif
#define MESH_LAMPS
#include "crowd_shade.glsl"
layout(location=0) centroid in vec3 relative;
layout(location=1) centroid in vec3 normal;
layout(location=2) flat in uint material;
layout(location=2,component=1) flat in uint style;
layout(location=1,component=3) centroid in float occlusion;
layout(location=5) flat in float coverage;
layout(location=7) centroid in vec3 sky;
#ifdef OPAQUE
// Opaque draws never change sample coverage. Depth rejects hidden
// clothing, overlapping actors and the far side of bent pieces before
// evaluating the per-pixel material.
layout(early_fragment_tests) in;
#endif
void main() {
#ifndef OPAQUE
    // Opposite samples at half opacity. All parts of an obscuring
    // figure use the same coverage without punching holes in the image.
    int level = int(coverage*4.+.5);
    gl_SampleMask[0] = (0xfb910 >> (level*4)) & 15;
#endif
    outColor = shadeUnit(relative, normalize(normal), material, style, occlusion, sky);
}
