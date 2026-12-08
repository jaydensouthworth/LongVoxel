#version 460
// A particle's pixels (see particle.vert): kept where the particle is
// nearer than what the ray through the pixel found.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"

// this frame's depths, along the ray, in voxels (resolve.comp)
layout(binding = 5, r32f) uniform readonly image2D tOut;

layout(push_constant) uniform Draw {
    vec4 boxOrigin; // xyz = the box's centre, in boxes (fraction only); w = wander phase
    vec4 boxSize;   // xyz = the box's size (m); w = range (m)
    vec4 boxCentre; // xyz = the box's centre from the camera (m); w = near (m)
    vec4 travel;    // xyz = velocity * time / 6 box sizes (fraction only); w = streak time (s)
    vec4 velocity;  // xyz = m/s; w = width (m)
    vec4 zone;      // xyz = the zone's axis at its floor, from the camera (m); w = radius (m)
    vec4 color;
    vec4 misc;      // x = the zone's height (m), y = wander (m), zw = size of the image drawn to (px)
} dc;

layout(location = 0) in float vDist;
layout(location = 1) in float vAlpha;
layout(location = 2) in float vSide;

layout(location = 0) out vec4 outColor;

void main() {
    // (the frame may have been traced at another size than it is shown at)
    float scene = imageLoad(tOut, ivec2(gl_FragCoord.xy * pc.params.zw / dc.misc.zw)).r * VOXEL_M;
    // (gone over the last two voxels before a surface, not at a line)
    float a = vAlpha * clamp((scene - vDist) * 8.0, 0.0, 1.0)
        * (1.0 - smoothstep(0.55, 1.0, abs(vSide)));
    if (a < 0.004) discard;
    outColor = vec4(dc.color.rgb, a);
}
