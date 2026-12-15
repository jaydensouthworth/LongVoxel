// Sparse voxel 64-tree: buffers and traversal. Requires frame.glsl.

struct Node {
    uvec2 mask;
    uint base;
    uint meta;
};
#if defined(PRIMARY_TRACE) || defined(LIGHTING_TRACE)
// GpuNode already occupies four consecutive words. Loading them together
// gives these walks one aligned vector read per dependent tree fetch.
layout(std430, binding = 1) readonly buffer Nodes { uvec4 nodeWords[]; };
Node readNode(uint index) {
    uvec4 fields = nodeWords[index];
    return Node(fields.xy, fields.z, fields.w);
}
#else
layout(std430, binding = 1) readonly buffer Nodes { Node nodes[]; };
#define readNode(index) nodes[index]
#endif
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
const uint MAT_PLANAR = 16u;
const uint MAT_CONTOUR = 1024u;
// node meta, bit 25: most of the node's content is transparent.
const uint META_CLEAR = 1u << 25;
// Optical depth (in the least absorbed colour) beyond which nothing is
// taken to show through a transparent body: under 2% of the light.
const float CLEAR_DEPTH = 4.0;

const uint META_LEAF = 1u << 31;
const uint META_HOMOG = 1u << 30;

// Only a clear aggregate repurposes the red albedo byte. A block
// collapsed to one material keeps that material in base, including
// when the ray takes the child whole from its parent.
uint mediumOf(Node n) {
    return (n.meta & META_HOMOG) != 0u ? n.base : (n.meta & 0xFFu);
}

// (on a leaf of true voxels: some of them move in the wind; which, the
// eight bytes after its materials say)
const uint META_SWAY = 1u << 26;
// Mixed transparent/opaque content on a leaf or an interior node.
// Preserve the interface along primary and refracted rays. On a leaf
// this flag also requires using the stored mask for rank, so a local
// copy whose mask has had wind-blown voxels removed can set it too.
const uint META_INTERFACE = 1u << 27;
const uint META_SWAYED = META_INTERFACE;
const uint META_INLINE_MATERIAL = 1u << 28;
const uint META_MATERIAL_PAIR = 1u << 29;
// Specialized off for ordinary raw/single-material worlds. Unspecified
// pipelines remain able to read independently opened compact geometry.
layout(constant_id = 7) const bool MATERIAL_PAIRS = true;
bool leafInline(uint meta) {
    if (!MATERIAL_PAIRS) return (meta & META_INLINE_MATERIAL) != 0u;
    return (meta & (META_INLINE_MATERIAL | META_MATERIAL_PAIR)) == META_INLINE_MATERIAL;
}

// The occupancy mask still selects the occupied voxels of a single-material leaf.
uint leafMaterial(uint base, uint meta, uint rank) {
    if (leafInline(meta)) return base;
    bool pair = MATERIAL_PAIRS && (meta & META_MATERIAL_PAIR) != 0u;
    if (pair && (meta & META_INLINE_MATERIAL) != 0u) {
        uint start = (base + 3u) >> 2;
        uint ids = mats[start];
        uint choices = mats[start + 1u + (rank >> 4)];
        uint pick = (choices >> (2u * (rank & 15u))) & 3u;
        return (ids >> (8u * pick)) & 255u;
    }
    uint address = base + rank;
    uint index = pair ? ((base + 3u) >> 2) + (rank >> 4) : (address >> 2);
    uint word = mats[index];
    uint lane = pair ? ((word >> (16u + (rank & 15u))) & 1u) : (address & 3u);
    return (word >> (8u * lane)) & 255u;
}
const int MAX_LEVELS = 12;
#ifdef SVO_GROUP_STACK
// Each invocation owns one column. A group of lanes reading different
// levels still reads different shared-memory banks. Successive walks in
// an invocation reuse its column after the previous walk returns.
shared uint groupStack[MAX_LEVELS][gl_WorkGroupSize.x * gl_WorkGroupSize.y * gl_WorkGroupSize.z];
#endif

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
    uint word = b < 32u ? m.x : m.y;
    return ((word >> (b & 31u)) & 1u) != 0u;
}

uint popBelow(uvec2 m, uint b) {
    uint word = b < 32u ? m.x : m.y;
    uint below = (1u << (b & 31u)) - 1u;
    return bitCount(word & below) + (b < 32u ? 0u : bitCount(m.x));
}

// Any of the 8 cells of a 2x2x2 octant set? Bit layout is x + 4y + 16z,
// so one octant is the pattern 0x00330033 shifted within a 32-bit half.
// (Tried, 2026-12-08: an octant counted as filled only if one pair of its
// cells along the ray's main axis is - a pair chosen by where the octant
// is - so that an octant of something sparse, a crown in cells each
// filled as often as a ray meets a bough, hides what its cells hide and
// not everything. A forest seen in octants (ray footprints of 2, 8 and
// 32 voxels) against the same forest in voxels: mean colour within 2/255
// either way at 2 and 8, 13/255 dark either way at 32. The octants are
// not what darkens it, and the pairs cost the benchmark flight 0.09 ms.)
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

#if defined(PRIMARY_TRACE) && defined(SVO_GROUP_STACK) && !defined(SWAY_PASS) && !defined(TRACE_STATS)
#define LOCAL_MATERIAL
#endif

