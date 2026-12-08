// The walk through a 64-tree (see svo.glsl, which includes this once for
// each walk it needs: the function is named by SVO_WALK).
//   SVO_WALK_SWAY: the walk that moves the voxels of leaves that sway.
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
             float tLimit, float tGap0, float tGap1) {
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
    bool stepped = false;
#endif
#ifdef SVO_WALK_SWAY
    // of the leaf being walked, if its voxels sway: the cells they can
    // come to, and where the ray entered it
    uvec2 swayCan = uvec2(0u);
    float swayFrom = 0.0;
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
    if (t1 <= t) return h;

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

    ivec3 ip = clamp(omI + ivec3(floor(omF + dm * t)), ivec3(0), top);
    int e = rootExp;       // bits [e, e+1] of ip index the cell in `node`
    bool oct = false;      // ... which is being walked as 2x2x2 octants
    uint nodeIdx = rootIdx;
    Node node = nodes[nodeIdx];
    uint stk[MAX_LEVELS];  // ancestors, by level (e / 2)

    for (uint iter = 0u; iter < 2048u; iter++) {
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
#ifdef SVO_WALK_SWAY
            // In a leaf whose voxels sway: is the ray where one of them
            // can come? Then whatever the wind has done to them now, it
            // may have done otherwise by the next frame, and the ray is
            // to be sent through here again, not started beyond. (A ray
            // that crosses the leaf over its blades' heads is not held
            // back by it: most of a meadow's leaves, at a flat look.)
            if ((node.meta & META_SWAY_NEAR) != 0u) {
                uint r = g >= 32u ? swayCan.y >> (g - 32u) : swayCan.x >> g;
                if (ae > e ? (r & 0x00330033u) != 0u : maskHas(swayCan, bit)) {
                    h.tSway = min(h.tSway, swayFrom);
                }
            }
#endif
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
#ifdef SVO_WALK_SWAY
                if ((node.meta & (META_LEAF | META_SWAY)) == (META_LEAF | META_SWAY)
                    && !oct && tc < pc.wind2.x) {
                    // a leaf whose voxels the wind moves
                    uint cells = uint(bitCount(node.mask.x) + bitCount(node.mask.y));
                    uvec2 are = swayMask(node.base + cells);
                    // where they can come: a cell or two downwind
                    ivec2 down = ivec2(sign(pc.wind.xy));
                    uvec2 unused;
                    uvec2 one = swayStep(are, down, unused) | swayStep(are, ivec2(down.x, 0), unused)
                        | swayStep(are, ivec2(0, down.y), unused);
                    swayCan = are | one | swayStep(one, down, unused)
                        | swayStep(one, ivec2(down.x, 0), unused) | swayStep(one, ivec2(0, down.y), unused);
                    swayFrom = tc;
                    node.meta |= META_SWAY_NEAR;
                    ivec3 corner = mix(cminI, ivec3(S) - cminI - 4, flip);
                    ivec2 byA, byB;
                    bool hard;
                    swayOf(corner, byA, byB, hard);
                    if (byA != ivec2(0) || byB != ivec2(0)) {
                        // (Only the mask is kept, in the walk's own copy
                        // of the node, and a mark that it is not the
                        // leaf's as stored. What a hit needs besides is
                        // worked out again when there is one: carried
                        // along from turn to turn it slowed every turn.)
                        uvec2 kept;
                        node.mask = swayed(node.mask, are, byA, byB, hard, kept);
                        node.meta |= META_SWAYED;
                    }
                }
#endif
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
#ifdef SVO_WALK_SWAY
                if ((node.meta & META_SWAY_NEAR) != 0u) h.tSway = min(h.tSway, swayFrom);
                if ((node.meta & META_SWAYED) != 0u) {
                    // What stands here now may have stood a cell away:
                    // it is that voxel still - its material, and its
                    // light. The leaf as it is stored, and how the wind
                    // has it, once more.
                    uvec2 stored = nodes[nodeIdx].mask;
                    uvec2 are = swayMask(node.base + uint(bitCount(stored.x) + bitCount(stored.y)));
                    ivec3 leaf = (cminI >> 2) << 2;
                    ivec2 byA, byB;
                    bool hard;
                    swayOf(mix(leaf, ivec3(S) - leaf - 4, flip), byA, byB, hard);
                    uvec2 kept;
                    swayed(stored, are, byA, byB, hard, kept);
                    uint from = bit;
                    if (!maskHas(kept, bit)) {
                        ivec2 moved;
                        from = swaySource(are, byA, byB, bit, moved);
                        h.cellPos -= vec3(float(moved.x), 0.0, float(moved.y));
                    }
                    mi = node.base + popBelow(stored, from);
                }
#endif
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
    h.iters = 0xFFFFFFFFu;
    return h;
}
