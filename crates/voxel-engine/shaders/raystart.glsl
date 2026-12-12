// Where a ray through a pixel may start: the conservative start depth from
// the beam pre-pass and, when history allows, the temporal start. Shared by
// the tile scheduler and the hole scheduler. Requires frame.glsl and
// depthpyr.glsl.

layout(binding = 18, r32f) uniform readonly image2D tNearPrev;
layout(std430, binding = 3) readonly buffer Beam { float emptyRadius; };
layout(std430, binding = 15) readonly buffer DepthPyr { float pyr[]; };

struct RayEntry {
    uint pix;     // x | y << 16, or 0xFFFFFFFF for an empty slot
    float tStart; // near-voxel units
    float tGap0;  // known-empty stretch to skip: from here ...
    float tGap1;  // ... to here (tGap0 >= 1e30: none)
};
layout(std430, binding = 16) writeonly buffer RayList { RayEntry rays[]; };

// The trace pass is two passes: the walk every ray takes, and the two
// walks of a ray that can come to leaves whose voxels sway - for what
// stands still, and for the voxels the wind moves (svo.glsl). Rays
// are divided by the tile - 32x32 traced pixels, as the scheduler lays
// them out: `tilePass` says for each tile which pass traces it (0: the
// plain walk; 1: the sway walk), `tileCount` how many each has.
//
// The plain pass is told nothing of this. A ray that is the sway pass's
// is written into the second copy of the list (swayBase()), and the
// plain pass finds an empty entry where it would have been - as it
// always has at the list's ragged edges. (Asking, in the plain pass,
// whose each tile is - one read and one test a ray, before its walk -
// cost that pass 5%: 1.63 ms against 1.55.)
// (tilePass also says, by its second bit, that the plain pass's copy
// still holds rays for a tile that is now the sway pass's: the scheduler
// empties them. Once: after that they stay empty until the tile is the
// plain pass's again. Emptying them every frame cost the scheduler as
// much again as writing the rays.)
layout(std430, binding = 32) buffer Tiles {
    uint tileCount[4];
    uint tilePass[];
};

// Can a ray through pixel `px` come to leaves that sway? (For a ray
// traced out of turn; the tiles are divided by the same rule in
// depthpyr.comp.)
bool swayNear(vec2 px) {
    if (pc.wind.z <= 0.0 || pc.misc.x < 1.5) return false;
    ivec2 s = pyrSize(5);
    ivec2 b = clamp(ivec2(px) >> 5, ivec2(0), s - 1);
    return pyr[pyrOffset(5, true) + b.y * s.x + b.x] < pc.wind2.x * 1.15 + 32.0;
}

