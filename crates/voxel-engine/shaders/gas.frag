#version 460
// A puff of gas, drawn as voxels: the simulation has how much of it there
// is in each cell of a coarse grid (voxel-sim, gas.rs); what is drawn is
// finer cubes - a quarter of a cell at most, coarser the farther off, as
// the world's own detail is - each of which is there or is not. How much
// gas there is at a cube (the grid's cells, read smoothly from one to the
// next) decides how likely it is to be there, and a number that belongs
// to the cube's place in the world decides whether it is: thick smoke is
// a mass of cubes, thin smoke a few, and where it thins the cubes go out
// one by one. No big squares and no soft fog - the picture's grain is
// the voxel.
//
// The eye's ray through a pixel is walked through the cubes as far as
// what the frame's rays found there. Each cube it meets takes some of
// what shows through from behind and gives light of its own: the sun's,
// as much as gets to it through the rest of the puff and falls on the
// face the ray came in by, and the sky's.
//
// Drawn onto the finished frame, every pixel every frame: a puff changes
// thirty times a second, and nothing of it is carried over from frames
// before.
//
// Not yet: the world's shadow on a puff, a puff's on the world, its
// image in water; and a body in front of a puff is behind it.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"
#include "atmo.glsl"
#include "svo.glsl"

// this frame's depths, along the ray, in voxels (resolve.comp)
layout(binding = 5, r32f) uniform readonly image2D tOut;

// The puffs' grids, side by side along x. Of each cell: r = the square
// root of its density (of what a full byte stands for), g = how much of
// the sun's light reaches it, b = whether it or a cell beside it holds
// any. Read cell by cell, and smoothly from cell to cell.
layout(set = 1, binding = 0) uniform sampler3D gasVol;
layout(set = 1, binding = 1) uniform sampler3D gasSmooth;

layout(push_constant) uniform Pass {
    vec4 lo;     // xyz = the grid's low corner from the eye (m), w = a cell's edge (m)
    vec4 colour; // rgb = what colour it is, a = how much a metre of it at density 1 hides
    vec4 from;   // xyz = the first cell to look at, w = which grid of the image
    vec4 upto;   // xyz = one past the last, w = the density a full byte stands for
    vec4 target; // xy = the size of what is drawn to, zw = its corner
    vec4 more;   // x = cubes to a cell's edge, yzw = where the grid's corner is in the world, in cubes
} pp;

layout(location = 0) out vec4 outColor;

const vec3 GAS_GRID = vec3(48.0, 40.0, 48.0);
const float GAS_SLOTS = 4.0;
// What a cube takes of what is behind it, as an exponent: enough that a
// cube is a thing seen, not a tint.
const float TAU = 0.75;

uint hashCell(ivec3 c) {
    uint v = uint(c.x * 73856093 ^ c.y * 19349663 ^ c.z * 83492791);
    v = v * 747796405u + 2891336453u;
    v = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (v >> 22u) ^ v;
}

int least(vec3 v) {
    return v.x <= v.y && v.x <= v.z ? 0 : (v.y <= v.z ? 1 : 2);
}

// The ray through this pixel, and the puff it is walked through.
vec3 rd, inv, pos, g0, gd;
float cell, sub, vox;
ivec3 n0, n1, v0, v1, world;
int slot;
float ahead;

// Walk the ray on from `t` as far as `tTo` through the puff's cubes.
// Each cube that is there takes some of what shows through from behind
// and gives its light - or, if this is only to `find` the next one, the
// walk stops at it (true). `side`: the side of a cube the ray last came
// in by.
bool walk(inout float t, float tTo, bool find, inout float through, inout vec3 mine, inout float first,
          inout int side) {
    float eps = 1e-3 * vox;
    for (int k = 0; k < 360 && t < tTo && through > 0.03; k++) {
        vec3 p = g0 + gd * t;
        ivec3 ci = clamp(ivec3(floor(p)), n0, n1);
        if (texelFetch(gasVol, ivec3(int(GAS_GRID.x) * slot + ci.x, ci.y, ci.z), 0).b == 0.0) {
            // (none in this cell or beside it: on to the next)
            vec3 tx = ((vec3(ci) + pos) * cell + pp.lo.xyz) * inv;
            side = least(tx);
            t = max(tx[side], t) + eps;
            continue;
        }
        ivec3 vi = clamp(ivec3(floor(p * sub)), v0, v1);
        vec3 tx = ((vec3(vi) + pos) * vox + pp.lo.xyz) * inv;
        int out_ = least(tx);
        // how much gas there is at the cube's middle
        vec3 c = (vec3(vi) + 0.5) / sub;
        vec3 uvw = vec3((GAS_GRID.x * float(slot) + clamp(c.x, 0.5, GAS_GRID.x - 0.5)) / (GAS_GRID.x * GAS_SLOTS),
                        c.y / GAS_GRID.y, c.z / GAS_GRID.z);
        vec2 v = textureLod(gasSmooth, uvw, 0.0).rg;
        float rho = v.r * v.r * pp.upto.w;
        // ... and so how likely the cube is to be there
        float likely = pp.colour.a * rho * vox / TAU;
        uint h = hashCell(vi + world);
        if (float(h & 0xFFFFu) < likely * 65535.0) {
            if (find) return true;
            float takes = 1.0 - exp(-TAU * max(likely, 1.0));
            vec3 n = vec3(0.0);
            n[side] = -sign(rd[side]);
            float sun = v.g * (0.36 + 0.5 * max(dot(n, pc.sun.xyz), 0.0) + 0.8 * ahead);
            vec3 light = pc.sunColor.rgb * sun + skyAmbient(n) * 0.85;
            // (each cube its own shade, a little)
            float shade = 0.9 + 0.2 * float((h >> 16u) & 255u) / 255.0;
            mine += through * takes * pp.colour.rgb * light * shade;
            through *= 1.0 - takes;
            if (first < 0.0) first = t;
        }
        side = out_;
        t = max(tx[out_], t) + eps;
    }
    return false;
}

