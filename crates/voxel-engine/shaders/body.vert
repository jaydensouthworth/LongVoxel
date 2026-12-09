#version 460
// A body's box (see body.frag, which finds its voxels inside it): twelve
// triangles, an instance a body.

#extension GL_GOOGLE_include_directive : enable
#ifdef COARSE
#extension GL_EXT_fragment_shading_rate : require
#endif

#include "frame.glsl"
#include "svo.glsl"
#include "body_common.glsl"

layout(push_constant) uniform Pass {
    vec2 target;
    vec2 origin;
    uint mode; // 0: the bodies; 1: their shadows on the world (body.frag)
} pp;

// How far a body's shadow is looked for, voxels (four metres).
const float SHADOW_REACH = 64.0;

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
    vec3 W, nw;
    bool none = false;
    if (pp.mode == 1u) {
        // For its shadow: a box along the sun's rays, as wide as the body
        // is seen from the sun, from the body to where its shadow falls -
        // every point it can shade is in it. (A box in the body's own
        // axes that held the body and its furthest shadow was three
        // times the body each way with the sun aslant; one as wide as
        // the body's longest diagonal, fourteen times a plank's own
        // width. The pixels of such boxes were most of a millisecond.)
        vec3 s = pc.sun.xyz;
        vec3 u = normalize(abs(s.y) < 0.99 ? cross(s, vec3(0.0, 1.0, 0.0)) : cross(s, vec3(1.0, 0.0, 0.0)));
        vec3 w = cross(s, u);
        vec3 lo = vec3(1e9), hi = vec3(-1e9);
        for (int i = 0; i < 8; i++) {
            vec3 corner = turn(b.rot, vec3(i & 1, (i >> 1) & 1, i >> 2) * dims * VOXEL_M - b.com.xyz);
            vec3 q = vec3(dot(corner, u), dot(corner, w), dot(corner, s));
            lo = min(lo, q);
            hi = max(hi, q);
        }
        lo.xy -= VOXEL_M;
        hi.xy += VOXEL_M;
        // ... and no further than there is anything for it to fall on: a
        // ray from its middle, away from the sun, says how far that is.
        // (With nothing within reach - a body in the air - there is no
        // box at all.)
        float reach = SHADOW_REACH * VOXEL_M + hi.z - lo.z;
        Hit under = traceSVO(0u, pc.misc.y, (pc.pos.xyz + b.pos.xyz) / VOXEL_M, -s, 0.002, 0.0, reach / VOXEL_M, 1e30, 1e30);
        none = !under.valid;
        float far = min(under.t * VOXEL_M + hi.z - lo.z + 0.5, reach);
        W = b.pos.xyz + u * mix(lo.x, hi.x, c.x) + w * mix(lo.y, hi.y, c.y) + s * (c.z > 0.5 ? hi.z : -far);
        nw = nl.x * u + nl.y * w + nl.z * s;
    } else {
        W = b.pos.xyz + turn(b.rot, c * dims * VOXEL_M - b.com.xyz);
        nw = turn(b.rot, nl);
    }
    vec3 v = vec3(dot(W, pc.right.xyz), dot(W, pc.up.xyz), dot(W, pc.forward.xyz));
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    // One fragment a pixel: the faces of the box turned toward the eye,
    // at the depth they are at (BODY_NEAR: body_common.glsl). What the
    // fragment finds inside the box lies behind its face, so a pixel
    // where a nearer body has been drawn already is given up before
    // anything is worked out for it - in a heap, most of them: every
    // body's pixels were walked through its voxels and lit, and then
    // found to be behind another's. (The bodies are drawn nearest first:
    // bodies.rs.) With the eye in the box, or all but - a face might
    // then cross the eye's own plane - the faces turned away are drawn
    // instead, as nearer than anything: nothing is given up early there.
    // A shadow's box likewise: what it writes is the depth of the world
    // it falls on.
    vec3 eyeL = unturn(b.rot, -b.pos.xyz) + b.com.xyz;
    vec3 boxM = dims * VOXEL_M;
    bool within = all(greaterThan(eyeL, vec3(-0.3))) && all(lessThan(eyeL, boxM + 0.3));
    bool back = pp.mode == 1u || within;
    gl_Position = vec4(v.xy * proj, back ? 0.0 : v.z - BODY_NEAR, v.z);
    // (no sun, or nothing to fall on: no shadow)
    if (pp.mode == 1u && (pc.sun.y <= 0.02 || none)) gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
#ifdef COARSE
    // A body that is moving is shaded a fragment to four pixels (two by
    // two). Its pixels are walked through its voxels every one, every
    // frame - the world's are traced one in sixteen - and with a blast's
    // pieces in the air they were half a millisecond of a frame at
    // 2560x1440. What flies and tumbles is not looked at a pixel at a
    // time; come to rest, it is drawn in full again. (Not its shadow:
    // that is laid over what the frame shows, pixel by pixel.)
    gl_PrimitiveShadingRateEXT = pp.mode == 0u && b.more.y > 0.5
        ? (gl_ShadingRateFlag2HorizontalPixelsEXT | gl_ShadingRateFlag2VerticalPixelsEXT) : 0;
#endif
    vInst = uint(gl_InstanceIndex);
    vFacing = back ? dot(nw, W) : -dot(nw, W);
    // (the other faces are not drawn: they have no pixels at all)
    if (vFacing <= 0.0) gl_Position = vec4(2.0, 2.0, 2.0, 1.0);

    // how much of the sky the body sees (bodylight.comp): sixteen rays
    uint slot = uint(b.com.w) * LIGHT_WORDS;
    uint sky = 0u;
    for (uint k = 0u; k < 16u; k++) sky += (bodyLight[slot + k] >> 8) & 1u;
    vSky = float(sky) * (1.0 / 16.0);
}