// `wide`: the ray is one that can come to voxels the wind moves. They
// slide a fraction of a pixel a frame, camera at rest or not: such a
// ray's start is worked out from what the pixels around it saw, always.
void rayStart(uvec2 pix, uvec2 res, bool wide, out float tStart, out float tGap0, out float tGap1) {
    tStart = 0.0;
    tGap0 = 1e30;
    tGap1 = 1e30;
    vec3 dir = pixelRay(pix);

    // With the camera at rest, a ray's start comes from its own pixel's
    // history - once that holds the nearest depth any ray of the pixel
    // can return, which it does after one jitter cycle of rays that
    // started nowhere. The tiles take that cycle in turns, an eighth of
    // them at a time (all at once was a frame of twice the length, every
    // time the camera stopped); a tile whose turn has not come goes on
    // as if the camera were moving, from what the pixels around saw.
    // 0: not yet; 1: this cycle; 2: done. (The tile is the scheduler's:
    // 32x32 traced pixels, whole groups of rays.)
    int rest = 0;
    if (pc.light2.y > 0.5 && !wide) {
        uvec2 tile = uvec2(gbufCell(pix)) >> 5;
        float turn = pc.light2.z - float(pcgHash(tile.x + tile.y * 4099u) & 7u);
        rest = turn >= 1.0 ? 2 : (turn >= 0.0 ? 1 : 0);
    }

    float fwd = dot(dir, pc.prevForward.xyz);
    if (pc.misc.x > 0.5 && fwd > 1e-3 && rest != 1) {
        // where this ray's direction was on screen last frame
        vec2 pp = (vec2(dot(dir, pc.prevRight.xyz) / (fwd * pc.params.x * pc.params.y),
                        -dot(dir, pc.prevUp.xyz) / (fwd * pc.params.x)) * 0.5 + 0.5)
            * vec2(res);
        float rB = min(min(pp.x, float(res.x) - pp.x), min(pp.y, float(res.y) - pp.y));

        // Temporal start: begin the ray at the depth earlier rays
        // returned here instead of re-walking everything in front.
        //
        // It must never start beyond something the ray could hit. What
        // last frame's depth gives is known-empty space: every point in
        // front of the surface a pixel saw. A point of this ray at
        // depth d was, last frame, on screen at a place that depends
        // only on d - the ray's direction as it was then for a point
        // infinitely far away, sliding along one straight line (the
        // epipolar line) as the point comes nearer, by a distance
        // (parallax, in pixels) inversely proportional to its depth.
        // So the ray may skip ahead to the first of its points that,
        // seen from last frame's camera, was not in front of the
        // surface recorded where it then appeared.
        //
        // The line is walked a pixel at a time, three pixels wide (what
        // a pixel recorded lies within a pixel and a half of where its
        // content really was: its footprint, plus the jitter of the
        // rays that saw it). A step whose surface lies beyond the
        // ray's farthest point in it was open space; otherwise the ray
        // may start at its nearest point in the step or just before
        // that surface, whichever is deeper. How far up the line to
        // walk is bounded first by one coarse read: nothing can have
        // come from farther than the nearest depth anywhere around
        // allows. Anything off screen is at least the camera's
        // clearance away, which bounds its parallax too.
        //
        // The search is along the one direction content can have come
        // from - not, as a window would have it, in every direction at
        // once, which puts a costly halo around each silhouette as
        // soon as the camera moves.
        // History can speak for this ray only if the ray's direction was on
        // screen last frame (with room for the 3x3 around it). A ray that
        // has just swung into view has none: reading the nearest edge
        // pixel instead would start it wherever that pixel's surface is,
        // which may well be beyond what this ray should hit - and a ray
        // started beyond the terrain reports sky, which then becomes the
        // history of everything that follows.
        if (pc.light.w > 0.5 && rB <= 1.5) {
            tStart = max(tStart, max(pc.tops.w - pc.tops.z, 0.0) - 2.5);
        }
        if (pc.light.w > 0.5 && rB > 1.5) {
            float travel = pc.tops.z;
            float clearance = max(pc.tops.w - travel, 0.0);
            ivec2 hi = ivec2(res) - 1;
            #define NEAR_AT(p) nearDepth(imageLoad(tNearPrev, clamp(p, ivec2(0), hi)).r)
            float cand;
            float gapFrom = 0.0; // > 0: the ray's first stretch is not vouched for
            bool have = true;
            if (rest == 2) {
                // The camera is exactly at rest: this pixel's own
                // history is the nearest depth any of its rays can
                // return (see resolve.comp).
                cand = NEAR_AT(ivec2(pix)) * 0.996 - 2.5;
            } else {
                // parallax of a near point on this ray: fixes the
                // line's direction and the scale G = parallax x depth
                vec3 dv = (pc.pos.xyz - pc.prevPos.xyz) / VOXEL_M;
                float c0 = dot(dv, pc.prevForward.xyz);
                float d1 = max(clearance, 16.0);
                vec3 v1 = dv + dir * d1;
                float f1 = dot(v1, pc.prevForward.xyz);
                vec2 off = vec2(0.0);
                if (f1 > 1e-3 && travel > 0.0) {
                    off = (vec2(dot(v1, pc.prevRight.xyz) / (f1 * pc.params.x * pc.params.y),
                                -dot(v1, pc.prevUp.xyz) / (f1 * pc.params.x)) * 0.5 + 0.5)
                        * vec2(res) - pp;
                }
                float par1 = length(off);
                vec2 u = par1 > 1e-4 ? off / par1 : vec2(0.0);
                float G = par1 > 1e-4 ? par1 * f1 : 0.0;
                have = f1 > 1e-3;
                // depth along this ray of the point with parallax s
                #define DEPTH_AT(s) ((G / (s) - c0) / fwd)

                // parallax under a pixel: around where the ray pointed
                ivec2 ip = ivec2(pp);
                float m = 1e30;
                for (int dy = -1; dy <= 1; dy++) {
                    for (int dx = -1; dx <= 1; dx++) {
                        m = min(m, NEAR_AT(ip + ivec2(dx, dy)));
                    }
                }
                if (traceMode() == 4) {
                    // With one pixel in sixteen traced, what the pixels
                    // around hold is mostly guessed from samples four
                    // pixels apart: a thin thing known at one pixel is
                    // not known a pixel and a half away. The nearest
                    // depth of the 16x16 block this one is in (the
                    // finest level the pyramid has) stands in for the
                    // nine pixels.
                    ivec2 s4 = pyrSize(4);
                    ivec2 b4 = clamp(ip >> 4, ivec2(0), s4 - 1);
                    m = min(m, pyr[pyrOffset(4, false) + b4.y * s4.x + b4.x]);
                }
                // (a surface recorded up to a pixel and a half from where
                // the ray pointed may be one this ray meets with up to
                // three pixels of parallax: no later than that depth)
                cand = max(m * 0.996 - travel - 2.5, G > 0.0 ? DEPTH_AT(3.0) : 0.0);

                if (G > 0.0) {
                    // How much of the line history can speak for: up
                    // to the screen's edge. And how much of it matters:
                    // up to the parallax of the nearest thing there can
                    // be (at least the clearance away, never nearer
                    // than a voxel).
                    vec2 toEdge = mix(pp, vec2(res) - pp, greaterThan(u, vec2(0.0)))
                        / max(abs(u), vec2(1e-6));
                    float sEdge = max(min(toEdge.x, toEdge.y) - 1.5, 0.0);
                    float sMax = G / max(fwd * max(clearance, 1.0) + c0, 0.25);
                    float sKnown = min(min(sMax, sEdge), 768.0);
                    if (sKnown > 1.0) {
                        // the first 24 px a pixel at a time, three wide;
                        // one coarse read first says how far that walk
                        // need go (nothing nearer than the nearest
                        // depth around can be in the way)
                        float sFine = min(sKnown, 24.0);
                        ivec2 sz = pyrSize(5);
                        ivec2 b = clamp(ivec2(pp + u * 12.0) >> 5, ivec2(0), sz - 1);
                        float mNear = pyr[pyrOffset(5, true) + b.y * sz.x + b.x] * 0.996 - 2.5;
                        float sLoc = min(sFine, G / max(fwd * max(mNear - travel, 1.0) + c0, 0.25));
                        int steps = int(ceil(sLoc - 1.0));
                        vec2 nrm = vec2(-u.y, u.x);
                        for (int i = 0; i < steps; i++) {
                            float s0 = 1.0 + float(i); // this step: parallax s0 .. s0 + 1
                            vec2 c = pp + u * (s0 + 0.5);
                            float ms = min(NEAR_AT(ivec2(c)),
                                           min(NEAR_AT(ivec2(c + nrm)), NEAR_AT(ivec2(c - nrm))))
                                * 0.996 - 2.5;
                            // What is recorded here may belong a pixel
                            // and a half further up or down the line, just
                            // as it may to either side of it: the step
                            // answers for that much more of the ray.
                            if (s0 > 1.75 && DEPTH_AT(s0 - 1.5) + travel < ms) continue; // open space
                            cand = min(cand, max(DEPTH_AT(s0 + 2.5), ms - travel));
                        }
                        // beyond that, in bands of doubling length, each
                        // one read of a pyramid level wide enough to
                        // cover it (level l reaches 2^l px around)
                        for (int l = 4; l <= PYR_LEVELS; l++) {
                            float s0 = 24.0 * float(1 << (l - 4));
                            if (s0 >= sKnown) break;
                            ivec2 sl = pyrSize(l);
                            ivec2 bl = clamp(ivec2(pp + u * (1.5 * s0)) >> l, ivec2(0), sl - 1);
                            float ml = pyr[pyrOffset(l, true) + bl.y * sl.x + bl.x] * 0.996 - 2.5;
                            if (DEPTH_AT(s0 - 1.5) + travel < ml) continue;
                            cand = min(cand, max(DEPTH_AT(2.0 * s0 + 1.5), ml - travel));
                        }
                    }
                    // Nearer than history reaches - content that was
                    // off screen, or closer than anything on record -
                    // the ray is on its own: it traces that stretch,
                    // and only then skips ahead.
                    if (sKnown < sMax) gapFrom = max(DEPTH_AT(max(sKnown, 0.5)), 0.0);
                }
                #undef DEPTH_AT
            }
            #undef NEAR_AT
            if (have && gapFrom > 0.0) {
                tStart = max(tStart, clearance - 2.5);
                if (cand > gapFrom + 8.0 && gapFrom > tStart) {
                    tGap0 = gapFrom;
                    tGap1 = cand;
                }
            } else if (have && cand > tStart) {
                tStart = cand;
            }
        }
    }

    // The previous frame's surface can be behind a newly placed object.
    // Discard temporal skips only if they could skip changed geometry.
    if (pc.hotLo[0].w > 0.5) {
        float skipped = tGap0 < 1e29 ? tGap1 : tStart;
        if (skipped > 0.0 && throughChange(pc.pos.xyz / VOXEL_M, dir, skipped)) {
            tStart = 0.0;
            tGap0 = tGap1 = 1e30;
        }
    }

    // Keep the temporal scheduler's start and gap decisions independent of
    // this bound. The bent sway walk also depends on where its curve begins.
    if (pc.misc2.y > 0.5 && !wide) tStart = max(tStart, emptyRadius);
}
