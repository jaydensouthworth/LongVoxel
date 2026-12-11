#version 460
// A body's pixels: the eye's ray through each is walked through the
// body's own grid of voxels, in the body's own axes, and what it meets
// first is lit as the world's voxels are - the same sun, past the same
// world, the same sky. Kept where it is nearer than what the frame's rays
// found (and than any other body: a depth buffer among them).
//
// Drawn onto the finished frame, every pixel every frame, and so always
// where the body is - nothing of it is carried over from frames before
// (but what light reaches it past the world: bodylight.comp).
// Before the bodies, their shadows on the world (mode 1): the box a
// body's shadow can lie in is rasterised the same way, and where the
// world's surface in a pixel has the body between it and the sun - and
// the sun does reach the body there - the frame's colour is taken down to
// what the sky alone would light. Decided for the voxel the surface
// belongs to, not the pixel: a shadow in voxels, as the world's are.
//
// Water samples these same posed voxels in shade.comp.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"
#include "atmo.glsl"
#include "svo.glsl"
#include "body_common.glsl"

// this frame's depths, along the ray, in voxels (resolve.comp)
layout(binding = 5, r32f) uniform readonly image2D tOut;

// this frame's picture, as it will be shown (resolve.comp)
layout(binding = 0, rgba16f) uniform readonly image2D frameColor;

layout(push_constant) uniform Pass {
    vec2 target;
    vec2 origin;
    uint mode;
    uint nodeBase;
    uint nodeCount;
    uint instanceBase;
} pp;

layout(location = 0) flat in uint vInst;
layout(location = 1) flat in float vFacing;
layout(location = 2) flat in float vSky;

layout(location = 0) out vec4 outColor;
// (never nearer than the triangle it is a fragment of: so the depth test
// can be made before the fragment is worked out - body.vert)
layout(depth_greater) out float gl_FragDepth;

#include "body_walk.glsl"
#include "body_tree.glsl"
#define BODY_POINT_SHADOWS
#include "local_sample.glsl"
#include "body_surface.glsl"

// The curve of atmo.glsl's tonemap() (without its exposure), and back.
vec3 toDisplay(vec3 x) {
    x = clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
    return pow(x, vec3(1.0 / 2.2));
}

vec3 fromDisplay(vec3 c) {
    vec3 y = pow(clamp(c, 0.0, 0.999), vec3(2.2));
    vec3 A = 2.43 * y - 2.51, B = 0.59 * y - 0.03, C = 0.14 * y;
    return (-B - sqrt(max(B * B - 4.0 * A * C, 0.0))) / (2.0 * A);
}

// A body's shadow on what the frame shows in this pixel.
void shadow(BodyInst b, uint m, ivec3 dims, vec2 at, vec3 rd) {
    ivec2 ip = ivec2(at * pc.params.zw);
    float scene = imageLoad(tOut, ip).r;
    if (scene > 1e29) discard;
    // the middle of the empty cell the surface is seen from: one answer
    // for all the pixels of a voxel's face
    vec3 eye = pc.pos.xyz / VOXEL_M;
    vec3 cell = floor(eye + rd * scene - rd * 0.02) + 0.5;
    vec3 from = (unturn(b.rot, (cell - eye) * VOXEL_M - b.pos.xyz) + b.com.xyz) / VOXEL_M;
    vec3 sl = nonzero(unturn(b.rot, pc.sun.xyz));
    vec3 inv = 1.0 / sl;
    vec3 ta = -from * inv, tb = (vec3(dims) - from) * inv;
    vec3 tmn = min(ta, tb), tmx = max(ta, tb);
    float t0 = max(max(tmn.x, tmn.y), max(tmn.z, 0.0));
    float t1 = min(min(tmx.x, tmx.y), tmx.z);
    if (t1 <= t0) discard;
    int axis = 0;
    float tHit;
    ivec3 hit;
    uint hitMat;
    if (!marchBody(m, dims, from, sl, inv, t0, b, axis, tHit, hit, hitMat, false)) discard;
    // (where the world keeps the sun from the body, it keeps it from what
    // lies behind the body too: that shadow is in the picture already)
    ivec3 lc = clamp(ivec3(floor((vec3(hit) + 0.5) / vec3(dims) * 8.0)), ivec3(0), ivec3(7));
    if ((bodyLight[uint(b.com.w) * LIGHT_WORDS + lightCell(dims, lc)] & 1u) == 0u) discard;
    // from what sun and sky light to what the sky lights (as a level
    // surface has them: which way this one faces is not known here)
    vec3 sky = skyAmbient(vec3(0.0, 1.0, 0.0)) * 0.85;
    vec3 sun = pc.sunColor.rgb * max(pc.sun.y, 0.15);
    vec3 lit = fromDisplay(imageLoad(frameColor, ip).rgb);
    outColor = vec4(toDisplay(lit * (sky / (sky + sun))), 1.0);
    // (so that a second body's shadow on the same place changes nothing,
    // and a body in front is drawn over it)
    gl_FragDepth = bodyDepth(scene * VOXEL_M * dot(rd, pc.forward.xyz));
}

