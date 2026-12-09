#version 460
// A body's box (see body.frag, which finds its voxels inside it): twelve
// triangles, an instance a body.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"
#include "body_common.glsl"

layout(location = 0) flat out uint vInst;
layout(location = 1) flat out float vFacing;
layout(location = 2) flat out float vSky;

const vec2 QUAD[6] = vec2[6](vec2(0, 0), vec2(1, 0), vec2(1, 1), vec2(0, 0), vec2(1, 1), vec2(0, 1));

void main() {
    BodyInst b = insts[gl_InstanceIndex];
    vec3 dims = vec3(modelDims(uint(b.pos.w)));
    int face = gl_VertexIndex / 6;
    int a = face >> 1;
    float far = float(face & 1);
    vec2 q = QUAD[gl_VertexIndex % 6];
    vec3 c = vec3(0.0);
    c[a] = far;
    c[(a + 1) % 3] = q.x;
    c[(a + 2) % 3] = q.y;
    vec3 nl = vec3(0.0);
    nl[a] = far * 2.0 - 1.0;
    vec3 W = b.pos.xyz + turn(b.rot, c * dims * VOXEL_M - b.com.xyz);
    vec3 v = vec3(dot(W, pc.right.xyz), dot(W, pc.up.xyz), dot(W, pc.forward.xyz));
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    gl_Position = vec4(v.xy * proj, 0.5 * v.z, v.z);
    vInst = uint(gl_InstanceIndex);
    // Only the faces turned away from the eye are drawn: one fragment a
    // pixel, and there is one even with the eye inside the box.
    vFacing = dot(turn(b.rot, nl), W);

    // how much of the sky the body sees (bodylight.comp): sixteen rays
    uint slot = uint(b.com.w) * LIGHT_WORDS;
    uint sky = 0u;
    for (uint k = 0u; k < 16u; k++) sky += (bodyLight[slot + k] >> 8) & 1u;
    vSky = float(sky) * (1.0 / 16.0);
}
