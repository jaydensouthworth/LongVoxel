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
#ifdef SVO_SWAY
#include "wind.glsl"
#endif
const uint MAT_FOLIAGE = 1u;
const uint MAT_HARD_FACES = 2u;
const uint MAT_TRANSPARENT = 4u;
const uint MAT_SWAY = 8u;
// node meta, bit 25: most of the node's content is transparent (its low
// byte then names the material)
const uint META_CLEAR = 1u << 25;
// Optical depth (in the least absorbed colour) beyond which nothing is
// taken to show through a transparent body: under 2% of the light.
const float CLEAR_DEPTH = 4.0;

const uint META_LEAF = 1u << 31;
const uint META_HOMOG = 1u << 30;
// (on a leaf of true voxels: some of them move in the wind; which, the
// eight bytes after its materials say)
const uint META_SWAY = 1u << 26;
// (never stored: the sway walk's mark, on its own copy of a leaf, that
// the mask it holds has had its swaying voxels moved)
const uint META_SWAYED = 1u << 27;
// (nor this: its mark that the leaf is one whose voxels sway, near the eye)
const uint META_SWAY_NEAR = 1u << 28;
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
    float tSway;    // where the ray first entered a leaf whose voxels sway (1e30: none)
#ifdef TRACE_STATS
    uint descents;  // iterations that went down a level
    uint lead;      // ... before the ray's first step
    uint pops;      // levels climbed
#endif
};

#ifdef SVO_SWAY
// Sway. Voxels of materials that sway (grass blades, flower heads) lean
// with the wind where they stand on one another: all but the lowest of a
// stack move a cell downwind while a gust passes - the third up and those
// above it two cells - and back. Blades one voxel high stand still until
// it blows hard. Nothing in the tree changes. A leaf that has such voxels
// says so, and which they are; a ray that enters it (near the eye, at
// full detail) walks a mask in which they have been moved, worked out
// there and then from the leaf's place and the time. What is not looked
// at is not swayed.

// The eight bytes at `at` in the material bytes: a leaf's sway mask.
uvec2 swayMask(uint at) {
    uint w = at >> 2, sh = (at & 3u) * 8u;
    uint a = mats[w], b = mats[w + 1u];
    if (sh == 0u) return uvec2(a, b);
    uint c = mats[w + 2u];
    return uvec2((a >> sh) | (b << (32u - sh)), (b >> sh) | (c << (32u - sh)));
}

// How the wind has the leaf at `corner` (voxels of the tree) just now:
// how far its voxels lean, cells along x and z (each -1, 0 or 1), for
// each of the two halves its columns are divided into (a leaf's blades
// do not all give at the same moment), and whether it blows hard enough
// to move a blade that stands alone.
void swayOf(ivec3 corner, out ivec2 byA, out ivec2 byB, out bool hard) {
    vec2 p = (vec2(corner.xz) + 2.0) * VOXEL_M;
    uint h = pcgHash(uint(corner.x >> 2) * 73856093u ^ uint(corner.y >> 2) * 19349663u
                     ^ uint(corner.z >> 2) * 83492791u);
    // (the gust as wind.glsl has it - the shade pass shows the same one -
    // with the wind's strength as it is at the eye: sway is worked out
    // only near it)
    float k = pc.wind2.y / VOXEL_M;
    float along = dot(pc.wind.xy, p);
    float across = dot(vec2(-pc.wind.y, pc.wind.x), p);
    float swell = 0.55 + 0.45 * sin(across * k * 0.37 + along * k * 0.21 - pc.wind2.w);
    float ph = along * k - pc.wind.w + float(h & 255u) * (1.2 / 255.0);
    float sn = sin(ph), cs = cos(ph);
    float a = pc.cloudN.y * swell * max(sn, 0.0);
    // (the other half of its columns answers 0.9 of a radian later)
    float b = pc.cloudN.y * swell * max(sn * 0.6216 - cs * 0.7833, 0.0);
    byA = ivec2(round(pc.wind.xy * min(a, 1.45)));
    byB = ivec2(round(pc.wind.xy * min(b, 1.45)));
    hard = max(a, b) > 1.9;
}

