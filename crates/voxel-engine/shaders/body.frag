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
// Not yet: its shadow on the world, its image in water, itself seen
// through water.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"
#include "atmo.glsl"
#include "svo.glsl"
#include "body_common.glsl"

// this frame's depths, along the ray, in voxels (resolve.comp)
layout(binding = 5, r32f) uniform readonly image2D tOut;

layout(push_constant) uniform Pass {
    vec2 target;
    vec2 origin;
} pp;

layout(location = 0) flat in uint vInst;
layout(location = 1) flat in float vFacing;
layout(location = 2) flat in float vSky;

layout(location = 0) out vec4 outColor;

// The first voxel of model `m` along a ray (grid coordinates, voxels;
// `inv` = 1 / rd) from `t0` on, which is inside the grid. `axis`: the one
// the ray last crossed a cell's side along (given for the first cell).
bool march(uint m, ivec3 dims, vec3 ro, vec3 rd, vec3 inv, float t0, inout int axis, out float tHit,
           out ivec3 cell) {
    cell = clamp(ivec3(floor(ro + rd * (t0 + 1e-3))), ivec3(0), dims - 1);
    ivec3 stp = ivec3(sign(rd));
    vec3 tNext = (vec3(cell) + max(vec3(stp), 0.0) - ro) * inv;
    vec3 tDelta = abs(inv);
    float t = t0;
    for (int i = 0; i < 200; i++) {
        if (modelVoxel(m, dims, cell) != 0u) {
            tHit = t;
            return true;
        }
        if (tNext.x < tNext.y && tNext.x < tNext.z) {
            t = tNext.x;
            tNext.x += tDelta.x;
            cell.x += stp.x;
            axis = 0;
        } else if (tNext.y < tNext.z) {
            t = tNext.y;
            tNext.y += tDelta.y;
            cell.y += stp.y;
            axis = 1;
        } else {
            t = tNext.z;
            tNext.z += tDelta.z;
            cell.z += stp.z;
            axis = 2;
        }
        if (any(lessThan(cell, ivec3(0))) || any(greaterThanEqual(cell, dims))) return false;
    }
    return false;
}

vec3 nonzero(vec3 d) {
    return mix(d, vec3(1e-7), lessThan(abs(d), vec3(1e-7)));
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
    if (!march(m, dims, ro, rl, inv, t0, axis, tHit, cell)) discard;
    float scene = imageLoad(tOut, ivec2(at * pc.params.zw)).r;
    if (tHit > scene) discard;
    gl_FragDepth = tHit / (tHit + 256.0);

    vec3 nl = vec3(0.0);
    nl[axis] = -sign(rl[axis]);
    vec3 n = turn(b.rot, nl);
    MaterialDef md = materials[modelVoxel(m, dims, cell)];
    // (a grain to each voxel, as the world's have: svo.glsl, voxelShade)
    uint vh = pcgHash(uint(cell.x) * 73856093u ^ uint(cell.y) * 19349663u ^ uint(cell.z) * 83492791u
                      ^ (m + 1u) * 2654435761u);
    float grain = float(vh & 0xFFFFu) * (1.0 / 65535.0) - 0.5;
    vec3 albedo = md.albedo * max(1.0 + md.variation * grain * 1.6, 0.2);

    // The sun: past the body's own voxels, here; past the world's, as
    // bodylight.comp found for the cell of the body's box this is in. (A
    // ray toward the sun from every pixel of a body, every frame, was
    // 1.6 ms of a frame with a heap of thirty in a forest clearing; the
    // world's own surfaces are not lit that way either.)
    float ndl = dot(n, pc.sun.xyz);
    float sunVis = 0.0;
    if (ndl > 0.0 && pc.sun.y > 0.0) {
        vec3 from = ro + rl * tHit + nl * 0.5;
        vec3 sl = nonzero(unturn(b.rot, pc.sun.xyz));
        bool own = false;
        if (all(greaterThanEqual(from, vec3(0.0))) && all(lessThan(from, vec3(dims)))) {
            int ax = 0;
            float ts;
            ivec3 cs;
            own = march(m, dims, from, sl, 1.0 / sl, 0.0, ax, ts, cs);
        }
        if (!own) {
            ivec3 lc = clamp(ivec3(floor(from / vec3(dims) * 8.0)), ivec3(0), ivec3(7));
            sunVis = float(bodyLight[uint(b.com.w) * LIGHT_WORDS + uint(lc.x + 8 * lc.y + 64 * lc.z)] & 1u);
        }
    }
    vec3 bounce = pc.ambDown.rgb * (1.0 - vSky) * 0.55;
    vec3 light = pc.sunColor.rgb * (max(ndl, 0.0) * sunVis) + skyAmbient(n) * vSky + bounce;
    vec3 col = aerialPerspective(albedo * light, rd, tHit * VOXEL_M);
    outColor = vec4(tonemap(col), 1.0);
}
