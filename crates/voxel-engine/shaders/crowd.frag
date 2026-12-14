#version 460
#extension GL_GOOGLE_include_directive : enable
#include "crowd_shade.glsl"
layout(location=0) centroid in vec3 relative;
layout(location=1) centroid in vec3 normal;
layout(location=2) flat in uint material;
layout(location=3) flat in uint style;
layout(location=4) in float occlusion;
layout(location=5) flat in float coverage;
layout(location=7) in vec3 sky;
void main() {
    // Opposite samples at half opacity. All parts of an obscuring
    // figure use the same coverage without punching holes in the image.
    int level = int(coverage*4.+.5);
    gl_SampleMask[0] = (0xfb910 >> (level*4)) & 15;
    outColor = shadeUnit(relative, normalize(normal), material, style, occlusion, sky);
}