// The voxels of `g` moved one cell `by`; `stays`: those that would leave
// the leaf by it, and so do not go (the next leaf's rays would not find
// them).
uvec2 swayStep(uvec2 g, ivec2 by, out uvec2 stays) {
    // (bit = x + 4y + 16z)
    uvec2 edge = uvec2(0u);
    if (by.x > 0) edge |= uvec2(0x88888888u);
    else if (by.x < 0) edge |= uvec2(0x11111111u);
    if (by.y > 0) edge.y |= 0xFFFF0000u;
    else if (by.y < 0) edge.x |= 0x0000FFFFu;
    stays = g & edge;
    uvec2 m = g & ~edge;
    if (by.x > 0) m <<= 1;
    else if (by.x < 0) m >>= 1;
    if (by.y > 0) m = uvec2(m.x << 16, (m.y << 16) | (m.x >> 16));
    else if (by.y < 0) m = uvec2((m.x >> 16) | (m.y << 16), m.y >> 16);
    return m;
}

// The columns of a leaf, every other one: (x + z) even.
const uvec2 SWAY_HALF = uvec2(0xAAAA5555u, 0xAAAA5555u);

// A leaf's mask `m` with its swaying voxels (`sw`) moved as swayOf says.
// `kept`: the voxels that stand where they stood.
uvec2 swayed(uvec2 m, uvec2 sw, ivec2 byA, ivec2 byB, bool hard, out uvec2 kept) {
    uvec2 on = (sw << 4) & uvec2(0xFFF0FFF0u);           // ... have a swaying voxel under them
    uvec2 under = (sw >> 4) & uvec2(0x0FFF0FFFu);        // ... over them
    uvec2 high = ((sw & on) << 4) & uvec2(0xFFF0FFF0u);  // ... two under them
    uvec2 go = sw & (hard ? (on | ~under) : on);
    kept = m & ~go;
    uvec2 gone = uvec2(0u);
    for (int side = 0; side < 2; side++) {
        ivec2 by = side == 0 ? byA : byB;
        uvec2 g = go & (side == 0 ? SWAY_HALF : ~SWAY_HALF);
        if (by == ivec2(0)) {
            kept |= g;
            continue;
        }
        uvec2 st, st2;
        gone |= swayStep(g & ~high, by, st);
        kept |= st;
        // the high ones: a step, and another
        uvec2 once = swayStep(g & high, by, st);
        kept |= st;
        gone |= swayStep(once, by, st2) | st2;
    }
    return kept | gone;
}

// Which voxel stands in cell `bit` of a swayed leaf, and is not one of
// those that kept its place: its bit in the leaf as stored, and how far
// it was moved (cells along x and z). (The nearest swaying voxel upwind
// in its half of the columns: a blade's voxels are much alike.)
uint swaySource(uvec2 sw, ivec2 byA, ivec2 byB, uint bit, out ivec2 moved) {
    ivec3 c = ivec3(int(bit & 3u), int((bit >> 2) & 3u), int(bit >> 4));
    for (int k = 1; k <= 2; k++) {
        for (int side = 0; side < 2; side++) {
            ivec2 by = (side == 0 ? byA : byB) * k;
            ivec2 s = c.xz - by;
            if (by == ivec2(0) || any(lessThan(s, ivec2(0))) || any(greaterThan(s, ivec2(3)))) continue;
            if (((s.x + s.y) & 1) != side) continue;
            uint from = uint(s.x | (c.y << 2) | (s.y << 4));
            if (maskHas(sw, from)) {
                moved = by;
                return from;
            }
        }
    }
    moved = ivec2(0);
    return bit;
}
#endif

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
#define SVO_WALK traceSVO
#include "svo_walk.glsl"
#undef SVO_WALK
#ifdef SVO_SWAY
// ... and the same walk with the sway in it.
#define SVO_WALK traceSway
#define SVO_WALK_SWAY
#include "svo_walk.glsl"
#undef SVO_WALK
#undef SVO_WALK_SWAY
#endif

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
    h.tSway = 1e30;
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
