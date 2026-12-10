#version 460
// The gases laid over the finished frame: every pixel, every frame, from
// the picture gas.comp has just made of them - so that smoke is where the
// gas is now, in every pixel, whatever share of the frame was traced and
// however the eye moves.
//
// In each pixel the gas is cut at what the pixel shows: the depth the
// frame has for it (resolve.comp gives every pixel one every frame) or,
// where one is nearer, a body drawn over the frame before this. A trunk
// in front of a plume is crisp; one in it is veiled by what is in front
// of it.
//
// And where the gas is thick it is cubes anchored in the world - the
// smoke's voxels. A cube is there where the gas hides more than a
// drifting field of lumps asks at that place (weather.glsl, gasCubeIs);
// it is one colour - the gas's own, lit as much as the sun gets to it -
// shaded by the face the ray comes in by. The picture's rays have each
// found the first they meet (gas.comp); here a pixel is given the one
// its own ray meets, cut by the cube's own sides. Where it meets none
// the picture itself shows: a veil, about and between the cubes. The two
// meet without a step: a cube comes by degrees as the gas thickens past
// what is asked.
//
// Drawn with the frame's bodies behind it and its particles after it
// (gas.rs, `OverFrame`), a tile at a time (gas.vert).

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"
#include "atmo.glsl"
#include "weather.glsl"
#define GAS_LAYER_SET 1
#include "gaslayer.glsl"
#include "body_depth.glsl"

// This frame's depths, along the ray, in voxels (resolve.comp): what its
// own ray met, for a pixel traced this frame; for another, a guess from
// the frame's rays about it.
layout(binding = 5, r32f) uniform readonly image2D tOut;
// How far off the nearest thing is that each pixel's own rays have met,
// with a count in its low bits (resolve.comp, "sticky near depth";
// frame.glsl, nearDepth): once the eye has been at rest for a round of
// the pattern the frame is traced in, every pixel's own, and the same
// every frame.
layout(binding = 17, r32f) uniform readonly image2D tNear;
// this frame's picture, as it will be shown (resolve.comp)
layout(binding = 0, rgba16f) uniform readonly image2D frameColor;
// the depths of the bodies drawn over it (bodies.rs), a pixel of the
// image drawn to each
layout(set = 1, binding = 6) uniform sampler2D bodyDepths;

layout(push_constant) uniform Pass {
    vec2 target; // size of the frame as it is shown, on the image drawn to (px)
    vec2 origin; // ... and where on that image its corner is
    uint bodies; // 1: bodies were drawn this frame
    uint across; // (gas.vert)
} pp;

// rgb: what is added to what is there; a: how much of that is kept
layout(location = 0) out vec4 outColor;

// From light to what is shown, and back: the curve of atmo.glsl's
// tonemap() without its exposure - but for the last of it, a power of
// 1/2.2 there and a square root here. The two here undo one another
// exactly, which is what matters: what the gas is laid over comes back
// as it was where there is no gas; and how the gas blends with it is by
// a curve a shade off the picture's own. (With the picture's own power,
// nine pow() a pixel of gas.)
vec3 toDisplay(vec3 x) {
    return sqrt(clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0));
}

vec3 fromDisplay(vec3 c) {
    vec3 y = min(c * c, 0.998);
    vec3 A = 2.43 * y - 2.51, B = 0.59 * y - 0.03, C = 0.14 * y;
    return (-B - sqrt(max(B * B - 4.0 * A * C, 0.0))) / (2.0 * A);
}

