// Sparse voxel 64-tree: buffers and traversal. Requires frame.glsl.

struct Node {
    uvec2 mask;
    uint base;
    uint meta;
};
layout(std430, binding = 1) readonly buffer Nodes { Node nodes[]; };
layout(std430, binding = 2) readonly buffer Mats { uint mats[]; };
layout(std430, binding = 4) readonly buffer NodeNormals { uint nodeNormals[]; };

// Material table, registered by content (see material.rs).
struct MaterialDef {
    vec3 albedo;
    float variation;
    float macroVar;
    float roughness;
    float emission;
    uint flags;
    vec3 absorb; // transparent materials: extinction per metre
    float f0;    // reflectance head on
};
layout(std430, binding = 9) readonly buffer Materials { MaterialDef materials[]; };
const uint MAT_FOLIAGE = 1u;
const uint MAT_HARD_FACES = 2u;
const uint MAT_TRANSPARENT = 4u;
// node meta, bit 25: most of the node's content is transparent (its low
// byte then names the material)
const uint META_CLEAR = 1u << 25;
// Optical depth (in the least absorbed colour) beyond which nothing is
// taken to show through a transparent body: under 2% of the light.
const float CLEAR_DEPTH = 4.0;

const uint META_LEAF = 1u << 31;
const uint META_HOMOG = 1u << 30;
const int MAX_LEVELS = 12;

