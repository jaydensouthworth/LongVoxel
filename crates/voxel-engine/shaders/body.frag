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
// Not yet: a body's shadow on another body, its image in water.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"
#include "atmo.glsl"
#include "svo.glsl"
#include "local_sample.glsl"
#include "body_common.glsl"

// this frame's depths, along the ray, in voxels (resolve.comp)
layout(binding = 5, r32f) uniform readonly image2D tOut;

// this frame's picture, as it will be shown (resolve.comp)
layout(binding = 0, rgba16f) uniform readonly image2D frameColor;

layout(push_constant) uniform Pass {
    vec2 target;
    vec2 origin;
    uint mode;
} pp;

layout(location = 0) flat in uint vInst;
layout(location = 1) flat in float vFacing;
layout(location = 2) flat in float vSky;

layout(location = 0) out vec4 outColor;
// (never nearer than the triangle it is a fragment of: so the depth test
// can be made before the fragment is worked out - body.vert)
layout(depth_greater) out float gl_FragDepth;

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

// As `march`, of a body that is one of the world's prefabs: through the
// prefab's own part of the world's tree, three levels of it - its blocks,
// their cells of four voxels, the voxels - and past whatever of it is
// not of the body (`cutAway`). `mat`: what the voxel is of.
bool marchPrefab(uint m, ivec3 dims, vec3 ro, vec3 rd, vec3 inv, float t0, BodyInst b, inout int axis,
                 out float tHit, out ivec3 cell, out uint mat) {
    uint head = 4u + (m - PREFAB_BASE) * 4u;
    uint off = prefabData[head];
    int B = int(prefabData[0]);
    ivec3 bd = dims / B;
    ivec3 stp = ivec3(sign(rd));
    vec3 ahead = max(vec3(stp), 0.0);
    float t = t0;
    ivec3 bc = clamp(ivec3(floor((ro + rd * (t0 + 1e-3)) / float(B))), ivec3(0), bd - 1);
    for (int i = 0; i < 160; i++) {
        vec3 bo = vec3(bc * B);
        // (where the ray leaves this block, by each axis)
        vec3 tb = (bo + ahead * float(B) - ro) * inv;
        uint r = off + uint(bc.x + bd.x * (bc.y + bd.y * bc.z)) * 4u;
        uvec2 bm = uvec2(prefabData[r], prefabData[r + 1u]);
        uint bbase = prefabData[r + 2u];
        bool bh = (prefabData[r + 3u] & META_HOMOG) != 0u;
        if (bh || (bm.x | bm.y) != 0u) {
            float tc = t;
            int axc = axis;
            ivec3 cc = clamp(ivec3(floor((ro + rd * (tc + 1e-3) - bo) * 0.25)), ivec3(0), ivec3(3));
            for (int j = 0; j < 12; j++) {
                vec3 co = bo + vec3(cc) * 4.0;
                vec3 tcn = (co + ahead * 4.0 - ro) * inv;
                uint cb = uint(cc.x + 4 * cc.y + 16 * cc.z);
                if (bh || maskHas(bm, cb)) {
                    // (a cell of four: a leaf of voxels, or all of one thing)
                    bool ch = bh;
                    uint cbase = bbase;
                    uvec2 cm = uvec2(0xFFFFFFFFu);
                    if (!bh) {
                        Node n = nodes[bbase + popBelow(bm, cb)];
                        ch = (n.meta & META_HOMOG) != 0u;
                        cbase = n.base;
                        cm = n.mask;
                    }
                    if (b.more.y > 0.5) {
                        // A thing that is moving is taken a cell of four
                        // at a time: a tree coming down is a model walked
                        // through over a large part of the picture, most
                        // of the walk between its needles, and for the
                        // two seconds it falls no one can tell a voxel
                        // of it from the next. (Eight of them falling
                        // were 0.27 ms of a frame.)
                        ivec3 at = ivec3(co) + 2;
                        if (!cutAway(b, at)) {
                            tHit = tc;
                            axis = axc;
                            cell = at;
                            if (ch) {
                                mat = cbase;
                            } else {
                                mat = (mats[cbase >> 2] >> ((cbase & 3u) * 8u)) & 0xFFu;
                            }
                            return true;
                        }
                    }
                    float tv = tc;
                    int axv = axc;
                    ivec3 vc = clamp(ivec3(floor(ro + rd * (tv + 1e-3) - co)), ivec3(0), ivec3(3));
                    for (int k = 0; k < 12; k++) {
                        uint vb = uint(vc.x + 4 * vc.y + 16 * vc.z);
                        if (ch || maskHas(cm, vb)) {
                            ivec3 at = ivec3(co) + vc;
                            if (!cutAway(b, at)) {
                                tHit = tv;
                                axis = axv;
                                cell = at;
                                if (ch) {
                                    mat = cbase;
                                } else {
                                    uint mi = cbase + popBelow(cm, vb);
                                    mat = (mats[mi >> 2] >> ((mi & 3u) * 8u)) & 0xFFu;
                                }
                                return true;
                            }
                        }
                        vec3 tvn = (co + vec3(vc) + ahead - ro) * inv;
                        if (tvn.x < tvn.y && tvn.x < tvn.z) {
                            tv = tvn.x;
                            vc.x += stp.x;
                            axv = 0;
                        } else if (tvn.y < tvn.z) {
                            tv = tvn.y;
                            vc.y += stp.y;
                            axv = 1;
                        } else {
                            tv = tvn.z;
                            vc.z += stp.z;
                            axv = 2;
                        }
                        if (any(lessThan(vc, ivec3(0))) || any(greaterThan(vc, ivec3(3)))) break;
                    }
                }
                if (tcn.x < tcn.y && tcn.x < tcn.z) {
                    tc = tcn.x;
                    cc.x += stp.x;
                    axc = 0;
                } else if (tcn.y < tcn.z) {
                    tc = tcn.y;
                    cc.y += stp.y;
                    axc = 1;
                } else {
                    tc = tcn.z;
                    cc.z += stp.z;
                    axc = 2;
                }
                if (any(lessThan(cc, ivec3(0))) || any(greaterThan(cc, ivec3(3)))) break;
            }
        }
        if (tb.x < tb.y && tb.x < tb.z) {
            t = tb.x;
            bc.x += stp.x;
            axis = 0;
        } else if (tb.y < tb.z) {
            t = tb.y;
            bc.y += stp.y;
            axis = 1;
        } else {
            t = tb.z;
            bc.z += stp.z;
            axis = 2;
        }
        if (any(lessThan(bc, ivec3(0))) || any(greaterThanEqual(bc, bd))) return false;
    }
    return false;
}