void main() {
    if (vFacing <= 0.0) discard;
    BodyInst b = insts[vInst];
    uint m = uint(b.pos.w);
    ivec3 dims = modelDims(m);
    // (the frame may have been traced at another size than it is shown at)
    vec2 at = (gl_FragCoord.xy - pp.origin) / pp.target;
    vec2 uv = at * 2.0 - 1.0;
    uv.y = -uv.y;
    vec3 rd = cameraRay(uv);
    if (pp.mode == 1u) {
        shadow(b, m, dims, at, rd);
        return;
    }
    vec3 ro = (unturn(b.rot, -b.pos.xyz) + b.com.xyz) / VOXEL_M;
    vec3 rl = nonzero(unturn(b.rot, rd));
    vec3 inv = 1.0 / rl;
    vec3 ta = -ro * inv, tb = (vec3(dims) - ro) * inv;
    vec3 tmn = min(ta, tb), tmx = max(ta, tb);
    float t0 = max(max(tmn.x, tmn.y), max(tmn.z, 0.0));
    float t1 = min(min(tmx.x, tmx.y), tmx.z);
    if (t1 <= t0) discard;
    int axis = tmn.x >= tmn.y && tmn.x >= tmn.z ? 0 : (tmn.y >= tmn.z ? 1 : 2);
    float tHit;
    ivec3 cell;
    uint mat;
    ivec2 ip = ivec2(at * pc.params.zw);
    float scene = imageLoad(tOut, ip).r;
    // Behind what the frame shows in this pixel, a body is hidden -
    // unless what the frame shows is water. That can only be where
    // liquid stands by the body (the simulation says so: BodyInst.more.z)
    // or the eye is itself under water. Elsewhere a pixel all of whose
    // body lies behind the frame is done with here, before its voxels
    // are walked and with nothing asked of the world: with ten blasts'
    // rubble and fallen trees in a forest those pixels, walked and asked
    // about, were 0.05 ms of a frame.
    bool dry = b.more.z < 0.5 && pc.light2.w < 0.5;
    if (dry && t0 > scene) discard;
    if (!marchBody(m, dims, ro, rl, inv, t0, b, axis, tHit, cell, mat, false)) discard;
    // Seen through water: the eye's ray is walked on from the surface
    // as far as the body. (Not bent at the surface as the frame's own
    // rays are: a body lying on the bed stands a little off where the
    // bed is drawn.)
    float wet = 0.0; // metres of water the body is seen through
    uint wetMat = 0u;
    if (tHit > scene) {
        if (dry) discard;
        float clearT = -1.0, clearLen;
        bool clearTop;
        // First only a step past the surface: is it water at all? Where
        // it is not, the body is behind it and that is that. (The walk
        // was made the whole way to the body for every such pixel - and
        // the frame's depth for a pixel is often that of a thing beside
        // it, a trunk the ray in fact slips past: for a fallen tree
        // lying among standing ones that was a walk through the forest
        // for most of its pixels.) Then, where it is water, all the way,
        // for what may lie between. (One walk written here, gone through
        // twice: written a second and a third time the pass was slower
        // for every pixel of every body, 0.07 ms of a frame.)
        float upTo = min(tHit, scene + 16.0);
        for (int k = 0; k < 2; k++) {
            Hit past = traceThrough(0u, pc.misc.y, pc.pos.xyz / VOXEL_M, rd, 0.0008, max(scene - 2.0, 0.0), upTo,
                                    VOXEL_M, clearT, clearLen, wetMat, clearTop);
            if (clearT < 0.0 || (past.valid && past.t < tHit - 0.5)) discard;
            if (upTo >= tHit) break;
            upTo = tHit;
        }
        wet = max(tHit - clearT, 0.0) * VOXEL_M;
    }
    gl_FragDepth = max(bodyDepth(tHit * VOXEL_M * dot(rd, pc.forward.xyz)), gl_FragCoord.z);

    vec3 radiance = bodyRadiance(b, vInst - pp.instanceBase, m, dims, ro, rl, axis, tHit, cell, mat, vSky,
                                 pc.pos.xyz / VOXEL_M + rd * tHit);
    vec3 col = aerialPerspective(radiance, rd, tHit * VOXEL_M);
    if (wet > 0.0) {
        // Under water: what reaches the eye of it is what the water lets
        // through on the way - the eye's way, and the sun's way down to
        // it, as deep as the eye's way goes down and as much longer as
        // the sun stands low - and the surface over it mirrors what it
        // mirrors at this angle (the frame's own pixel stands for that:
        // looked down on, it is nearly all the body; along the water,
        // nearly all the picture that was there).
        MaterialDef w = materials[wetMat];
        float deep = wet * abs(rd.y);
        vec3 through = exp(-w.absorb * (wet + deep / max(pc.sun.y, 0.25)));
        float f = w.f0 + (1.0 - w.f0) * pow(1.0 - clamp(-rd.y, 0.0, 1.0), 5.0);
        vec3 shown = fromDisplay(imageLoad(frameColor, ip).rgb);
        vec3 under = fromDisplay(tonemap(col * through));
        outColor = vec4(toDisplay(mix(under, shown, f)), 1.0);
        return;
    }
    outColor = vec4(tonemap(col), 1.0);
}