struct Hit {
#ifdef LOCAL_MATERIAL
    int homeLevel;
#endif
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

// Sources can give both sides of a cut wall the same horizontal
// bearing. Orient it for the incoming ray. A return perpendicular to
// that bearing (or a cap) keeps its own geometric face.
bool planarSide(uint flags, Hit hit, inout vec3 bearing) {
    if ((flags & MAT_PLANAR) == 0u) return false;
    vec3 face = hit.normal;
    // The up-facing steps on an inclined sheet share its normal.
    // Use only the outward side. A cap supplied with a straight-up
    // normal must leave an adjoining vertical face alone.
    if ((flags & MAT_FINISH) != 0u && bearing.y > 0.08 && bearing.y < 0.985)
        // A row of overlapping blocks has narrow transverse cuts.
        // Follow a shallow return around the lip (including the trim).
        // A steep reverse face and the underside keep their own light.
        return face.y >= 0. && dot(face, bearing) > -0.27;
    float side = dot(face, bearing);
    bool take = abs(bearing.y) < 0.015
                && face.y == 0. && abs(side) > 0.12;
    if (take && (flags & MAT_FINISH) != 0u) {
        // A horizontal slice is sufficient. A lintel crossing the top of
        // a leaf should never turn the light on the jamb below it.
        uvec2 mask = readNode(hit.normalIdx).mask;
        uint y = (uint(int(floor(hit.cellPos.y / hit.cellSize))) & 3u) << 2;
        uvec2 row = (mask >> y) & 0x000f000fu;
        ivec2 dx = bitCount(row & 0x00010001u) - bitCount(row & 0x00080008u);
        vec2 incline = vec2(dx.x + dx.y, bitCount(row.x & 15u) - bitCount(row.y >> 16));
        vec2 across = vec2(-bearing.z, bearing.x);
        if (abs(dot(incline, across)) > abs(dot(incline, bearing.xz)) + 0.74
            && abs(dot(face.xz, across)) > 0.12) {
            bearing.xz = across;
            side = dot(face, bearing);
        }
    }
    if (take) bearing *= sign(side);
    return take;
}

// The wind mask follows the logical payload, before the alignment tail.
uvec2 swayMask(uint base, uint meta, uint cells) {
    if (MATERIAL_PAIRS && (meta & META_MATERIAL_PAIR) != 0u) {
        uint first = ((base + 3u) >> 2) + ((cells + 15u) >> 4);
        if ((meta & META_INLINE_MATERIAL) != 0u) first++;
        return uvec2(mats[first], mats[first + 1u]);
    }
    uint at = base + cells;
    uint w = at >> 2, sh = (at & 3u) * 8u;
    uint a = mats[w], b = mats[w + 1u];
    if (sh == 0u) return uvec2(a, b);
    uint c = mats[w + 2u];
    return uvec2((a >> sh) | (b << (32u - sh)), (b >> sh) | (c << (32u - sh)));
}

#ifdef SVO_SWAY
// Sway. Voxels of materials that sway (grass blades, flower heads) lean
// with the wind where they stand on one another: all but the lowest of a
// stack slide downwind as a gust passes, and back - by as much as the
// gust has them lean just there, just then, which is any fraction of a
// voxel. Nothing in the tree changes. A leaf that has such voxels says
// so, and which they are. Near the eye, the walk that finds what stands
// still (traceSway) leaves the ones that move out of such a leaf; they
// are found by a walk of their own (traceLean) along the ray moved back
// by the lean - a voxel that has slid a third of a cell downwind is met
// by the ray a third of a cell upwind of it, standing where it is
// stored. So a voxel slides as one block, smoothly, and across the edge
// of its leaf as freely as within it. What is not looked at is not
// swayed.

// Of a leaf's swaying voxels `sw`, those that move: the ones that stand
// on another - a blade leans from its foot, which stays - and the ones
// with none over them or under: a blade one voxel high leans whole.
// (Those were left standing, and they are most of a meadow: four blades
// in five. One column of ground in ten had anything on it that moved,
// and the wind could not be seen in the grass.) (bit = x + 4y + 16z)
uvec2 swayGo(uvec2 sw) {
    uvec2 under = (sw << 4) & uvec2(0xFFF0FFF0u);
    uvec2 over = (sw >> 4) & uvec2(0x0FFF0FFFu);
    return sw & (under | ~over);
}

// The most a voxel leans (voxels): it keeps a foot on the one under it.
const float LEAN_MAX = 0.9;
// How readily it leans: by how much the wind's strength is multiplied
// before it is asked how far over that has a blade. (resolve.comp has
// both, for how far a blade moved between frames.)
const float LEAN_GIVE = 1.6;

// A sine, near enough, of `x` in turns: two parabolas.
float wave(float x) {
    x = fract(x) * 2.0 - 1.0;
    return 4.0 * x * (abs(x) - 1.0);
}

// How far the wind has what stands at `pv` (voxels of the tree, x and z)
// leaning just now, in voxels along the wind. The gust is wind.glsl's -
// the shade pass shows the same one - with the wind's strength as it is
// at the eye (sway is worked out only near it): a blade gives as the
// gust comes on, stays over while it blows - further the harder it
// blows, and never quite still - and comes back up behind it.
float leanAt(vec2 pv) {
    float k = pc.wind2.y * 0.15915494; // turns a voxel
    float along = dot(pc.wind.xy, pv) * k;
    float across = dot(vec2(-pc.wind.y, pc.wind.x), pv) * k;
    float swell = 0.55 + 0.45 * wave(across * 0.37 + along * 0.21 - pc.wind2.w * 0.15915494);
    float ph = along - pc.wind.w * 0.15915494;
    float g = max(wave(ph), 0.0);
    // (a breeze has a blade two thirds of the way over at the height of a
    // gust, a storm all the way: at half that, a breeze moved it a third
    // of a voxel, and nothing was seen to move)
    float a = LEAN_GIVE * pc.cloudN.y * swell * g * g * (3.0 - 2.0 * g);
    // (the tremble of a blade held over: five to a gust in time, and as
    // long a wave as the gust across the ground - what leans is taken as
    // changing evenly over a couple of metres of a ray)
    // (`pv` is said from the tree's corner. The gust's wave and the
    // swell's are right for that as they stand: how far along each the
    // corner is, is in the phases they are handed. The tremble goes by
    // five times the gust's phase and is a third wave across the ground:
    // what it wants beside is `phase.x`. corner.rs.)
    float tremble = 0.5 + 0.5 * wave(along + across * 0.7 + pc.phase.x - 5.0 * pc.wind.w * 0.15915494);
    return LEAN_MAX * (1.0 - 1.0 / (1.0 + a + 0.5 * a * a)) * (1.0 - 0.22 * tremble * min(a, 1.0));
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
#ifdef LOCAL_MATERIAL
Hit traceSVO(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
             float tLimit, float tGap0, float tGap1) {
    return traceSVO(rootIdx, S, ro, rd, lodK, tStart, tLimit, tGap0, tGap1,
                    ivec3(0), -1, 0u, Node(uvec2(0),0u,0u));
}
#endif

// An averaged hit has no palette byte. Look only inside the cell the eye
// (or water ray) accepted. A homogeneous child already knows its material;
// a genuinely mixed cell is refined along this ray through that cell alone.
uint emissionMaterial(Hit h, vec3 ro, vec3 dir, uint tree
#ifdef LOCAL_MATERIAL
                      , bool primaryPath
#endif
) {
    if (h.matId != 0u || h.cellSize < 2.) return h.matId;
    Node n = readNode(h.normalIdx);
    if ((n.meta & META_HOMOG) != 0u) return n.base;
    vec3 inv = 1. / mix(dir, vec3(1e-7), lessThan(abs(dir), vec3(1e-7)));
    vec3 low = h.cellPos - ro;
    vec3 exits = max(low * inv, (low + h.cellSize) * inv);
    float end = min(min(exits.x, exits.y), exits.z);
    if (end <= h.t) return 0u;
    uint root = tree == 0u ? 0u : floatBitsToUint(pc.misc3.x);
    float size = tree == 0u ? pc.misc.y : pc.farAt.w;
    Hit exact = traceSVO(root, size, ro, dir, 0., h.t, end, 1e30, 1e30
#ifdef LOCAL_MATERIAL
                         , ivec3(h.cellPos), primaryPath ? h.homeLevel : -1, h.normalIdx, n
#endif
    );
    return exact.valid && !exact.clear && exact.t < end ? exact.matId : 0u;
}

#ifdef SVO_CLEAR
// The walk for a ray that leaves a surface at a low angle - the image in
// a lake (mirror.comp). Such a ray is, at every level of the tree, in the
// layer of nodes that holds the surface it left, until it has risen out
// of that layer: nodes that are not empty, whose empty upper cells the
// plain walk crosses one by one - fifty turns and more before a ray off a
// lake is clear of them. This walk asks of each empty cell it comes to
// whether anything in the node lies ahead of the ray at all, and if
// nothing does, leaves the node at once. (A test in every turn, which the
// eye's rays - begun close in front of what they meet - have no use for:
// hence a walk of its own.)
//
// The cells of a node at or past cell c along an axis, by where they are
// in the node as stored (its cells are numbered x + 4 y + 16 z, its mask
// two words of 32). The walk counts c in the direction the ray goes: for
// a ray that goes down the axis that is the stored number, and the cells
// ahead are those up to it (the first four masks); for one that goes up
// it, c is 3 less the stored number, and the cells ahead those from
// there on (the last four).
const uint AHEAD_X[8] = uint[8](0x11111111u, 0x33333333u, 0x77777777u, 0xFFFFFFFFu,
                                0x88888888u, 0xCCCCCCCCu, 0xEEEEEEEEu, 0xFFFFFFFFu);
const uint AHEAD_Y[8] = uint[8](0x000F000Fu, 0x00FF00FFu, 0x0FFF0FFFu, 0xFFFFFFFFu,
                                0xF000F000u, 0xFF00FF00u, 0xFFF0FFF0u, 0xFFFFFFFFu);
const uvec2 AHEAD_Z[8] = uvec2[8](
    uvec2(0x0000FFFFu, 0u), uvec2(0xFFFFFFFFu, 0u),
    uvec2(0xFFFFFFFFu, 0x0000FFFFu), uvec2(0xFFFFFFFFu, 0xFFFFFFFFu),
    uvec2(0u, 0xFFFF0000u), uvec2(0u, 0xFFFFFFFFu),
    uvec2(0xFFFF0000u, 0xFFFFFFFFu), uvec2(0xFFFFFFFFu, 0xFFFFFFFFu));
// It is also a walk with a limit: CLEAR_TURNS turns, after which it
// gives up for now (iters = 0xFFFFFFFF) and says in `t` how far it got.
// A pass of walks is not done before its longest is, and these rays'
// longest are several times their usual; cut short and taken up again
// next frame from where they stopped, none is long.
const uint CLEAR_TURNS = 48u;
#define SVO_WALK traceClear
#define SVO_WALK_CLEAR
#include "svo_walk.glsl"
#undef SVO_WALK
#undef SVO_WALK_CLEAR
#endif
#ifdef SVO_SWAY
// ... and the same walk with the sway in it.
#define SVO_WALK traceSway
#define SVO_WALK_SWAY
#include "svo_walk.glsl"
#undef SVO_WALK
#undef SVO_WALK_SWAY

// The voxels the wind moves, where it has moved them: the first of them
// this ray meets between tStart and tLimit (h.valid), and whether the
// ray came into a leaf in which one could stand in its way (h.tSway:
// where; 1e30: nowhere).
//
// The walk is traceSVO's, on cell addresses in the mirrored tree, with
// two differences. It looks only into leaves that have such voxels -
// everything else is empty to it; what stands still is traceSway's to
// find. And it is not the ray that is walked but the ray moved back by
// the lean, in the space in which the voxels stand as stored. The lean
// is not the same everywhere (a gust is a wave nine metres long): along
// the ray it is taken as a straight line through what it is at tK0 and
// at tK1 - and a ray moved by an amount that grows evenly along it is
// a straight ray still, from another place in a slightly other
// direction. So the walk is a plain one, of that ray: nothing of the
// lean is worked out in its loop. Between tK0 and tK1 two metres apart
// the line is within a twentieth of a voxel of the gust; the caller
// walks a long stretch in pieces.
//
// (Tried first: the ray itself walked, and moved to the lean where it
// had got to at every voxel of its way - as a move of its own each turn,
// or as part of its step. 0.3 ms of a 1.8 ms pass at ground level,
// however it was put; and so was the gust worked out afresh every turn
// with nothing kept of it. Also slower: a mask kept of the cells a
// leaf's moving voxels can be met in, 0.2 ms; and beginning at the node
// traceSway ended in, not the root, with the gust worked out every
// fourth voxel, 0.35 ms.)
Hit traceLean(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart, float tLimit,
              float tK0, float tK1) {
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

    // (the lean dies away towards the end of the sway's reach: beyond it
    // the same voxels stand as stored)
    float reach = pc.wind2.x;
#define LEAN_AT(tt) (leanAt(ro.xz + rd.xz * (tt)) * smoothstep(0.0, 1.0, (reach - (tt)) / (0.25 * reach)))
    float l0 = LEAN_AT(tK0);
    float ls = (LEAN_AT(tK1) - l0) / max(tK1 - tK0, 1e-3);
#undef LEAN_AT
    // the ray in the space of the voxels as stored: its points are the
    // ray's at the same t
    vec3 w3 = vec3(pc.wind.x, 0.0, pc.wind.y);
    ro -= w3 * (l0 - ls * tK0);
    rd -= w3 * ls;

    vec3 rdz = mix(rd, vec3(1e-7), lessThan(abs(rd), vec3(1e-7)));
    vec3 invT = 1.0 / rdz;
    ivec3 rootLow = rootIdx == 0u ? pc.nearRoot.xyz : ivec3(0);
    vec3 tA = (vec3(rootLow) - ro) * invT;
    vec3 tB = (vec3(rootLow) + vec3(S) - ro) * invT;
    vec3 tMin3 = min(tA, tB);
    vec3 tMax3 = max(tA, tB);
    float t0 = max(max(tMin3.x, tMin3.y), tMin3.z);
    float t1 = min(min(tMax3.x, tMax3.y), tMax3.z);
    float t = max(max(t0, 0.0), tStart);
    if (t1 <= t) return h;

    bvec3 flip = greaterThan(rdz, vec3(0.0));
    vec3 roFloor = floor(ro);
    ivec3 localVoxel = ivec3(roFloor) - rootLow;
    ivec3 omI = mix(localVoxel, ivec3(S) - 1 - localVoxel, flip);
    vec3 omF = mix(ro - roFloor, 1.0 - (ro - roFloor), flip);
    vec3 dm = -abs(rdz);
    vec3 inv = 1.0 / dm;
    uint mirror = (flip.x ? 3u : 0u) | (flip.y ? 12u : 0u) | (flip.z ? 48u : 0u);
    ivec3 top = ivec3(S) - 1;
    int rootExp = findMSB(uint(S)) - 2;

    ivec3 ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
    int e = rootExp;
    uint nodeIdx = rootIdx;
    Node node = readNode(nodeIdx);
    uint stk[MAX_LEVELS];

    for (uint iter = 0u; iter < 1024u; iter++) {
        h.iters = iter + 1u;
        if (t > tLimit) return h;
        ivec3 c3 = (ip >> e) & 3;
        uint bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
        bool occupied = maskHas(node.mask, bit);
        int ae = e;
        if (!occupied) {
            // an empty 2x2x2 group of cells is left in one step
            uint g = bit & 42u;
            uint w = g >= 32u ? node.mask.y >> (g - 32u) : node.mask.x >> g;
            if ((w & 0x00330033u) == 0u) ae = e + 1;
        }
        ivec3 cminI = (ip >> ae) << ae;
        float cV = float(1 << ae);
        vec3 rel = vec3(omI - cminI) + omF;
        // out through the low sides of this cell
        vec3 sd = -rel * inv;
        float tOut = min(min(sd.x, sd.y), sd.z);
        if (occupied) {
            vec3 te = (cV - rel) * inv;
            float tc = max(max(te.x, te.y), max(te.z, 0.0));
            if ((node.meta & META_LEAF) != 0u) {
                // one of them (the leaf's mask, here, is of them alone)
                int axis = 1;
                if (tc > 0.0) axis = te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2);
                h.valid = true;
                h.t = tc;
                h.normal = vec3(0.0);
                h.normal[axis] = flip[axis] ? -1.0 : 1.0;
                h.cellSize = 1.0;
                // (where it is stored: it is that voxel still - its
                // material, and its light)
                h.cellPos = vec3(rootLow) + mix(vec3(cminI), vec3(S) - vec3(cminI) - 1.0, flip);
                h.normalIdx = nodeIdx;
                uint rank = popBelow(readNode(nodeIdx).mask, bit);
                h.matId = leafMaterial(node.base, node.meta, rank);
                uint fl = materials[h.matId].flags;
                h.color = materials[h.matId].albedo;
                h.foliage = (fl & MAT_FOLIAGE) != 0u;
                return h;
            }
            uint ci = node.base + popBelow(node.mask, bit);
            Node ch = readNode(ci);
            bool down = false;
            if ((ch.meta & META_HOMOG) == 0u) {
                if ((ch.meta & META_LEAF) == 0u) {
                    down = cV > tc * lodK;
                } else if ((ch.meta & META_SWAY) != 0u && tc < reach + 2.0) {
                    uint cells = uint(bitCount(ch.mask.x) + bitCount(ch.mask.y));
                    uvec2 go = swayGo(swayMask(ch.base, ch.meta, cells));
                    // The layers of the leaf the ray passes through (it
                    // goes down the mirrored tree): has one of them such
                    // a voxel? Over the blades' heads - most of a
                    // meadow's leaves, at a flat look - the leaf is not
                    // entered.
                    int hi = clamp(int(floor(rel.y + dm.y * tc)), 0, 3);
                    int lo = clamp(int(floor(rel.y + dm.y * tOut)), 0, 3);
                    if (flip.y) {
                        int was = lo;
                        lo = 3 - hi;
                        hi = 3 - was;
                    }
                    uint lay = (0xFFFFu >> (12 - 4 * hi)) & (0xFFFFu << (4 * lo));
                    lay |= lay << 16;
                    if (((go.x | go.y) & lay) != 0u) {
                        ch.mask = go;
                        down = true;
                        h.tSway = min(h.tSway, tc);
                    }
                }
            }
            if (down) {
                stk[e >> 1] = nodeIdx;
                nodeIdx = ci;
                node = ch;
                e -= 2;
                continue;
            }
        }
        t = tOut;
        bvec3 crossed = equal(sd, vec3(t));
        ivec3 q = clamp(ivec3(floor(rel + dm * t)), ivec3(0), ivec3((1 << ae) - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
        if (any(lessThan(ip, ivec3(0)))) return h;
        ivec3 df = ip ^ cminI;
        int de = findMSB(uint(df.x | df.y | df.z)) & ~1;
        if (de > e) {
            e = de;
            nodeIdx = stk[e >> 1];
            node = readNode(nodeIdx);
        }
    }
    h.iters = 0xFFFFFFFFu;
    return h;
}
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
#if defined(LIGHTING_TRACE) && defined(SVO_GROUP_STACK)
// Light requests launch several non-overlapping walks. Consecutive
// calls by a lane can safely reuse its 12-word stack, including calls
// to traceOcc in local_sample.glsl.
#define RAY_PARENT(level) groupStack[level][gl_LocalInvocationIndex]
#else
#define RAY_PARENT(level) stk[level]
#endif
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
    ivec3 rootLow = rootIdx == 0u ? pc.nearRoot.xyz : ivec3(0);
    vec3 tA = (vec3(rootLow) - ro) * invT;
    vec3 tB = (vec3(rootLow) + vec3(S) - ro) * invT;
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
    ivec3 localVoxel = ivec3(roFloor) - rootLow;
    ivec3 omI = mix(localVoxel, ivec3(S) - 1 - localVoxel, flip);
    vec3 omF = mix(ro - roFloor, 1.0 - (ro - roFloor), flip);
    vec3 dm = -abs(rdz);
#ifdef LIGHTING_TRACE
    vec3 inv = -abs(invT);
#else
    vec3 inv = 1.0 / dm;
#endif
    uint mirror = (flip.x ? 3u : 0u) | (flip.y ? 12u : 0u) | (flip.z ? 48u : 0u);
    ivec3 mirror1 = ivec3(flip);
    ivec3 top = ivec3(S) - 1;
    int rootExp = findMSB(uint(S)) - 2;

    ivec3 ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
    int e = rootExp;
    bool oct = false;
    uint nodeIdx = rootIdx;
    Node node = readNode(nodeIdx);
#if !defined(LIGHTING_TRACE) || !defined(SVO_GROUP_STACK)
    uint stk[MAX_LEVELS];
#endif

    for (uint iter = 0u; iter < 2048u; iter++) {
        h.iters = iter + 1u;
        if (t > tLimit) return h; // caller continues in a coarser tree
#ifdef LIGHTING_TRACE
        // Every indirect sample in light.comp uses lodK = 0.
        // The walk reaches a material, never an octant or average.
        // Defer face distance arithmetic until the last descent.
        int ae = e;
        ivec3 c3 = (ip >> e) & 3;
        uint bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
        uint word = bit < 32u ? node.mask.x : node.mask.y;
        bool occupied = ((word >> (bit & 31u)) & 1u) != 0u;
        if (occupied) {
            bool isHomog = (node.meta & META_HOMOG) != 0u;
            uint matId;
            // World construction marks a leaf with both opaque and
            // transparent cells. Otherwise META_CLEAR is exact on a
            // terminal node, including a homogeneous block.
            bool mixed = (node.meta & (META_LEAF | META_INTERFACE)) == (META_LEAF | META_INTERFACE);
            if ((node.meta & (META_LEAF | META_HOMOG)) != 0u) {
                if (!mixed && (node.meta & META_CLEAR) == 0u) {
                    h.valid = true;
                    break;
                }
                matId = isHomog ? node.base : leafMaterial(node.base, node.meta, popBelow(node.mask, bit));
                if (mixed && (materials[matId].flags & MAT_TRANSPARENT) == 0u) {
                    h.valid = true;
                    break;
                }
            } else {
                uint child = node.base + popBelow(node.mask, bit);
                Node ch = readNode(child);
                // A transparent homogeneous node is crossed as a whole.
                if ((ch.meta & (META_HOMOG | META_CLEAR)) != (META_HOMOG | META_CLEAR)) {
                    RAY_PARENT(e >> 1) = nodeIdx;
                    nodeIdx = child;
                    node = ch;
                    e -= 2;
                    continue;
                }
                matId = ch.base;
            }
            ivec3 cI = ip & -(1 << e);
            float cV = uintBitsToFloat(uint(e + 127) << 23);
            vec3 te = (cV - (vec3(omI - cI) + omF)) * inv;
            float tc = max(max(te.x, te.y), max(te.z, 0.0));
            int axis = tc == 0.0 ? 1 : (te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2));
#else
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
            float F = (node.meta & META_INTERFACE) == 0u ? tc * lodK : 0.0;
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
                matId = mediumOf(node);
            } else if (isLeaf) {
                uint rank = popBelow(node.mask, bit);
                matId = leafMaterial(node.base, node.meta, rank);
                one = true;
            } else {
                nIdx = node.base + popBelow(node.mask, bit);
                Node ch = readNode(nIdx);
                cm = ch.meta;
                matId = mediumOf(ch);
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
                        RAY_PARENT(e >> 1) = nodeIdx;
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
                h.cellPos = vec3(rootLow) + mix(vec3(cI), vec3(S) - vec3(cI) - cV, flip);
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
#endif
            // Transparent: note where the ray first met any, and walk on
            // as through empty space. How far it goes inside is added up
            // as it leaves each such cell.
            // (Tried here, 2026-12-09: telling apart what is clear and of
            // no material - a block kept in the tree with nothing drawn
            // in it, see `VoxelSource::kept_empty` - so that no water
            // begins at one. Asked of every clear cell, the question
            // made the slowest frames of a flight over a lake 6 ms of
            // GPU for 4.5; asked once a ray, 4.5 for 3.3. This walk is
            // what those frames are made of.)
            if (clearT < 0.0) {
                clearT = tc;
                clearMat = matId;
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
#ifdef LIGHTING_TRACE
        } else if ((word & (0x00330033u << (bit & 10u))) == 0u) {
            ae = e + 1;
        }
        int cell = 1 << ae;
        ivec3 cminI = ip & -cell;
#else
        } else if (!oct) {
            // an empty 2x2x2 group of cells is left in one step
            uint g = bit & 42u;
            uint w = g >= 32u ? node.mask.y >> (g - 32u) : node.mask.x >> g;
            if ((w & 0x00330033u) == 0u) ae = e + 1;
        }
        // on, out through the low sides of this cell
        ivec3 cminI = (ip >> ae) << ae;
#endif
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
#ifdef LIGHTING_TRACE
        ivec3 q = clamp(ivec3(rel + dm * t), ivec3(0), ivec3(cell - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
        ivec3 df = ip ^ cminI;
        int changed = df.x | df.y | df.z;
        if (changed < 0) return h;
        int de = findMSB(uint(changed)) & ~1;
        if (de > e) {
#else
        ivec3 q = clamp(ivec3(floor(rel + dm * t)), ivec3(0), ivec3((1 << ae) - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
        if (any(lessThan(ip, ivec3(0)))) return h; // out of the tree
        ivec3 df = ip ^ cminI;
        int de = findMSB(uint(df.x | df.y | df.z)) & ~1;
        if (de > e) {
            if (de > rootExp) return h;
#endif
            e = de;
            oct = false;
            nodeIdx = RAY_PARENT(e >> 1);
            node = readNode(nodeIdx);
        }
    }
#ifdef LIGHTING_TRACE
    // Decode opaque hits together after the walk, as for primary rays.
    // Transparent cells still need their material and entry depth in
    // the loop to accumulate the medium's optical thickness.
    if (h.valid) {
        ivec3 c3 = (ip >> e) & 3;
        uint bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
        uint matId = (node.meta & META_HOMOG) != 0u ? node.base :
            leafMaterial(node.base, node.meta, popBelow(node.mask, bit));
        uint mflags = materials[matId].flags;
        ivec3 cI = ip & -(1 << e);
        float cV = uintBitsToFloat(uint(e + 127) << 23);
        vec3 te = (cV - (vec3(omI - cI) + omF)) * inv;
        float tc = max(max(te.x, te.y), max(te.z, 0.0));
        int axis = tc == 0.0 ? 1 : (te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2));
        h.t = tc;
        h.normal = vec3(0.0);
        h.normal[axis] = flip[axis] ? -1.0 : 1.0;
        h.cellSize = cV;
        h.cellPos = vec3(rootLow) + mix(vec3(cI), vec3(S) - vec3(cI) - cV, flip);
        h.normalIdx = nodeIdx;
        h.matId = matId;
        h.color = materials[matId].albedo;
        h.foliage = (mflags & MAT_FOLIAGE) != 0u;
        return h;
    }
#endif
    h.iters = 0xFFFFFFFFu;
    return h;
}

// (traceOcc, a leaf just read: without its voxels that sway, if asked)
#define OCC_PAST_SLIGHT \
    if (pastSlight && (node.meta & (META_LEAF | META_SWAY)) == (META_LEAF | META_SWAY)) { \
        node.mask &= ~swayMask(node.base, node.meta, uint(bitCount(node.mask.x) + bitCount(node.mask.y))); \
        node.meta |= META_SWAYED; \
    }
// Any-hit occlusion query over [tStart, tCap]. The same walk as traceSVO,
// no material work beyond asking whether what is in the way lets light
// through. The footprint is max(t * lodK, fFloor): a cone that starts
// fFloor wide. Returns 0 when blocked, 1 otherwise; fails open on the
// iteration cap (a wrongly lit texel beats a flickering black one).
//
// `pastSlight`: the voxels of materials that sway - grass blades, flower
// heads - are not in the way. So it is for the sun's rays: a meadow in
// voxels had every blade in the shadow of the next, and half the sun of
// the same meadow in cells of 25 cm, which know of no blades; a ring
// further out it was a third brighter, and the change lay across every
// hillside. (For the sky's rays they stay in the way: it is dimmer down
// between the blades, as it is.)
float traceOccFrom(ivec3 baseVoxel, uint rootIdx, float S, vec3 ro, vec3 rd,
                   float lodK, float tStart, float tCap, float fFloor, bool pastSlight) {
    vec3 rdz = mix(rd, vec3(1e-7), lessThan(abs(rd), vec3(1e-7)));
    vec3 invT = 1.0 / rdz;
    ivec3 rootLow = (rootIdx == 0u ? pc.nearRoot.xyz : ivec3(0)) - baseVoxel;
    vec3 tA = (vec3(rootLow) - ro) * invT;
    vec3 tB = (vec3(rootLow) + vec3(S) - ro) * invT;
    vec3 tMin3 = min(tA, tB);
    vec3 tMax3 = max(tA, tB);
    float t0 = max(max(tMin3.x, tMin3.y), tMin3.z);
    float t1 = min(min(tMax3.x, tMax3.y), tMax3.z);
    float t = max(max(t0, 0.0), tStart);
#ifdef LIGHTING_TRACE
    if (t1 <= t || t > tCap) return 1.0;
#else
    if (t1 <= t) return 1.0;
#endif

    bvec3 flip = greaterThan(rdz, vec3(0.0));
    // The eye, mirrored: the voxel it is in and where in that voxel. Kept
    // apart, because together they do not fit a float exactly (S - ro
    // has one bit less after the point than ro, and the mirrored half of
    // the image would be drawn from a camera a millimetre or two off).
    vec3 roFloor = floor(ro);
    ivec3 localVoxel = ivec3(roFloor) - rootLow;
    ivec3 omI = mix(localVoxel, ivec3(S) - 1 - localVoxel, flip);
    vec3 omF = mix(ro - roFloor, 1.0 - (ro - roFloor), flip);
    vec3 dm = -abs(rdz);
#ifdef LIGHTING_TRACE
    vec3 inv = -abs(invT);
#else
    vec3 inv = 1.0 / dm;
#endif
    uint mirror = (flip.x ? 3u : 0u) | (flip.y ? 12u : 0u) | (flip.z ? 48u : 0u);
    ivec3 mirror1 = ivec3(flip);
    ivec3 top = ivec3(S) - 1;
    int rootExp = findMSB(uint(S)) - 2;

    ivec3 ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
#ifdef LIGHTING_TRACE
    // A point light's exact ray cannot select an octant or
    // averaged node. The smallest interior cell is 4 voxels wide.
    bool local = lodK == 0. && fFloor == 1.;
#endif
    int e = rootExp;
    bool oct = false;
    uint nodeIdx = rootIdx;
    Node node = readNode(nodeIdx);
#if !defined(LIGHTING_TRACE) || !defined(SVO_GROUP_STACK)
    uint stk[MAX_LEVELS];
#endif

    for (uint iter = 0u; iter < 640u; iter++) {
#ifdef LIGHTING_TRACE
        // Same two-bit child address and empty-octant skip as the
        // primary walk. Bit five determines the 32-bit half.
        ivec3 c3 = (ip >> e) & 3;
        uint bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
        uint word = bit < 32u ? node.mask.x : node.mask.y;
        bool wholeOctantEmpty = (word & (0x00330033u << (bit & 10u))) == 0u;
        bool occupied = oct ? !wholeOctantEmpty : ((word >> (bit & 31u)) & 1u) != 0u;
        int ae = e + int(oct || wholeOctantEmpty);
        if (occupied) {
            bool atom = (node.meta & (META_LEAF | META_HOMOG)) != 0u;
            float F = max(t * lodK, fFloor);
            float cV = uintBitsToFloat(uint(ae + 127) << 23);
#else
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
#endif
#ifdef LIGHTING_TRACE
            if (!oct && !atom && (local || cV > F)) {
#else
            if (!oct && !atom && cV > F) {
#endif
                RAY_PARENT(e >> 1) = nodeIdx;
                nodeIdx = node.base + popBelow(node.mask, bit);
                node = readNode(nodeIdx);
                OCC_PAST_SLIGHT
                e -= 2;
#ifdef LIGHTING_TRACE
                oct = !local && cV * 0.5 <= F;
#else
                oct = cV * 0.5 <= F;
#endif
                continue;
            }
            // blocked - unless what is in the way lets light through
            bool clear;
#ifdef LIGHTING_TRACE
            // Whole children and octants use their aggregate class.
            // Within a leaf we need the material only for an interface.
            // Removing wind-blown cells also marks a leaf as mixed, so
            // use its stored mask when counting the material rank.
            if (!atom && !oct) {
                clear = (readNode(node.base + popBelow(node.mask, bit)).meta & META_CLEAR) != 0u;
            } else if (!oct && (node.meta & (META_LEAF | META_INTERFACE)) == (META_LEAF | META_INTERFACE)) {
                uint rank = popBelow(pastSlight && (node.meta & META_SWAY) != 0u
                                               ? readNode(nodeIdx).mask : node.mask, bit);
                uint m = leafMaterial(node.base, node.meta, rank);
                clear = (materials[m].flags & MAT_TRANSPARENT) != 0u;
            } else {
                clear = (node.meta & META_CLEAR) != 0u;
            }
#else
            if ((node.meta & META_HOMOG) != 0u) {
                clear = (materials[node.base].flags & MAT_TRANSPARENT) != 0u;
            } else if (oct) {
                clear = (node.meta & META_CLEAR) != 0u;
            } else if ((node.meta & META_LEAF) != 0u) {
                // (the materials are counted by the mask as it is stored)
                uint rank = popBelow((node.meta & META_SWAYED) != 0u
                                               ? readNode(nodeIdx).mask : node.mask, bit);
                uint m = leafMaterial(node.base, node.meta, rank);
                clear = (materials[m].flags & MAT_TRANSPARENT) != 0u;
            } else {
                clear = (readNode(node.base + popBelow(node.mask, bit)).meta & META_CLEAR) != 0u;
            }
#endif
            if (!clear) return 0.0;
#ifdef LIGHTING_TRACE
        }
        int cell = 1 << ae;
        ivec3 cminI = ip & -cell;
#else
        } else if (!oct) {
            // an empty 2x2x2 group of cells is left in one step
            uint g = bit & 42u;
            uint w = g >= 32u ? node.mask.y >> (g - 32u) : node.mask.x >> g;
            if ((w & 0x00330033u) == 0u) ae = e + 1;
        }
        ivec3 cminI = (ip >> ae) << ae;
#endif
        vec3 rel = vec3(omI - cminI) + omF;
        vec3 sd = -rel * inv;
        t = min(min(sd.x, sd.y), sd.z);
        bvec3 crossed = equal(sd, vec3(t));
#ifdef LIGHTING_TRACE
        ivec3 q = clamp(ivec3(rel + dm * t), ivec3(0), ivec3(cell - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
        ivec3 df = ip ^ cminI;
        int changed = df.x | df.y | df.z;
        if (changed < 0 || t > tCap) return 1.0;
        int de = findMSB(uint(changed)) & ~1;
        if (de > e) {
#else
        ivec3 q = clamp(ivec3(floor(rel + dm * t)), ivec3(0), ivec3((1 << ae) - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
        if (any(lessThan(ip, ivec3(0)))) return 1.0;
        ivec3 df = ip ^ cminI;
        int de = findMSB(uint(df.x | df.y | df.z)) & ~1;
        if (de > e) {
            if (de > rootExp) return 1.0;
#endif
            e = de;
            oct = false;
            nodeIdx = RAY_PARENT(e >> 1);
            node = readNode(nodeIdx);
        }
    }
#ifdef BODY_REFLECTIONS
    // A finite segment to a body is visible only once it is proved clear.
    return 0.0;
#else
    return 1.0;
#endif
}
#undef OCC_PAST_SLIGHT
#undef RAY_PARENT

float traceOcc(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
               float tCap, float fFloor, bool pastSlight) {
    return traceOccFrom(ivec3(0), rootIdx, S, ro, rd, lodK, tStart, tCap, fFloor, pastSlight);
}

// 2D value noise in [0,1], smooth-interpolated lattice hashes.
//
// The lattice is the world's, and `p` is a place said from a tree's
// corner: `p` has had added to it the rest of the corner in this
// lattice's cells, and `whole` is what the whole cells of it come to in
// the hash - a cell's hash is of x * 374761393 + y * 668265263, and the
// cell seen from the corner is that sum with `whole` added (corner.rs,
// `lattice`). With the corner at the world's origin both are nothing.
float valueNoise2(vec2 p, uint whole) {
    vec2 i = floor(p);
    vec2 f = p - i;
    f = f * f * (3.0 - 2.0 * f);
    ivec2 ii = ivec2(i);
    uint h = uint(ii.x) * 374761393u + uint(ii.y) * 668265263u + whole;
    uint a = pcgHash(h);
    uint b = pcgHash(h + 374761393u);
    uint c = pcgHash(h + 668265263u);
    uint d = pcgHash(h + 374761393u + 668265263u);
    const float k = 1.0 / 4294967295.0;
    return mix(mix(float(a) * k, float(b) * k, f.x),
               mix(float(c) * k, float(d) * k, f.x), f.y);
}

// On an upright surface a tint based on the horizontal location alone
// runs unbroken from the ground to the roof. Interpolate between two
// horizontal slices of the same noise. The octave is a power of two in
// voxels so a shifted drawing origin preserves both slice and phase.
float volumeTint(vec3 point, int octave) {
    vec3 p = point * exp2(-float(octave));
    uint slice = uint(int(floor(p.y)) + (pc.corner[0].y >> octave));
    uvec2 xz = uvec2(pc.corner[0].xz >> octave);
    uint h = xz.x * 374761393u + xz.y * 668265263u + slice * 2246822519u;
    return mix(valueNoise2(p.xz, h), valueNoise2(p.xz, h + 2246822519u),
               smoothstep(0., 1., fract(p.y))) - 0.5;
}

float surfaceTint(vec3 hp, vec2 wp, uint tree, uint flags) {
    if ((flags & (MAT_FINISH | MAT_PLANAR)) == (MAT_FINISH | MAT_PLANAR) && tree == 0u) {
        return 1.46 * volumeTint(hp, 6) + 0.89 * volumeTint(hp, 4) + 0.43 * volumeTint(hp, 2);
    }
    return valueNoise2(wp * (1.0 / 9.0) + pc.drift[tree].xy, pc.driftK[tree].x)
        + 0.6 * valueNoise2(wp * (1.0 / 47.0) + pc.drift[tree].zw, pc.driftK[tree].y) - 0.8;
}

// A voxel's own shade of its material: its grain, and a tint that drifts
// over metres. `cs`: its cell's size; `wp`: where it is (metres, from
// the corner of the tree it is in, `tree`).
// (As trace.comp works it out for what the eye's rays meet - in line
// there, and not by this function: called from that pass it cost 0.2 ms
// of a view that is mostly the far tree, whose cells have no material
// and went round the whole of it before.)
// (Both are the world's and not the window's: the grain is hashed of
// the world's cell - frame.glsl, worldCell - and the drift's two
// lattices are handed the tree's corner in `drift` and `driftK`.)
float voxelShade(uint matId, vec3 cellPos, float cs, vec3 hp, vec2 wp, uint tree) {
    if (matId == 0u) return 1.0;
    MaterialDef md = materials[matId];
    ivec3 vc = worldCell(ivec3(floor(cellPos / cs)), tree, uint(findMSB(uint(cs))));
    uint vh = pcgHash(uint(vc.x) * 73856093u ^ uint(vc.y) * 19349663u
                      ^ uint(vc.z) * 83492791u ^ uint(cs) * 2654435761u);
    float grain = float(vh & 0xFFFFu) * (1.0 / 65535.0) - 0.5;
    float drift = surfaceTint(hp, wp, tree, md.flags);
    return max(1.0 + md.variation * grain * 1.6 + md.macroVar * drift * 0.9, 0.2);
}
