#version 460
// A particle's pixels (see particle.vert): kept where the particle is
// nearer than what the ray through the pixel found.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"

// this frame's depths, along the ray, in voxels (resolve.comp)
layout(binding = 5, r32f) uniform readonly image2D tOut;

layout(push_constant) uniform Draw {
    vec4 boxOrigin;
    vec4 boxCentre;
    vec4 travel;
    vec4 velocity;
    vec4 zone;
    vec4 zone2;
    vec4 color;
    vec4 target;
} dc;

layout(location = 0) in float vDist;
layout(location = 1) in float vAlpha;
layout(location = 2) in float vSide;

layout(location = 0) out vec4 outColor;

void main() {
    float scene = imageLoad(tOut, ivec2(gl_FragCoord.xy * dc.target.zw)).r * VOXEL_M;
    // (gone over the last two voxels before a surface, not at a line)
    float a = vAlpha * clamp((scene - vDist) * 8.0, 0.0, 1.0)
        * (1.0 - smoothstep(0.55, 1.0, abs(vSide)));
    if (a < 0.004) discard;
    outColor = vec4(dc.color.rgb, a);
}
