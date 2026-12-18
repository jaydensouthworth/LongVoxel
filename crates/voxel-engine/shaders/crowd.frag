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
    int both = int(coverage+.5);
    int level = both & 7;
    // Changing over to its distant view, a mesh is drawn on its share
    // of the samples and the view on the rest (crowd_far.frag, by the
    // same count). Sixteenths: quarters of a pixel's four samples, and
    // quarters again over each two by two pixels.
    level = min(level,tierSamples(both>>3));
    gl_SampleMask[0] = (0xfb910 >> (level*4)) & 15;
#endif
    // A figure is made of voxels and is lit as the world's voxels
    // are, face by face, for as long as a face can be seen. Lit as
    // the rounded thing its voxels stand for (the normal its vertices
    // carry), it is a moulded toy set down among things made of
    // blocks. The plane of the face is what is drawn, so it is had
    // from the picture itself: any two steps across one flat face lie
    // in its plane. Only when a face is smaller than a pixel or two
    // does a figure take the rounded direction, as a distant voxel of
    // the world takes a coarser one: lit face by face at that size,
    // every sunlit tread of a sloping skirt is a pale fleck that comes
    // and goes.
    vec3 shaded = normalize(normal);
    float pixelM = length(relative) * pc.params.x / cp.target.y;
    float crisp = smoothstep(1.2,2.6,0.015625/max(pixelM,1e-6));
    vec3 facet = cross(dFdx(relative),dFdy(relative));
    float size = dot(facet,facet);
    if (crisp>0. && size>0.) {
        facet *= inversesqrt(size);
        if (dot(facet,relative)>0.) facet = -facet;
        shaded = normalize(mix(shaded,facet,crisp));
    }
    outColor = shadeUnit(relative, shaded, material, style, occlusion, sky);
}