void main() {
    // (the frame may have been traced at another size than it is shown at)
    vec2 at = (gl_FragCoord.xy - pp.target.zw) / pp.target.xy;
    vec2 uv = at * 2.0 - 1.0;
    uv.y = -uv.y;
    rd = cameraRay(uv);
    // (diagnostic: fewer than no cubes to a cell says the frame's depth
    // is to be taken as it comes - LV_GAS_NO_EDGE)
    cell = pp.lo.w;
    sub = abs(pp.more.x);
    vox = cell / sub;
    // the box of the cells to look at
    vec3 lo = pp.lo.xyz + pp.from.xyz * cell, hi = pp.lo.xyz + pp.upto.xyz * cell;
    inv = 1.0 / (rd + vec3(equal(rd, vec3(0.0))) * 1e-9);
    vec3 ta = lo * inv, tb = hi * inv;
    vec3 tn = min(ta, tb), tf = max(ta, tb);
    float t0 = max(max(tn.x, tn.y), max(tn.z, 0.0));
    float tEnd = min(min(tf.x, tf.y), tf.z);
    if (tEnd <= t0) discard;

    // How far the ray goes: to what the frame found in this pixel. But
    // the frame's depth for a pixel it did not trace this frame is a
    // guess from the pixels about it that it did - the nearest of four,
    // and which four changes every frame. That is good enough to find a
    // pixel's history by; a puff cut off at it flickers wherever depths
    // differ from pixel to pixel: round every tree. (0.11% of the
    // picture changed by more than 8/255 from frame to frame, camera and
    // smoke both still, for 0.017% without the smoke; with the puff cut
    // off half at the nearest and half at the farthest of the nine
    // depths about a pixel, 0.165% - those change oftener still.) So
    // where the depths about this pixel differ, and the ray meets a cube
    // of the puff between the nearest and the farthest of them, the
    // world is asked: this pixel's own ray is walked through it between
    // the two. The same answer every frame: 0.034%. (Asked of every
    // pixel the puff's box covers, the walks were 1.3 ms of a frame with
    // a blast's smoke in a twentieth of the picture - and asked in the
    // middle of the walk through the cubes, more.)
    ivec2 ip = ivec2(at * pc.params.zw);
    ivec2 last = ivec2(pc.params.zw) - 1;
    float own = imageLoad(tOut, ip).r;
    float near = own, far = own;
    for (int k = 0; k < 9; k++) {
        if (k == 4) continue;
        float d = imageLoad(tOut, clamp(ip + ivec2(k % 3 - 1, k / 3 - 1), ivec2(0), last)).r;
        near = min(near, d);
        far = max(far, d);
    }
    bool doubt = pp.more.x > 0.0 && far - near > 0.03 * near + 2.0 && tEnd > near * VOXEL_M && t0 < far * VOXEL_M;
    float t1 = min(tEnd, (doubt ? far : own) * VOXEL_M);
    if (t1 <= t0) discard;

    g0 = -pp.lo.xyz / cell;
    gd = rd / cell; // the ray, in cells
    n0 = ivec3(pp.from.xyz);
    n1 = ivec3(pp.upto.xyz) - 1;
    v0 = n0 * int(sub);
    v1 = (n1 + 1) * int(sub) - 1;
    world = ivec3(pp.more.yzw);
    slot = int(pp.from.w);
    pos = vec3(greaterThan(rd, vec3(0.0)));
    // (towards the sun its thin parts are bright)
    ahead = pow(max(dot(rd, pc.sun.xyz), 0.0), 4.0);
    float t = t0 + 1e-3 * vox;
    float through = 1.0;   // how much still shows through
    vec3 mine = vec3(0.0); // the puff's light gathered so far
    float first = -1.0;
    int side = least(-tn);
    if (doubt) {
        // as far as is sure; then on to the next cube, if there is one,
        // and only then the world's word for where the pixel's ray ends
        walk(t, min(t1, near * VOXEL_M), false, through, mine, first, side);
        float t2 = t;
        int side2 = side;
        float f2 = first;
        if (through > 0.03 && walk(t2, t1, true, through, mine, f2, side2)) {
            float clearT, clearLen;
            uint wetMat;
            bool clearTop;
            // (Only a little way on from the nearest thing about this
            // pixel - four metres: is the pixel on that thing, or past
            // it? If past, what it shows is taken to be the farthest.
            // Walked all the way to the farthest, a ray that slips past
            // a tree goes on through a forest's worth of boughs: 3.7 ms
            // of a frame with a blast's smoke among trees, for 1.9 ms
            // walked eight metres.)
            float from = max(near - 2.0, 0.0);
            float most = min(min(far * 1.02 + 4.0, tEnd / VOXEL_M + 4.0), from + 64.0);
            Hit w = traceThrough(0u, pc.misc.y, pc.pos.xyz / VOXEL_M, rd, 0.0008, from, most, VOXEL_M, clearT,
                                 clearLen, wetMat, clearTop);
            float d = w.valid ? w.t : 1e30;
            // (water is where a puff ends, not what is under it)
            if (clearT >= 0.0) d = min(d, clearT);
            t1 = min(t1, d * VOXEL_M);
        } else {
            t1 = t;
        }
    }
    walk(t, t1, false, through, mine, first, side);
    if (first < 0.0) discard;
    float got = 1.0 - through;
    if (got <= 0.0) discard;
    // (haze between the eye and the puff, as on anything)
    vec3 col = aerialPerspective(mine / got, rd, first);
    outColor = vec4(tonemap(col) * got, got);
}
