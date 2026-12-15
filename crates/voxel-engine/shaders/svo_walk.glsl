// The walk through a 64-tree (see svo.glsl, which includes this once for
// each walk it needs: the function is named by SVO_WALK).
//   SVO_WALK_SWAY: the walk that leaves the voxels the wind moves out of
//   the leaves that have them (they are traceLean's to find).
//   SVO_WALK_CLEAR: the walk that leaves a node in one step when nothing
//   in it lies ahead of the ray (traceClear, below).
//
// (A walk of its own, for the rays that can come to such leaves, and not
// part of the one every ray takes. This loop is all the trace pass does,
// and it is paid for by the turn. Measured on the benchmark flight, wind
// or no wind, grass or none: with the sway in the walk, 1.81 ms for the
// pass against 1.55; with only a test on entering a leaf, and a return,
// 1.70; the test as two conditional assignments that end the walk by its
// limit, 1.79; a second walk merely present in the same shader, 0.05
// more. So the walk every ray takes knows nothing of sway.)

Hit SVO_WALK(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
             float tLimit, float tGap0, float tGap1
#ifdef LOCAL_MATERIAL
             , ivec3 coarse, int level, uint home, Node present
#endif
) {
    Hit h;
    h.valid = false;
#ifdef LOCAL_MATERIAL
    h.homeLevel = -1;
#endif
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
    bool stepped = false;
#endif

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
#if defined(PRIMARY_TRACE) && !defined(SWAY_PASS) && !defined(SVO_WALK_CLEAR)
    // Descending a level cannot cross a distance limit or enter a known
    // empty interval. Check these only on entry and after a forward step.
    // Keep the separate sway and secondary shader variants unchanged.
#define PRIMARY_STEP_LIMITS
    if (t1 <= t || t > tLimit) return h;
    if (t > tGap0) {
        t = max(t, tGap1);
        tGap0 = 1e30;
        if (t1 <= t || t > tLimit) return h;
    }
#else
    if (t1 <= t) return h;
#endif

    // mirrored: every axis the ray climbs is turned round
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
    vec3 inv = 1.0 / dm;
    uint mirror = (flip.x ? 3u : 0u) | (flip.y ? 12u : 0u) | (flip.z ? 48u : 0u);
    ivec3 mirror1 = ivec3(flip);
    ivec3 top = ivec3(S) - 1;
    int rootExp = findMSB(uint(S)) - 2; // bits of the root's cell index
#ifdef SVO_WALK_CLEAR
    // (which of AHEAD's masks are this ray's, by the way it goes)
    ivec3 ahead = ivec3(flip) * 4;
#endif

    ivec3 ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
    int e = rootExp;       // bits [e, e+1] of ip index the cell in `node`
    bool oct = false;      // ... which is being walked as 2x2x2 octants
    uint nodeIdx = rootIdx;
#ifdef SVO_GROUP_STACK
#define ANCESTOR(level) groupStack[level][gl_LocalInvocationIndex]
#else
    uint stk[MAX_LEVELS];
#define ANCESTOR(level) stk[level]
#endif

#ifdef LOCAL_MATERIAL
    // A second, exact walk inside an aggregate can reuse the ancestors
    // of its first walk. Its starting voxel can fall across a face.
    // Use only the deepest node containing both that voxel and the hit.
    if (level >= 0) {
        ivec3 start = ip ^ mix(ivec3(0), top, flip);
        ivec3 delta = start ^ (coarse - rootLow);
        int crossed = findMSB(uint(delta.x | delta.y | delta.z)) & ~1;
        e = max(level, crossed);
        nodeIdx = e == level ? home : ANCESTOR(e >> 1);
    }
    uint initial = uint((rootExp - e) >> 1);
    Node node = e == level ? present : readNode(nodeIdx);
#else
    uint initial = 0u;
    Node node = readNode(nodeIdx);
#endif

#ifdef SVO_WALK_CLEAR
    // (this walk is given so many turns and no more, and says how far it
    // got: its ray is taken up again from there another frame - svo.glsl)
    for (uint iter = 0u; iter < CLEAR_TURNS; iter++) {
#elif defined(PRIMARY_TRACE) && !defined(SVO_WALK_SWAY)
    // A grazing ray can cross more than 2048 cells over distant
    // terrain. Give the far walk room to finish even without a skip.
    // A line across a 16384 cube can cross at most 3 * 16384 grid
    // planes at unit pitch, half that at twice the pitch, and so on.
    uint turns = rootIdx != 0u && S == 16384. ? 131072u : 2048u;
    for (uint iter = initial; iter < turns; iter++) {
#else
    for (uint iter = 0u; iter < 2048u; iter++) {
#endif
        h.iters = iter + 1u;
#ifndef PRIMARY_STEP_LIMITS
        if (t > tLimit) return h; // caller continues in a coarser tree
        if (t > tGap0 && (rootIdx == 0u || t < tGap1)) {
            // Start again beyond the known-empty stretch. A step
            // already past a far gap keeps its exact cell at a tie.
            t = max(t, tGap1);
            tGap0 = 1e30;
            if (t1 <= t || t > tLimit) return h;
            ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
            e = rootExp;
            oct = false;
            nodeIdx = rootIdx;
            node = readNode(nodeIdx);
        }
#endif
#if defined(PRIMARY_TRACE) && !defined(SVO_WALK_CLEAR)
        // Both kinds of cell use the same address within their 4³ parent.
        // The octant has the three high bits of that address. Bit five
        // selects the mask word, leaving bits one and three for its shift.
        ivec3 c3 = (ip >> e) & 3;
        uint bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
        uint word = bit < 32u ? node.mask.x : node.mask.y;
        bool wholeOctantEmpty = (word & (0x00330033u << (bit & 10u))) == 0u;
        bool occupied = oct ? !wholeOctantEmpty : ((word >> (bit & 31u)) & 1u) != 0u;
        int ae = e + int(oct || wholeOctantEmpty);
#else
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
#ifdef SVO_WALK_CLEAR
        bool clearAhead = false;
        if (!occupied) {
            // A ray goes one way along each axis: of the node's cells it
            // can come to only those that lie, on all three, at or past
            // the one it is in. If none of them holds anything, the node
            // is left in one step.
            ivec3 c3 = ((ip >> e) & 3) + ahead;
            uint xy = AHEAD_X[c3.x] & AHEAD_Y[c3.y];
            clearAhead = (node.mask.x & xy & AHEAD_Z[c3.z].x) == 0u
                && (node.mask.y & xy & AHEAD_Z[c3.z].y) == 0u;
            if (clearAhead) ae = e + 2;
        }
        if (!occupied && !oct && !clearAhead) {
#else
        if (!occupied && !oct) {
#endif
            // an empty 2x2x2 group of cells is left in one step
            uint g = bit & 42u;
            uint w = bit < 32u ? node.mask.x : node.mask.y;
            if ((w & (0x00330033u << (g & 31u))) == 0u) ae = e + 1;
        }
#endif
        int cell = 1 << ae;
        ivec3 cminI = ip & -cell;
        // The side is exactly 2^ae. Form its IEEE 754 exponent in
        // parallel with the integer mask used for the cell origin.
        float cV = uintBitsToFloat(uint(ae + 127) << 23);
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
            // An averaged node may be mostly sand even when every
            // top voxel is water. Only descend as far as needed to
            // separate them. The parent's bit includes all its children,
            // so neither decision has to wait for the next node load.
            float F = (node.meta & META_INTERFACE) == 0u ? tc * lodK : 0.0;
#ifdef SVO_WALK_CLEAR
            // A cell the ray is to go down into, with nothing in it ahead
            // of where the ray enters it, is as good as empty: it is
            // passed at this level, in this turn, and not gone into to be
            // left in the next. (Most of the nodes such a ray comes to
            // hold the surface it left, and nothing above it.)
            bool into = !oct && !isLeaf && !isHomog && cV > F;
            uint below = 0u;
            Node under;
            if (into) {
                below = node.base + popBelow(node.mask, bit);
                under = readNode(below);
                ivec3 c3 = ((ip >> (e - 2)) & 3) + ahead;
                uint xy = AHEAD_X[c3.x] & AHEAD_Y[c3.y];
                if ((under.meta & META_HOMOG) == 0u
                    && (under.mask.x & xy & AHEAD_Z[c3.z].x) == 0u
                    && (under.mask.y & xy & AHEAD_Z[c3.z].y) == 0u) {
                    occupied = false;
                    into = false;
                }
            }
            if (into) {
#else
            if (!oct && !isLeaf && !isHomog && cV > F) {
#endif
                // interior child still larger than the footprint: descend
#ifdef TRACE_STATS
                h.descents++;
                if (!stepped) h.lead++;
#endif
                ANCESTOR(e >> 1) = nodeIdx;
#ifdef SVO_WALK_CLEAR
                nodeIdx = below;
                node = under;
#else
                nodeIdx = node.base + popBelow(node.mask, bit);
                node = readNode(nodeIdx);
#endif
                e -= 2;
                oct = cV * 0.5 <= F;
#ifdef SVO_WALK_SWAY
                if ((node.meta & (META_LEAF | META_SWAY)) == (META_LEAF | META_SWAY)
                    && !oct && tc < pc.wind2.x) {
                    // A leaf with voxels the wind moves, near the eye:
                    // those are not looked for here (traceLean finds
                    // them, where the wind has them). Only the mask is
                    // changed, in the walk's own copy of the node, and
                    // marked as not the leaf's as stored.
                    uint cells = uint(bitCount(node.mask.x) + bitCount(node.mask.y));
                    node.mask &= ~swayGo(swayMask(node.base, node.meta, cells));
                    node.meta |= META_SWAYED;
                }
#endif
                continue;
            }
#ifdef SVO_WALK_CLEAR
            if (occupied)
#endif
            {
                h.valid = true;
                break;
            }
        }
        // on, out through the low sides of this cell
        vec3 sd = -rel * inv;
        t = min(min(sd.x, sd.y), sd.z);
        bvec3 crossed = equal(sd, vec3(t));
        // Truncation and floor select the same in-cell coordinate after clamping.
        ivec3 q = clamp(ivec3(rel + dm * t), ivec3(0), ivec3(cell - 1));
        ip = mix(cminI + q, cminI - 1, crossed);
#ifdef TRACE_STATS
        stepped = true;
#endif
#ifndef PRIMARY_STEP_LIMITS
        if (any(lessThan(ip, ivec3(0)))) return h;
#else
        // Mirrored rays only leave through low faces. OR the sign bits
        // for the same exit decision as the distance bound.
        if ((ip.x | ip.y | ip.z) < 0 || t > tLimit) return h;
        if (t > tGap0 && (rootIdx == 0u || t < tGap1)) {
            // Restart from the root beyond the empty interval. The stack
            // for the old position cannot tell us which ancestors to pop.
            t = max(t, tGap1);
            tGap0 = 1e30;
            if (t1 <= t || t > tLimit) return h;
            ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
            e = rootExp;
            oct = false;
            nodeIdx = rootIdx;
            node = readNode(nodeIdx);
            continue;
        }
#endif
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
            nodeIdx = ANCESTOR(e >> 1);
            node = readNode(nodeIdx);
        }
    }
    if (!h.valid) {
        h.iters = 0xFFFFFFFFu;
#ifdef SVO_WALK_CLEAR
        h.t = t;
#endif
        return h;
    }

    // Decode hits after traversal. Rays in a subgroup now look up
    // materials together even when their walks finish on different turns.
    // An occupied cell cannot be in an empty octant. Its extent is
    // therefore determined by the level and the octant LOD choice alone.
    ivec3 c3 = (ip >> e) & 3;
    uint bit = uint(c3.x | (c3.y << 2) | (c3.z << 4)) ^ mirror;
    int cell = 1 << (e + int(oct));
    ivec3 cminI = ip & -cell;
    float cV = float(cell);
    vec3 rel = vec3(omI - cminI) + omF;
    vec3 te = (cV - rel) * inv;
    float tc = max(max(te.x, te.y), max(te.z, 0.0));
    bool isLeaf = (node.meta & META_LEAF) != 0u;
    bool isHomog = (node.meta & META_HOMOG) != 0u;
    int axis = 1;
    if (tc > 0.0) axis = te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2);
    h.t = tc;
    h.normal = vec3(0.0);
    h.normal[axis] = flip[axis] ? -1.0 : 1.0;
    h.cellSize = cV;
    h.cellPos = vec3(rootLow) + mix(vec3(cminI), vec3(S) - vec3(cminI) - cV, flip);
    h.normalIdx = nodeIdx;
    if (isHomog) {
        h.matId = node.base;
        uint fl = materials[h.matId].flags;
        h.color = materials[h.matId].albedo;
        h.foliage = (fl & MAT_FOLIAGE) != 0u;
        h.clear = (fl & MAT_TRANSPARENT) != 0u;
    } else if (oct) {
#ifdef LOCAL_MATERIAL
        h.homeLevel = e;
#endif
        // an octant of mixed content: the node's own average
        h.color = metaColor(node.meta);
        h.foliage = ((node.meta >> 24) & 1u) != 0u;
        h.clear = (node.meta & META_CLEAR) != 0u;
        if (h.clear) h.matId = mediumOf(node); // which transparent matter
    } else if (isLeaf) {
        uint rank = popBelow(node.mask, bit);
#ifdef SVO_WALK_SWAY
        // (its materials are in the order of the leaf as stored)
        if ((node.meta & META_SWAYED) != 0u) rank = popBelow(readNode(nodeIdx).mask, bit);
#endif
        h.matId = leafMaterial(node.base, node.meta, rank);
        uint fl = materials[h.matId].flags;
        h.color = materials[h.matId].albedo;
        h.foliage = (fl & MAT_FOLIAGE) != 0u;
        h.clear = (fl & MAT_TRANSPARENT) != 0u;
        // (Tried, 2026-12-08: a cell twice the ray's footprint and
        // more - one the tree has not refined yet - drawn as its
        // block's mean, `metaColor(node.meta)`, and not as the one
        // material it was given to stand for many. A meadow
        // waiting for its detail at 300 m/s then has no squares
        // of straw and flower where there will be specks. But
        // those four lines cost the trace pass 0.09 ms on the
        // benchmark flight, and a settled picture has such cells
        // too: 28% of a still's pixels changed. Not kept: it is
        // for content to give a coarse cell the colour of what
        // it stands for - the test scene's meadows do, see
        // alpine.rs, `GRASS_SWARD`.)
    } else {
        // (A node of its own, taken whole. It may be a block the
        // tree keeps with nothing drawn in it - world.rs,
        // sample_cut: clear, and of no material. It is returned
        // as the clear thing it says it is, and whoever walks on
        // through what is clear - traceThrough - passes it as
        // empty. Tried, 2026-12-09, was telling it apart here and
        // walking on: asked before the hit is written, 0.05 ms on
        // the benchmark flight for every ray; as a return only
        // if it is a hit, 0.2 ms; and such a block not gone into
        // but passed at its parent's level, 0.15.)
        uint childIdx = node.base + popBelow(node.mask, bit);
        Node child = readNode(childIdx);
        uint cm = child.meta;
        h.color = metaColor(cm);
        h.foliage = ((cm >> 24) & 1u) != 0u;
        h.clear = (cm & META_CLEAR) != 0u;
        if (h.clear) h.matId = mediumOf(child);
        h.normalIdx = childIdx;
#ifdef LOCAL_MATERIAL
        // Accepting a whole child did not descend into it, so this
        // parent was the one ancestor absent from the stack.
        ANCESTOR(e >> 1) = nodeIdx;
        h.homeLevel = e - 2;
#endif
    }
    return h;
}

#undef ANCESTOR
#undef PRIMARY_STEP_LIMITS