// The pixels about `ip` that the frame's own rays went through this
// frame, in the pattern it is traced in: four of them (or fewer, twice
// over), as resolve.comp takes them for a pixel that was not traced.
// What the frame has for those pixels' depths is what their rays met.
ivec2[4] rays(ivec2 ip, ivec2 last) {
    ivec2 o1 = ivec2(-1, 0), o2 = ivec2(1, 0), o3 = ivec2(0, -1), o4 = ivec2(0, 1);
    int mode = traceMode();
    if (mode == 0) {
        o1 = o2 = o3 = o4 = ivec2(0);
    } else if (mode == 2) {
        bvec2 off = notEqual(uvec2(ip) & 1u, quadOffset());
        if (off.x && off.y) {
            o1 = ivec2(-1, -1); o2 = ivec2(1, -1); o3 = ivec2(-1, 1); o4 = ivec2(1, 1);
        } else if (off.x) {
            o3 = o1; o4 = o2;
        } else {
            o1 = o3; o2 = o4;
        }
    } else if (mode == 4) {
        ivec2 smp = (ip >> 2) * 4 + ivec2(blockOffset()) * 2 + ivec2(quadOffset()) - ip;
        ivec2 sd = ivec2(smp.x > 0 ? -4 : 4, smp.y > 0 ? -4 : 4);
        o1 = smp; o2 = smp + ivec2(sd.x, 0); o3 = smp + ivec2(0, sd.y); o4 = smp + sd;
    } else if (mode == 3) {
        ivec2 q = ip >> 1;
        ivec2 smp = q * 2 + ivec2(quadOffset()) - ip;
        if (((q.x + q.y) & 1) == int(quadParity())) {
            ivec2 sd = ivec2(smp.x > 0 ? -2 : 2, smp.y > 0 ? -2 : 2);
            o1 = smp; o2 = smp + sd; o3 = smp + ivec2(sd.x, -sd.y); o4 = smp + ivec2(-sd.x, sd.y);
        } else {
            o1 = smp + ivec2(-2, 0); o2 = smp + ivec2(2, 0); o3 = smp + ivec2(0, -2); o4 = smp + ivec2(0, 2);
        }
    }
    // (beyond the image's edge there is no ray: the one a period of the
    // pattern further in stands for it)
    ivec2 period = ivec2(mode >= 3 ? 4 : 2);
    ivec2 p[4] = ivec2[4](ip + o1, ip + o2, ip + o3, ip + o4);
    for (int i = 0; i < 4; i++) p[i] += period * (ivec2(lessThan(p[i], ivec2(0))) - ivec2(greaterThan(p[i], last)));
    return p;
}

// (what the picture says along this pixel's ray: gaslayer.glsl)
vec4 dep;   // where the gas lies
vec4 all;   // all of it: its light, and how much it hides
vec4 cubes; // the cube the pixel's ray meets, if any: its light, how much of it there is
vec4 front; // the veil before that cube
float tFace = 1e30; // how far off the cube is

// What the gas does to the pixel if what the pixel shows is `scene`
// metres along its ray: rgb = the light it adds, a = how much of what
// was there still shows. As much a cube's, with the veil that stands
// before the cubes over it, as there is of a cube nearer than that; for
// the rest the veil's.
vec4 over(float scene) {
    vec4 veil = all * gasNearer(dep, scene);
    float cube = tFace < scene ? cubes.a : 0.0;
    vec3 add = (1.0 - cube) * veil.rgb;
    if (cube > 0.0) add += cube * front.rgb + (1.0 - front.a) * cubes.rgb;
    return vec4(add, (1.0 - cube) * (1.0 - veil.a));
}

