// Opaque bodies in water use the same voxel walk as the visible mesh.
bool acceptBodyVoxel(uint mat, bool opaqueOnly) {
    return !opaqueOnly || (mat != 0u && (materials[mat].flags & MAT_TRANSPARENT) == 0u);
}

// The first voxel of model `m` along a ray (grid coordinates, voxels;
// `inv` = 1 / rd) from `t0` on, which is inside the grid. `axis`: the one
// the ray last crossed a cell's side along (given for the first cell).
bool march(uint m, ivec3 dims, vec3 ro, vec3 rd, vec3 inv, float t0, inout int axis, out float tHit,
           out ivec3 cell, bool opaqueOnly) {
    cell = clamp(ivec3(floor(ro + rd * (t0 + 1e-3))), ivec3(0), dims - 1);
    ivec3 stp = ivec3(sign(rd));
    vec3 tNext = (vec3(cell) + max(vec3(stp), 0.0) - ro) * inv;
    vec3 tDelta = abs(inv);
    float t = t0;
    for (int i = 0; i < 200; i++) {
        uint material = modelVoxel(m, dims, cell);
        if (material != 0u && acceptBodyVoxel(material, opaqueOnly)) {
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
                 out float tHit, out ivec3 cell, out uint mat, bool opaqueOnly) {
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
                    uint cmeta = prefabData[r + 3u];
                    uvec2 cm = uvec2(0xFFFFFFFFu);
                    if (!bh) {
                        Node n = nodes[bbase + popBelow(bm, cb)];
                        ch = (n.meta & META_HOMOG) != 0u;
                        cbase = n.base;
                        cmeta = n.meta;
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
                            if (ch || (cmeta & META_INLINE_MATERIAL) != 0u) {
                                mat = cbase;
                            } else {
                                mat = (mats[cbase >> 2] >> ((cbase & 3u) * 8u)) & 0xFFu;
                            }
                            if (acceptBodyVoxel(mat, opaqueOnly)) return true;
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
                                if (ch || (cmeta & META_INLINE_MATERIAL) != 0u) {
                                    mat = cbase;
                                } else {
                                    uint mi = cbase + popBelow(cm, vb);
                                    mat = (mats[mi >> 2] >> ((mi & 3u) * 8u)) & 0xFFu;
                                }
                                if (acceptBodyVoxel(mat, opaqueOnly)) return true;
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
               out float tHit, out ivec3 cell, out uint mat, bool opaqueOnly) {
    if (m >= PREFAB_BASE) return marchPrefab(m, dims, ro, rd, inv, t0, b, axis, tHit, cell, mat, opaqueOnly);
    bool hit = march(m, dims, ro, rd, inv, t0, axis, tHit, cell, opaqueOnly);
    mat = hit ? modelVoxel(m, dims, cell) : 0u;
    return hit;
}

vec3 nonzero(vec3 d) {
    return mix(d, vec3(1e-7), lessThan(abs(d), vec3(1e-7)));
}