// The first voxel of a body along a ray, whatever kind of model it has,
// and what it is of.
bool marchBody(uint m, ivec3 dims, vec3 ro, vec3 rd, vec3 inv, float t0, BodyInst b, inout int axis,
               out float tHit, out ivec3 cell, out uint mat) {
    if (m >= PREFAB_BASE) return marchPrefab(m, dims, ro, rd, inv, t0, b, axis, tHit, cell, mat);
    bool hit = march(m, dims, ro, rd, inv, t0, axis, tHit, cell);
    mat = hit ? modelVoxel(m, dims, cell) : 0u;
    return hit;
}

vec3 nonzero(vec3 d) {
    return mix(d, vec3(1e-7), lessThan(abs(d), vec3(1e-7)));
}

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
    if (!marchBody(m, dims, from, sl, inv, t0, b, axis, tHit, hit, hitMat)) discard;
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
    if (!marchBody(m, dims, ro, rl, inv, t0, b, axis, tHit, cell, mat)) discard;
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

    vec3 nl = vec3(0.0);
    nl[axis] = -sign(rl[axis]);
    vec3 n = turn(b.rot, nl);
    MaterialDef md = materials[mat];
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
    // (leaves, as the world's are lit - shade.comp: light wraps round
    // them and leaks through from behind, they pass some of it on to
    // what they shade, and they are not shaded voxel by voxel by the
    // rest of their own crown, which the world lights as a medium. A
    // tree come down as a body was half as bright as those standing
    // round it.)
    bool leaf = (md.flags & MAT_FOLIAGE) != 0u;
    float diff = leaf ? clamp((ndl + 0.45) / 1.45, 0.0, 1.0) + 0.22 * max(-ndl, 0.0) : max(ndl, 0.0);
    float sunVis = 0.0;
    if ((leaf || ndl > 0.0) && pc.sun.y > 0.0) {
        vec3 from = ro + rl * tHit + nl * 0.5;
        vec3 sl = nonzero(unturn(b.rot, pc.sun.xyz));
        bool own = false;
        if (!leaf && all(greaterThanEqual(from, vec3(0.0))) && all(lessThan(from, vec3(dims)))) {
            int ax = 0;
            float ts;
            ivec3 cs;
            uint ms;
            own = marchBody(m, dims, from, sl, 1.0 / sl, 0.0, b, ax, ts, cs, ms);
        }
        if (!own) {
            ivec3 lc = clamp(ivec3(floor(from / vec3(dims) * 8.0)), ivec3(0), ivec3(7));
            sunVis = float(bodyLight[uint(b.com.w) * LIGHT_WORDS + lightCell(dims, lc)] & 1u);
        }
    }
    float skyVis = vSky;
    if (leaf) {
        sunVis = 0.8 * sunVis + (1.0 - 0.8 * sunVis) * 0.07;
        skyVis += (1.0 - skyVis) * 0.22;
    }
    vec3 bounce = pc.ambDown.rgb * (1.0 - skyVis) * 0.55;
    vec3 light = pc.sunColor.rgb * (diff * sunVis) + skyAmbient(n) * skyVis + bounce;
    if (pc.localLights.x > 0u)
        light += sampleLocalLights(pc.pos.xyz / VOXEL_M + rd * tHit, n, n, 1., false, leaf);
    vec3 radiance = albedo * light;
    if (md.emission > 0.) radiance += emittedRadiance(md.albedo, md.emission);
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