void main() {
    // (the frame may have been traced at another size than it is shown at)
    vec2 at = (gl_FragCoord.xy - pp.origin) / pp.target;
    dep = textureLod(gasWhere, at, 0.0);
    // (from under water the gases are beyond the water, with the sky:
    // shade.comp has laid them over what is seen through it)
    if (dep.b < 0.002 || pc.light2.w > 0.5) discard;
    vec4 whole = textureLod(gasWhole, at, 0.0);
    all = vec4(whole.rgb, dep.b);
    ivec2 ip = ivec2(at * pc.params.zw);
    vec2 uv = at * 2.0 - 1.0;
    uv.y = -uv.y;
    vec3 rd = cameraRay(uv);
    // How far off what the pixel shows is - and what the pixels about it
    // show. The depth the frame has for a pixel it did not trace this
    // frame is a guess from the frame's rays about it - the nearest of
    // them, as long as history bears it out - and at a sixteenth those
    // are four pixels apart: cut at that depth, every trunk in front of
    // smoke had a band four pixels wide round it with the trunk's depth
    // and the far ground's colour, unveiled - a rim of light, and one
    // that came and went as each pixel had its turn to be traced. (It is
    // what made "a puff shimmer round every tree" when the gases were
    // first drawn onto the finished frame.) So:
    //   With the eye at rest, a pixel is cut at the nearest its own rays
    // have met, as long as no more than three of them running have gone
    // past it: the same depth every frame; and the four pixels beside it
    // are looked at for an edge (below). (A depth carried there while
    // the eye was moving, and wrong, is gone by for a tenth of a second
    // at the most after the eye stops; a pixel on an edge, whose rays
    // fall now on the nearer thing and now past it, nearly always.
    // With "none gone past it", such pixels went by the one rule and
    // the other in turn: a pixel in 830 changing by more than 8/255 a
    // frame at rest, smoke standing still, for one in 2,900.)
    //   While the eye moves there is no such depth - what is kept of
    // them is carried along with what each belongs to, and lands where
    // it lands: cut by those, a tree in front of smoke was a comb of
    // smoke and of bright ground. Then the frame's own rays about the
    // pixel are gone by, whose depths are what they met: where they
    // agree, their depth; where they do not - the edge of something runs
    // between them - each of them as much as the pixel's colour is like
    // that ray's pixel's.
    // (That alone, at rest too: a different four rays every frame, and
    // in a tree's crown, where every pixel lies on some edge, a
    // different answer - with smoke that stood still, one pixel in 290
    // changed by more than 8/255 a frame, for one in 1,400 with no smoke
    // drawn and one in 2,900 as it is now.)
    float held = imageLoad(tNear, ip).r;
    bool rest = (floatBitsToUint(held) & NEAR_AGE_MASK) < 4u && pc.pos.xyz == pc.prevPos.xyz
        && pc.forward.xyz == pc.prevForward.xyz && pc.up.xyz == pc.prevUp.xyz;
    ivec2 last = ivec2(pc.params.zw) - 1;
    float scene = (rest ? nearDepth(held) : imageLoad(tOut, ip).r) * VOXEL_M;
    float nearest = scene, farthest = scene;
    ivec2 beside[4];
    vec4 around = vec4(scene);
    bool edged = false;
    // (Only where what the pixel shows stands in the gas or before it:
    // behind all of it, whatever runs by the pixel, it is veiled by all
    // of it. Most pixels of a plume are so, and are spared four reads.)
    if (gasNearer(dep, scene) < 0.99 || (dep.a > 0.0 && scene < 2000.0)) {
        if (rest) {
            beside = ivec2[4](ivec2(max(ip.x - 1, 0), ip.y), ivec2(min(ip.x + 1, last.x), ip.y),
                              ivec2(ip.x, max(ip.y - 1, 0)), ivec2(ip.x, min(ip.y + 1, last.y)));
            around = vec4(nearDepth(imageLoad(tNear, beside[0]).r), nearDepth(imageLoad(tNear, beside[1]).r),
                          nearDepth(imageLoad(tNear, beside[2]).r), nearDepth(imageLoad(tNear, beside[3]).r)) * VOXEL_M;
        } else {
            beside = rays(ip, last);
            around = vec4(imageLoad(tOut, beside[0]).r, imageLoad(tOut, beside[1]).r,
                          imageLoad(tOut, beside[2]).r, imageLoad(tOut, beside[3]).r) * VOXEL_M;
        }
        nearest = min(min(around.x, around.y), min(around.z, around.w));
        farthest = max(max(around.x, around.y), max(around.z, around.w));
        // (an edge runs by the pixel, as far as is known)
        edged = farthest > nearest * 1.03 + 0.1 && !(isTraced(uvec2(ip)) && !rest);
        nearest = min(nearest, scene);
        farthest = max(farthest, scene);
    }
    if (pp.bodies != 0u) {
        // (a body's own edge is drawn pixel by pixel: it is cut at as it
        // is)
        float z = texelFetch(bodyDepths, ivec2(gl_FragCoord.xy), 0).r;
        if (z < 1.0) {
            float body = bodyForward(z) / dot(rd, pc.forward.xyz);
            if (body < scene) {
                scene = farthest = body;
                edged = false;
            }
        }
    }
    if (!edged) farthest = scene;

    // The cube. Each of the four rays of the picture about this pixel
    // says which cube it met first: of those four cubes, the pixel shows
    // the nearest that its own ray meets - cut by the cube's own sides,
    // pixel by pixel. (A cube is twice as wide as those rays are apart,
    // at the least: the cube a pixel's ray would meet first is nearly
    // always one of them. Where it is none of them - a sliver of a cube
    // between two others - the veil shows.)
    cubes = vec4(0.0);
    front = vec4(0.0);
    if (dep.a > 0.0) {
        vec4 said = textureGather(gasWhere, at, 3);
        ivec2 size = textureSize(gasWhere, 0);
        ivec2 base = ivec2(floor(at * vec2(size) - 0.5));
        const ivec2 BESIDE[4] = ivec2[4](ivec2(0, 1), ivec2(1, 1), ivec2(1, 0), ivec2(0, 0));
        vec3 inv = 1.0 / (rd + vec3(equal(rd, vec3(0.0))) * 1e-9);
        vec3 pos = vec3(greaterThan(rd, vec3(0.0)));
        // (the eye's place in the cubes' lattice, which is the world's)
        vec3 anchor = pc.gasMore[0].xyz;
        float far = gasCubeFar();
        float best = farthest, edge = 0.0;
        int which = -1;
        vec3 corner = vec3(0.0), sides = vec3(0.0);
        for (int i = 0; i < 4; i++) {
            if (said[i] <= 0.0) continue;
            // the cube that ray met: the one the middle of its way
            // through it is in
            ivec2 ray = clamp(base + BESIDE[i], ivec2(0), size - 1);
            vec2 ruv = (vec2(ray) + 0.5) / vec2(size) * 2.0 - 1.0;
            vec3 c0;
            float s = gasCubeOf(anchor + cameraRay(vec2(ruv.x, -ruv.y)) * said[i], said[i], anchor, far, c0);
            // ... and where this pixel's ray goes through it, if it does
            vec3 lo = c0 - anchor;
            vec3 tn = (lo + (1.0 - pos) * s) * inv, tf = (lo + pos * s) * inv;
            float tIn = max(tn.x, max(tn.y, tn.z));
            if (tIn < min(tf.x, min(tf.y, tf.z)) && tIn < best) {
                best = tIn;
                which = i;
                edge = s;
                corner = c0;
                sides = tn;
            }
        }
        if (which >= 0) {
            // One colour to the cube - the gas's there, lit as much as
            // the sun gets to it - shaded by the face the ray comes in
            // by, as it lies to the sun and the sky; and each cube its
            // own shade, a little (the same wherever the eye is in the
            // lattice).
            vec4 of = texelFetch(gasCube, clamp(base + BESIDE[which], ivec2(0), size - 1), 0);
            int axis = sides.x >= sides.y && sides.x >= sides.z ? 0 : (sides.y >= sides.z ? 1 : 2);
            vec3 nrm = vec3(0.0);
            nrm[axis] = -sign(rd[axis]);
            ivec3 ci = ivec3(floor(mod(corner, 64.0) / edge + 0.5));
            uint h = pcgHash(uint(ci.x * 73856093 ^ ci.y * 19349663 ^ ci.z * 83492791) + uint(edge * 4.0));
            float shade = 0.93 + 0.14 * float(h & 255u) / 255.0;
            float sun = GAS_FACE.x + GAS_FACE.y * max(dot(nrm, pc.sun.xyz), 0.0) + 0.5 * pow(max(dot(rd, pc.sun.xyz), 0.0), 4.0);
            // (no cubes close to the eye: GAS_NEAR)
            cubes.a = gasCubeIsThere(of.a) * smoothstep(GAS_NEAR.x, GAS_NEAR.y, best / edge);
            cubes.rgb = cubes.a * of.rgb * gasLight(gasCubeLit(of.a), sun, skyAmbient(nrm) * 0.85) * shade;
            tFace = max(best, 0.0);
            // (haze between the eye and the cube, as on anything - where
            // there is enough air between to matter)
            if (tFace > 60.0 && cubes.a > 0.0) cubes.rgb = aerialPerspective(cubes.rgb / cubes.a, rd, tFace) * cubes.a;
            // (the veil before the cubes, as the rays about this pixel
            // that met one have it)
            front = textureLod(gasBefore, at, 0.0) / max(whole.a, 1e-3);
        }
    }

    // What the pixel shows of what was there, and the light the gas adds.
    vec3 was = imageLoad(frameColor, ip).rgb;
    vec4 laid = over(scene);
    if (edged && rest) {
        // A pixel on the edge of something, with gas between that and
        // what is behind it, is part the one and part the other - the
        // frame's edges are smoothed over its samples - and has the
        // depth of the nearer. Cut at that alone it keeps what it has of
        // the bright ground behind, unveiled. So it is veiled as what is
        // behind it is, as much as its colour says it is of that: by
        // where it lies between the pixel beside it that is nearest and
        // the one that is farthest.
        vec4 behind = over(farthest), before = over(nearest);
        if (abs(behind.a - before.a) > 0.02) {
            int n = around.x <= nearest ? 0 : around.y <= nearest ? 1 : around.z <= nearest ? 2 : around.w <= nearest ? 3 : -1;
            int f = around.x >= farthest ? 0 : around.y >= farthest ? 1 : around.z >= farthest ? 2 : around.w >= farthest ? 3 : -1;
            // (itself the nearest: what lies the other way from the
            // farthest is more of the same, and wholly so - and so for
            // the farthest)
            vec3 cn = imageLoad(frameColor, beside[n >= 0 ? n : (f ^ 1)]).rgb;
            vec3 cf = imageLoad(frameColor, beside[f >= 0 ? f : (n ^ 1)]).rgb;
            vec3 span = cn - cf;
            float len = dot(span, span);
            float share = len > 2e-3 ? clamp(dot(was - cf, span) / len, 0.0, 1.0) : float(scene < 0.5 * (nearest + farthest));
            laid = mix(behind, before, share);
        }
    } else if (edged) {
        laid = vec4(0.0);
        float sum = 0.0;
        for (int i = 0; i < 4; i++) {
            vec3 unlike = was - imageLoad(frameColor, beside[i]).rgb;
            float w = 1.0 / (dot(unlike, unlike) + 0.002);
            laid += w * w * over(around[i]);
            sum += w * w;
        }
        laid /= sum;
    }

    // Laid over the picture as it is shown: what was there is undone to
    // light, the gas laid over that, and the whole made a picture again.
    // What is put out is that, as what to add to the image and how much
    // of the image to keep - right for the frame's own colour, and near
    // enough for a body or a body's shadow drawn on it since.
    vec3 gas = toDisplay(laid.rgb * pc.sunColor.w);
    vec3 now = toDisplay(fromDisplay(was) * laid.a + laid.rgb * pc.sunColor.w);
    float kept = clamp(dot((now - gas) / max(was, vec3(0.02)), vec3(1.0 / 3.0)), 0.0, 1.0);
    outColor = vec4(max(now - kept * was, 0.0), kept);
}