// Octahedral 8+8 decode (y-up).
vec3 nodeNormal(uint nodeIdx) {
    uint pk = nodeNormals[nodeIdx >> 1];
    uint e = (nodeIdx & 1u) != 0u ? (pk >> 16) : pk;
    vec2 f = vec2(float(e & 0xFFu), float((e >> 8) & 0xFFu)) * (2.0 / 255.0) - 1.0;
    vec3 n = vec3(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    float t = max(-n.z, 0.0);
    n.x += n.x >= 0.0 ? -t : t;
    n.y += n.y >= 0.0 ? -t : t;
    return normalize(vec3(n.x, n.z, n.y));
}

bool maskHas(uvec2 m, uint b) {
    return ((b < 32u ? m.x >> b : m.y >> (b - 32u)) & 1u) == 1u;
}

uint popBelow(uvec2 m, uint b) {
    uint lo = bitCount(m.x & (b >= 32u ? 0xFFFFFFFFu : (1u << b) - 1u));
    uint hi = (b > 32u) ? bitCount(m.y & ((1u << (b - 32u)) - 1u)) : 0u;
    return lo + hi;
}

// Any of the 8 cells of a 2x2x2 octant set? Bit layout is x + 4y + 16z,
// so one octant is the pattern 0x00330033 shifted within a 32-bit half.
bool octantHas(uvec2 m, ivec3 o) {
    uint w = o.z == 0 ? m.x : m.y;
    return (w & (0x00330033u << uint(o.x * 2 + o.y * 8))) != 0u;
}

// Average albedo, stored sqrt-encoded.
vec3 metaColor(uint meta) {
    vec3 c = vec3(
        float(meta & 0xFFu),
        float((meta >> 8) & 0xFFu),
        float((meta >> 16) & 0xFFu)) / 255.0;
    return c * c;
}

struct Hit {
    float t;        // voxel units of the traced tree
    vec3 color;     // albedo of the hit element
    vec3 normal;    // face normal of first contact
    bool valid;
    uint iters;
    uint normalIdx; // node whose smooth normal applies to the hit element
    float cellSize; // hit element size (voxels)
    uint matId;     // material of the hit element (0 = an averaged LOD cell)
    bool foliage;   // hit element is (mostly) foliage
    vec3 cellPos;   // hit element origin (voxels, tree space)
    bool clear;     // hit element lets light through (see traceThrough)
    bool paused;    // not a hit: the walk stopped at its turn limit (see Walk)
#ifdef TRACE_STATS
    uint descents;  // iterations that went down a level
    uint lead;      // ... before the ray's first step
    uint pops;      // levels climbed
#endif
};

// Trace one ray through a 64-tree rooted at rootIdx (S voxels wide),
// starting no earlier than tStart and giving up past tLimit.
//
// lodK is the angular footprint of the ray: elements larger than the
// footprint F = t * lodK are descended, smaller ones are hit as they are.
// Because a 64-tree level is a 4x step, a child whose cells would be at
// most half a footprint is walked as 2x2x2 octants instead - LOD then
// advances in 2x steps and no ray ever marches cells below half a pixel.
//
// (tGap0, tGap1) is a stretch of the ray known to be empty: on reaching
// tGap0 the ray continues from tGap1. Pass tGap0 >= 1e30 for none.
//
// The walk is done on cell addresses. The tree is taken mirrored, so that
// the ray runs down every axis; where the ray is, is an integer voxel
// coordinate whose bits, two to a level, are the cell index at each
// level. Going down a level reads the next two bits - nothing is
// recomputed; stepping out of a cell is one subtraction on the axis
// crossed, and the highest bit that changes says how many levels up the
// next cell is, in one go. An empty 2x2x2 group of cells is stepped over
// whole. Depths and where the ray is within a cell are worked out
// relative to the cell's integer corner, so their error is a ten-
// millionth of the distance from the eye, not of the size of the world.
//
// (What bounds this loop is the work in one turn of it, not memory: the
// same rays traced twice over, everything warm, take exactly twice as
// long. This form of the walk is a quarter faster than the one it
// replaced, which kept a cell's origin and exit depths and climbed a
// level at a time.)
// Where a walk stood when it reached its turn limit: everything another
// call needs to take it up at exactly that point (the node and its
// ancestors are found again from the cell's address).
struct Walk {
    float t;
    ivec3 ip;
    int e;
    bool oct;
    float tGap0; // 1e30 once the gap has been taken
    uint iter;   // turns done
};

// The walk does turns [w.iter, iterEnd) of its 2048 - from the start, or
// taking up `w` where an earlier call left it (`resume`) - and if it is
// not done by then, leaves where it stands in `w` and returns `paused`.
// Whether a walk is done in one call or several, it is the same walk.
Hit traceSVO(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
             float tLimit, float tGap0, float tGap1, uint iterEnd, bool resume,
             inout Walk w) {
    Hit h;
    h.valid = false;
    h.iters = 0u;
    h.t = 0.0;
    h.color = vec3(0.0);
    h.normal = vec3(0.0, 1.0, 0.0);
    h.normalIdx = 0u;
    h.cellSize = 1.0;
    h.matId = 0u;
    h.foliage = false;
    h.cellPos = vec3(0.0);
    h.clear = false;
    h.paused = false;
#ifdef TRACE_STATS
    h.descents = 0u;
    h.lead = 0u;
    h.pops = 0u;
    bool stepped = false;
#endif

    vec3 rdz = mix(rd, vec3(1e-7), lessThan(abs(rd), vec3(1e-7)));
    vec3 invT = 1.0 / rdz;
    vec3 tA = (vec3(0.0) - ro) * invT;
    vec3 tB = (vec3(S) - ro) * invT;
    vec3 tMin3 = min(tA, tB);
    vec3 tMax3 = max(tA, tB);
    float t0 = max(max(tMin3.x, tMin3.y), tMin3.z);
    float t1 = min(min(tMax3.x, tMax3.y), tMax3.z);
    float t = max(max(t0, 0.0), tStart);
    if (!resume && t1 <= t) return h;

    // mirrored: every axis the ray climbs is turned round
    bvec3 flip = greaterThan(rdz, vec3(0.0));
    // The eye, mirrored: the voxel it is in and where in that voxel. Kept
    // apart, because together they do not fit a float exactly (S - ro
    // has one bit less after the point than ro, and the mirrored half of
    // the image would be drawn from a camera a millimetre or two off).
    vec3 roFloor = floor(ro);
    ivec3 omI = mix(ivec3(roFloor), ivec3(S) - 1 - ivec3(roFloor), flip);
    vec3 omF = mix(ro - roFloor, 1.0 - (ro - roFloor), flip);
    vec3 dm = -abs(rdz);
    vec3 inv = 1.0 / dm;
    uint mirror = (flip.x ? 3u : 0u) | (flip.y ? 12u : 0u) | (flip.z ? 48u : 0u);
    ivec3 mirror1 = ivec3(flip);
    ivec3 top = ivec3(S) - 1;
    int rootExp = findMSB(uint(S)) - 2; // bits of the root's cell index

    ivec3 ip;
    int e = rootExp;       // bits [e, e+1] of ip index the cell in `node`
    bool oct = false;      // ... which is being walked as 2x2x2 octants
    uint nodeIdx = rootIdx;
    Node node = nodes[nodeIdx];
    uint stk[MAX_LEVELS];  // ancestors, by level (e / 2)
    uint iter = 0u;
    if (resume) {
        t = w.t;
        ip = w.ip;
        oct = w.oct;
        tGap0 = w.tGap0;
        iter = w.iter;
        // down to the node it was in, by the address of its cell
        while (e > w.e) {
            ivec3 c3 = (ip >> e) & 3;
            stk[e >> 1] = nodeIdx;
            nodeIdx = node.base
                + popBelow(node.mask, uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror);
            node = nodes[nodeIdx];
            e -= 2;
        }
#ifdef TRACE_STATS
        stepped = true;
#endif
    } else {
        ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
    }

    for (; iter < iterEnd; iter++) {
        h.iters = iter + 1u;
        if (t > tLimit) return h; // caller continues in a coarser tree
        if (t > tGap0) {
            // the known-empty stretch: start again beyond it
            t = max(t, tGap1);
            tGap0 = 1e30;
            if (t1 <= t || t > tLimit) return h;
            ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
            e = rootExp;
            oct = false;
            nodeIdx = rootIdx;
            node = nodes[nodeIdx];
        }
        int ae = e + int(oct); // the cells being walked are 2^ae voxels
        bool occupied;
        uint bit = 0u;
        if (oct) {
            occupied = octantHas(node.mask, ((ip >> ae) & 1) ^ mirror1);
        } else {
            ivec3 c3 = (ip >> e) & 3;
            bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
            occupied = maskHas(node.mask, bit);
        }
        if (!occupied && !oct) {
            // an empty 2x2x2 group of cells is left in one step
            uint g = bit & 42u;
            uint w = g >= 32u ? node.mask.y >> (g - 32u) : node.mask.x >> g;
            if ((w & 0x00330033u) == 0u) ae = e + 1;
        }
        ivec3 cminI = (ip >> ae) << ae;
        float cV = float(1 << ae);
        // From the cell's low corner to the eye. Everything about the
        // cell is worked out from this, not from positions in the world:
        // those are good to a millimetre or two this far from the
        // origin, this to a ten-millionth of the distance looked across.
        vec3 rel = vec3(omI - cminI) + omF;
        if (occupied) {
            bool isLeaf = (node.meta & META_LEAF) != 0u;
            bool isHomog = (node.meta & META_HOMOG) != 0u;
            // where the ray enters this cell (through its high sides) -
            // whether it walked in or began inside: what it returns must
            // not depend on where it started
            vec3 te = (cV - rel) * inv;
            float tc = max(max(te.x, te.y), max(te.z, 0.0));
            float F = tc * lodK; // footprint at this depth
            if (!oct && !isLeaf && !isHomog && cV > F) {
                // interior child still larger than the footprint: descend
#ifdef TRACE_STATS
                h.descents++;
                if (!stepped) h.lead++;
#endif
                stk[e >> 1] = nodeIdx;
                nodeIdx = node.base + popBelow(node.mask, bit);
                node = nodes[nodeIdx];
                e -= 2;
                oct = cV * 0.5 <= F;
                continue;
            }
            int axis = 1;
            if (tc > 0.0) axis = te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2);
            h.valid = true;
            h.t = tc;
            h.normal = vec3(0.0);
            h.normal[axis] = flip[axis] ? -1.0 : 1.0;
            h.cellSize = cV;
            h.cellPos = mix(vec3(cminI), vec3(S) - vec3(cminI) - cV, flip);
            h.normalIdx = nodeIdx;
            if (isHomog) {
                h.matId = node.base;
                uint fl = materials[h.matId].flags;
                h.color = materials[h.matId].albedo;
                h.foliage = (fl & MAT_FOLIAGE) != 0u;
                h.clear = (fl & MAT_TRANSPARENT) != 0u;
            } else if (oct) {
                // an octant of mixed content: the node's own average
                h.color = metaColor(node.meta);
                h.foliage = ((node.meta >> 24) & 1u) != 0u;
                h.clear = (node.meta & META_CLEAR) != 0u;
                if (h.clear) h.matId = node.meta & 0xFFu; // which transparent matter
            } else if (isLeaf) {
                uint mi = node.base + popBelow(node.mask, bit);
                h.matId = (mats[mi >> 2] >> ((mi & 3u) * 8u)) & 0xFFu;
                uint fl = materials[h.matId].flags;
                h.color = materials[h.matId].albedo;
                h.foliage = (fl & MAT_FOLIAGE) != 0u;
                h.clear = (fl & MAT_TRANSPARENT) != 0u;
            } else {
                uint childIdx = node.base + popBelow(node.mask, bit);
                uint cm = nodes[childIdx].meta;
                h.color = metaColor(cm);
                h.foliage = ((cm >> 24) & 1u) != 0u;
                h.clear = (cm & META_CLEAR) != 0u;
                if (h.clear) h.matId = cm & 0xFFu;
                h.normalIdx = childIdx;
            }
            return h;
        }
        // on, out through the low sides of this cell
        vec3 sd = -rel * inv;
        t = min(min(sd.x, sd.y), sd.z);
        bvec3 crossed = equal(sd, vec3(t));
        ivec3 q = clamp(ivec3(floor(rel + dm * t)), ivec3(0), ivec3((1 << ae) - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
#ifdef TRACE_STATS
        stepped = true;
#endif
        if (any(lessThan(ip, ivec3(0)))) return h; // out of the tree
        // the highest address bit that changed: the level of the cell
        // the ray is in now
        ivec3 df = ip ^ cminI;
        int de = findMSB(uint(df.x | df.y | df.z)) & ~1;
        if (de > e) {
#ifdef TRACE_STATS
            h.pops += uint((de - e) >> 1);
#endif
            e = de;
            oct = false;
            nodeIdx = stk[e >> 1];
            node = nodes[nodeIdx];
        }
    }
    if (iterEnd < 2048u) {
        h.paused = true;
        w.t = t;
        w.ip = ip;
        w.e = e;
        w.oct = oct;
        w.tGap0 = tGap0;
        w.iter = iterEnd;
        return h;
    }
    h.iters = 0xFFFFFFFFu;
    return h;
}

// ... in one go.
Hit traceSVO(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
             float tLimit, float tGap0, float tGap1) {
    Walk w;
    w.t = 0.0;
    w.ip = ivec3(0);
    w.e = 0;
    w.oct = false;
    w.tGap0 = 1e30;
    w.iter = 0u;
    return traceSVO(rootIdx, S, ro, rd, lodK, tStart, tLimit, tGap0, tGap1, 2048u, false, w);
}

// The same walk for a ray that has met something transparent: it goes on
// through such cells as through empty space, to the first thing that
// stops it, and reports where it first entered transparent matter, how
// far it travelled inside it in all, what it was, and whether it went in
// through a face that looks up. Begin it where traceSVO's hit was.
//
// (A walk of its own, and not a branch in traceSVO: every value that
// loop carries from one step to the next costs every ray, and only rays
// that meet water should pay for what water needs.)
Hit traceThrough(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
                 float tLimit, float unitM, out float clearT, out float clearLen,
                 out uint clearMat, out bool clearTop) {
    Hit h;
    h.valid = false;
    h.iters = 0u;
    h.t = 0.0;
    h.color = vec3(0.0);
    h.normal = vec3(0.0, 1.0, 0.0);
    h.normalIdx = 0u;
    h.cellSize = 1.0;
    h.matId = 0u;
    h.foliage = false;
    h.cellPos = vec3(0.0);
    h.clear = false;
    h.paused = false;
#ifdef TRACE_STATS
    h.descents = 0u;
    h.lead = 0u;
    h.pops = 0u;
#endif
    clearT = -1.0;
    clearLen = 0.0;
    clearMat = 0u;
    clearTop = false;
    // how far into it the ray is followed: past where nothing shows
    // through any more (set when the material is known)
    float maxLen = 1e30;
    bool inClear = false; // the cell the ray is in is transparent ...
    float clearIn = 0.0;  // ... and was entered here

    vec3 rdz = mix(rd, vec3(1e-7), lessThan(abs(rd), vec3(1e-7)));
    vec3 invT = 1.0 / rdz;
    vec3 tA = (vec3(0.0) - ro) * invT;
    vec3 tB = (vec3(S) - ro) * invT;
    vec3 tMin3 = min(tA, tB);
    vec3 tMax3 = max(tA, tB);
    float t0 = max(max(tMin3.x, tMin3.y), tMin3.z);
    float t1 = min(min(tMax3.x, tMax3.y), tMax3.z);
    float t = max(max(t0, 0.0), tStart);
    if (t1 <= t) return h;

    bvec3 flip = greaterThan(rdz, vec3(0.0));
    // The eye, mirrored: the voxel it is in and where in that voxel. Kept
    // apart, because together they do not fit a float exactly (S - ro
    // has one bit less after the point than ro, and the mirrored half of
    // the image would be drawn from a camera a millimetre or two off).
    vec3 roFloor = floor(ro);
    ivec3 omI = mix(ivec3(roFloor), ivec3(S) - 1 - ivec3(roFloor), flip);
    vec3 omF = mix(ro - roFloor, 1.0 - (ro - roFloor), flip);
    vec3 dm = -abs(rdz);
    vec3 inv = 1.0 / dm;
    uint mirror = (flip.x ? 3u : 0u) | (flip.y ? 12u : 0u) | (flip.z ? 48u : 0u);
    ivec3 mirror1 = ivec3(flip);
    ivec3 top = ivec3(S) - 1;
    int rootExp = findMSB(uint(S)) - 2;

    ivec3 ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
    int e = rootExp;
    bool oct = false;
    uint nodeIdx = rootIdx;
    Node node = nodes[nodeIdx];
    uint stk[MAX_LEVELS];

    for (uint iter = 0u; iter < 2048u; iter++) {
        h.iters = iter + 1u;
        if (t > tLimit) return h; // caller continues in a coarser tree
        int ae = e + int(oct);
        bool occupied;
        uint bit = 0u;
        if (oct) {
            occupied = octantHas(node.mask, ((ip >> ae) & 1) ^ mirror1);
        } else {
            ivec3 c3 = (ip >> e) & 3;
            bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
            occupied = maskHas(node.mask, bit);
        }
        if (occupied) {
            bool isLeaf = (node.meta & META_LEAF) != 0u;
            bool isHomog = (node.meta & META_HOMOG) != 0u;
            ivec3 cI = (ip >> ae) << ae;
            float cV = float(1 << ae);
            vec3 te = (cV - (vec3(omI - cI) + omF)) * inv;
            float tc = max(max(te.x, te.y), max(te.z, 0.0));
            float F = tc * lodK; // footprint at this depth
            int axis = 1;
            if (tc > 0.0) axis = te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2);
            // What the cell holds: one material, the average of a node
            // taken whole - or, for an interior child still larger than
            // the footprint, the child itself.
            uint matId = 0u;
            uint cm = 0u;
            uint nIdx = nodeIdx;
            bool one = false;
            bool inner = false;
            if (isHomog) {
                matId = node.base;
                one = true;
            } else if (oct) {
                cm = node.meta;
            } else if (isLeaf) {
                uint mi = node.base + popBelow(node.mask, bit);
                matId = (mats[mi >> 2] >> ((mi & 3u) * 8u)) & 0xFFu;
                one = true;
            } else {
                nIdx = node.base + popBelow(node.mask, bit);
                Node ch = nodes[nIdx];
                cm = ch.meta;
                if (cV > F) {
                    // One block of transparent matter is crossed from here
                    // as the single cell it is (a lake is mostly such
                    // blocks, and a low ray runs a long way in them: one
                    // step each, not a visit). Anything else is entered.
                    if ((ch.meta & META_HOMOG) != 0u) {
                        matId = ch.base;
                        one = true;
                    }
                    inner = !one || (materials[matId].flags & MAT_TRANSPARENT) == 0u;
                    if (inner) {
                        stk[e >> 1] = nodeIdx;
                        nodeIdx = nIdx;
                        node = ch;
                        e -= 2;
                        oct = cV * 0.5 <= F;
                        continue;
                    }
                }
            }
            uint mflags = one ? materials[matId].flags : 0u;
            bool clear = one ? (mflags & MAT_TRANSPARENT) != 0u : (cm & META_CLEAR) != 0u;
            if (!clear) {
                h.valid = true;
                h.t = tc;
                h.normal = vec3(0.0);
                h.normal[axis] = flip[axis] ? -1.0 : 1.0;
                h.cellSize = cV;
                h.cellPos = mix(vec3(cI), vec3(S) - vec3(cI) - cV, flip);
                h.normalIdx = nIdx;
                if (one) {
                    h.matId = matId;
                    h.color = materials[matId].albedo;
                    h.foliage = (mflags & MAT_FOLIAGE) != 0u;
                } else {
                    h.color = metaColor(cm);
                    h.foliage = ((cm >> 24) & 1u) != 0u;
                }
                return h;
            }
            // Transparent: note where the ray first met any, and walk on
            // as through empty space. How far it goes inside is added up
            // as it leaves each such cell.
            if (clearT < 0.0) {
                clearT = tc;
                clearMat = one ? matId : (cm & 0xFFu);
                // (mirrored, the ray always enters through a high side:
                // that side looks up if the ray was going down)
                clearTop = axis == 1 && !flip.y;
                vec3 ab = materials[clearMat].absorb;
                maxLen = CLEAR_DEPTH / (max(min(ab.x, min(ab.y, ab.z)), 1e-4) * unitM);
            }
            inClear = true;
            clearIn = max(tc, t);
            // (in a node that is one transparent material through and
            // through, the whole node is left at once)
            if (isHomog) ae = e + 2;
        } else if (!oct) {
            // an empty 2x2x2 group of cells is left in one step
            uint g = bit & 42u;
            uint w = g >= 32u ? node.mask.y >> (g - 32u) : node.mask.x >> g;
            if ((w & 0x00330033u) == 0u) ae = e + 1;
        }
        // on, out through the low sides of this cell
        ivec3 cminI = (ip >> ae) << ae;
        vec3 rel = vec3(omI - cminI) + omF;
        vec3 sd = -rel * inv;
        t = min(min(sd.x, sd.y), sd.z);
        if (inClear) {
            clearLen += t - clearIn;
            inClear = false;
            // too deep to see through: the rest is not looked at
            if (clearLen > maxLen) return h;
        }
        bvec3 crossed = equal(sd, vec3(t));
        ivec3 q = clamp(ivec3(floor(rel + dm * t)), ivec3(0), ivec3((1 << ae) - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
        if (any(lessThan(ip, ivec3(0)))) return h; // out of the tree
        ivec3 df = ip ^ cminI;
        int de = findMSB(uint(df.x | df.y | df.z)) & ~1;
        if (de > e) {
            if (de > rootExp) return h;
            e = de;
            oct = false;
            nodeIdx = stk[e >> 1];
            node = nodes[nodeIdx];
        }
    }
    h.iters = 0xFFFFFFFFu;
    return h;
}

// Any-hit occlusion query over [tStart, tCap]. The same walk as traceSVO,
// no material work beyond asking whether what is in the way lets light
// through. The footprint is max(t * lodK, fFloor): a cone that starts
// fFloor wide. Returns 0 when blocked, 1 otherwise; fails open on the
// iteration cap (a wrongly lit texel beats a flickering black one).
float traceOcc(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
               float tCap, float fFloor) {
    vec3 rdz = mix(rd, vec3(1e-7), lessThan(abs(rd), vec3(1e-7)));
    vec3 invT = 1.0 / rdz;
    vec3 tA = (vec3(0.0) - ro) * invT;
    vec3 tB = (vec3(S) - ro) * invT;
    vec3 tMin3 = min(tA, tB);
    vec3 tMax3 = max(tA, tB);
    float t0 = max(max(tMin3.x, tMin3.y), tMin3.z);
    float t1 = min(min(tMax3.x, tMax3.y), tMax3.z);
    float t = max(max(t0, 0.0), tStart);
    if (t1 <= t) return 1.0;

    bvec3 flip = greaterThan(rdz, vec3(0.0));
    // The eye, mirrored: the voxel it is in and where in that voxel. Kept
    // apart, because together they do not fit a float exactly (S - ro
    // has one bit less after the point than ro, and the mirrored half of
    // the image would be drawn from a camera a millimetre or two off).
    vec3 roFloor = floor(ro);
    ivec3 omI = mix(ivec3(roFloor), ivec3(S) - 1 - ivec3(roFloor), flip);
    vec3 omF = mix(ro - roFloor, 1.0 - (ro - roFloor), flip);
    vec3 dm = -abs(rdz);
    vec3 inv = 1.0 / dm;
    uint mirror = (flip.x ? 3u : 0u) | (flip.y ? 12u : 0u) | (flip.z ? 48u : 0u);
    ivec3 mirror1 = ivec3(flip);
    ivec3 top = ivec3(S) - 1;
    int rootExp = findMSB(uint(S)) - 2;

    ivec3 ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
    int e = rootExp;
    bool oct = false;
    uint nodeIdx = rootIdx;
    Node node = nodes[nodeIdx];
    uint stk[MAX_LEVELS];

    for (uint iter = 0u; iter < 640u; iter++) {
        if (t > tCap) return 1.0;
        int ae = e + int(oct);
        bool occupied;
        uint bit = 0u;
        if (oct) {
            occupied = octantHas(node.mask, ((ip >> ae) & 1) ^ mirror1);
        } else {
            ivec3 c3 = (ip >> e) & 3;
            bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
            occupied = maskHas(node.mask, bit);
        }
        if (occupied) {
            bool atom = (node.meta & (META_LEAF | META_HOMOG)) != 0u;
            float F = max(t * lodK, fFloor);
            float cV = float(1 << ae);
            if (!oct && !atom && cV > F) {
                stk[e >> 1] = nodeIdx;
                nodeIdx = node.base + popBelow(node.mask, bit);
                node = nodes[nodeIdx];
                e -= 2;
                oct = cV * 0.5 <= F;
                continue;
            }
            // blocked - unless what is in the way lets light through
            bool clear;
            if ((node.meta & META_HOMOG) != 0u) {
                clear = (materials[node.base].flags & MAT_TRANSPARENT) != 0u;
            } else if (oct) {
                clear = (node.meta & META_CLEAR) != 0u;
            } else if ((node.meta & META_LEAF) != 0u) {
                uint mi = node.base + popBelow(node.mask, bit);
                uint m = (mats[mi >> 2] >> ((mi & 3u) * 8u)) & 0xFFu;
                clear = (materials[m].flags & MAT_TRANSPARENT) != 0u;
            } else {
                clear = (nodes[node.base + popBelow(node.mask, bit)].meta & META_CLEAR) != 0u;
            }
            if (!clear) return 0.0;
        } else if (!oct) {
            // an empty 2x2x2 group of cells is left in one step
            uint g = bit & 42u;
            uint w = g >= 32u ? node.mask.y >> (g - 32u) : node.mask.x >> g;
            if ((w & 0x00330033u) == 0u) ae = e + 1;
        }
        ivec3 cminI = (ip >> ae) << ae;
        vec3 rel = vec3(omI - cminI) + omF;
        vec3 sd = -rel * inv;
        t = min(min(sd.x, sd.y), sd.z);
        bvec3 crossed = equal(sd, vec3(t));
        ivec3 q = clamp(ivec3(floor(rel + dm * t)), ivec3(0), ivec3((1 << ae) - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
        if (any(lessThan(ip, ivec3(0)))) return 1.0;
        ivec3 df = ip ^ cminI;
        int de = findMSB(uint(df.x | df.y | df.z)) & ~1;
        if (de > e) {
            if (de > rootExp) return 1.0;
            e = de;
            oct = false;
            nodeIdx = stk[e >> 1];
            node = nodes[nodeIdx];
        }
    }
    return 1.0;
}

// 2D value noise in [0,1], smooth-interpolated lattice hashes.
float valueNoise2(vec2 p) {
    vec2 i = floor(p);
    vec2 f = p - i;
    f = f * f * (3.0 - 2.0 * f);
    ivec2 ii = ivec2(i);
    uint a = pcgHash(uint(ii.x) * 374761393u + uint(ii.y) * 668265263u);
    uint b = pcgHash(uint(ii.x + 1) * 374761393u + uint(ii.y) * 668265263u);
    uint c = pcgHash(uint(ii.x) * 374761393u + uint(ii.y + 1) * 668265263u);
    uint d = pcgHash(uint(ii.x + 1) * 374761393u + uint(ii.y + 1) * 668265263u);
    const float k = 1.0 / 4294967295.0;
    return mix(mix(float(a) * k, float(b) * k, f.x),
               mix(float(c) * k, float(d) * k, f.x), f.y);
}
