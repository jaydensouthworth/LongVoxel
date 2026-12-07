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
Hit traceSVO(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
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
#ifdef TRACE_STATS
    h.descents = 0u;
    h.lead = 0u;
    h.pops = 0u;
#endif

    vec3 rdz = mix(rd, vec3(1e-7), lessThan(abs(rd), vec3(1e-7)));
    vec3 inv = 1.0 / rdz;
    ivec3 istep = ivec3(sign(rdz));
    vec3 step01 = max(sign(rdz), 0.0);

    vec3 tA = (vec3(0.0) - ro) * inv;
    vec3 tB = (vec3(S) - ro) * inv;
    vec3 tMin3 = min(tA, tB);
    vec3 tMax3 = max(tA, tB);
    float t0 = max(max(tMin3.x, tMin3.y), tMin3.z);
    float t1 = min(min(tMax3.x, tMax3.y), tMax3.z);
    float t = max(max(t0, 0.0), tStart);
    if (t1 <= t) return h;

    bool onFace = (t == t0) && (t0 > 0.0);
    int axis = 1;
    if (onFace) {
        if (tMin3.x >= tMin3.y && tMin3.x >= tMin3.z) axis = 0;
        else if (tMin3.y >= tMin3.z) axis = 1;
        else axis = 2;
    }

    // Stack holds only node indices; origin/cell/tMax are recomputed on pop
    // (origins are exact multiples of cell sizes - float math is exact here).
    uint stkNode[MAX_LEVELS];
    int sp = 0;

    uint nodeIdx = rootIdx;
    vec3 origin = vec3(0.0);
    float c = S * 0.25;
    bool oct = false; // current node is being walked as 2x2x2 octants
    int gmax = 3;
    vec3 tDelta = abs(vec3(c) * inv);

    vec3 p = ro + rd * t;
    ivec3 cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
    if (onFace) cell[axis] = istep[axis] > 0 ? 0 : 3;
    vec3 tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;

    Node node = nodes[nodeIdx];

    // Until the ray first crosses a cell boundary, t is the start point
    // rather than the entry of the cell it sits in. LOD decisions and the
    // hit itself use the cell's true entry so that where a ray starts can
    // never change what it returns.
    bool fresh = true;
    for (uint iter = 0u; iter < 2048u; iter++) {
        h.iters = iter + 1u;
        if (t > tLimit) return h; // caller continues in a coarser tree
        if (t > tGap0) {
            // the known-empty stretch: start again beyond it
            t = max(t, tGap1);
            tGap0 = 1e30;
            if (t1 <= t || t > tLimit) return h;
            sp = 0;
            nodeIdx = rootIdx;
            origin = vec3(0.0);
            c = S * 0.25;
            oct = false;
            gmax = 3;
            tDelta = abs(vec3(c) * inv);
            p = ro + rd * t;
            cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
            tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
            node = nodes[nodeIdx];
            onFace = false;
            fresh = true;
        }
        bool occupied;
        uint bit = 0u;
        if (oct) {
            occupied = octantHas(node.mask, cell);
        } else {
            bit = uint(cell.x) + uint(cell.y) * 4u + uint(cell.z) * 16u;
            occupied = maskHas(node.mask, bit);
        }
        if (occupied) {
            bool isLeaf = (node.meta & META_LEAF) != 0u;
            bool isHomog = (node.meta & META_HOMOG) != 0u;
            float tc = t; // entry of this cell along the ray
            if (fresh) {
                vec3 te = ((vec3(cell) + 1.0 - step01) * c + origin - ro) * inv;
                tc = max(max(te.x, te.y), max(te.z, 0.0));
                if (tc > 0.0) {
                    axis = te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2);
                }
            }
            float F = tc * lodK; // footprint at this depth
            if (!oct && !isLeaf && !isHomog && c > F) {
                // interior child still larger than the footprint: descend
#ifdef TRACE_STATS
                h.descents++;
                if (fresh) h.lead++;
#endif
                uint childIdx = node.base + popBelow(node.mask, bit);
                stkNode[sp] = nodeIdx;
                sp++;
                origin += vec3(cell) * c;
                nodeIdx = childIdx;
                node = nodes[nodeIdx];
                float cc = c * 0.25;
                oct = cc * 2.0 <= F;
                c = oct ? cc * 2.0 : cc;
                gmax = oct ? 1 : 3;
                tDelta = abs(vec3(c) * inv);
                p = ro + rd * t;
                cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(gmax));
                if (onFace) cell[axis] = istep[axis] > 0 ? 0 : gmax;
                tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
                continue;
            }
            h.valid = true;
            h.t = tc;
            h.normal = vec3(0.0);
            h.normal[axis] = -float(istep[axis]);
            h.cellSize = c;
            h.cellPos = origin + vec3(cell) * c;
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
                h.normalIdx = childIdx;
            }
            return h;
        }
        for (int k = 0; k < MAX_LEVELS; k++) {
            if (tMax.x <= tMax.y && tMax.x <= tMax.z) axis = 0;
            else if (tMax.y <= tMax.z) axis = 1;
            else axis = 2;
            t = tMax[axis];
            tMax[axis] += tDelta[axis];
            cell[axis] += istep[axis];
            onFace = true;
            fresh = false;
            if (uint(cell[axis]) <= uint(gmax)) break;
            if (sp == 0) return h;
            sp--;
#ifdef TRACE_STATS
            h.pops++;
#endif
            nodeIdx = stkNode[sp];
            // the node being left is one parent cell wide
            c = oct ? c * 2.0 : c * 4.0;
            oct = false;
            gmax = 3;
            tDelta = abs(vec3(c) * inv);
            // parent origin: snap this node's origin down to the parent grid
            vec3 parentOrigin = floor(origin / (4.0 * c)) * (4.0 * c);
            cell = ivec3((origin - parentOrigin) / c);
            origin = parentOrigin;
            tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
            node = nodes[nodeIdx];
        }
    }
    h.iters = 0xFFFFFFFFu;
    return h;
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
    float tGap0 = 1e30;
    float tGap1 = 1e30;
    // how far into it the ray is followed: past where nothing shows
    // through any more (set when the material is known)
    float maxLen = 1e30;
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
    clearT = -1.0;
    clearLen = 0.0;
    clearMat = 0u;
    clearTop = false;
    bool inClear = false; // the cell the ray is in is transparent ...
    float clearIn = 0.0;  // ... and was entered here
    bool leave = false;   // ... and is one block of it: leave it whole

    vec3 rdz = mix(rd, vec3(1e-7), lessThan(abs(rd), vec3(1e-7)));
    vec3 inv = 1.0 / rdz;
    ivec3 istep = ivec3(sign(rdz));
    vec3 step01 = max(sign(rdz), 0.0);

    vec3 tA = (vec3(0.0) - ro) * inv;
    vec3 tB = (vec3(S) - ro) * inv;
    vec3 tMin3 = min(tA, tB);
    vec3 tMax3 = max(tA, tB);
    float t0 = max(max(tMin3.x, tMin3.y), tMin3.z);
    float t1 = min(min(tMax3.x, tMax3.y), tMax3.z);
    float t = max(max(t0, 0.0), tStart);
    if (t1 <= t) return h;

    bool onFace = (t == t0) && (t0 > 0.0);
    int axis = 1;
    if (onFace) {
        if (tMin3.x >= tMin3.y && tMin3.x >= tMin3.z) axis = 0;
        else if (tMin3.y >= tMin3.z) axis = 1;
        else axis = 2;
    }

    // Stack holds only node indices; origin/cell/tMax are recomputed on pop
    // (origins are exact multiples of cell sizes - float math is exact here).
    uint stkNode[MAX_LEVELS];
    int sp = 0;

    uint nodeIdx = rootIdx;
    vec3 origin = vec3(0.0);
    float c = S * 0.25;
    bool oct = false; // current node is being walked as 2x2x2 octants
    int gmax = 3;
    vec3 tDelta = abs(vec3(c) * inv);

    vec3 p = ro + rd * t;
    ivec3 cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
    if (onFace) cell[axis] = istep[axis] > 0 ? 0 : 3;
    vec3 tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;

    Node node = nodes[nodeIdx];

    // Until the ray first crosses a cell boundary, t is the start point
    // rather than the entry of the cell it sits in. LOD decisions and the
    // hit itself use the cell's true entry so that where a ray starts can
    // never change what it returns.
    bool fresh = true;
    for (uint iter = 0u; iter < 2048u; iter++) {
        h.iters = iter + 1u;
        if (t > tLimit) return h; // caller continues in a coarser tree
        if (t > tGap0) {
            // the known-empty stretch: start again beyond it
            t = max(t, tGap1);
            tGap0 = 1e30;
            if (t1 <= t || t > tLimit) return h;
            sp = 0;
            nodeIdx = rootIdx;
            origin = vec3(0.0);
            c = S * 0.25;
            oct = false;
            gmax = 3;
            tDelta = abs(vec3(c) * inv);
            p = ro + rd * t;
            cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
            tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
            node = nodes[nodeIdx];
            onFace = false;
            fresh = true;
        }
        bool occupied;
        uint bit = 0u;
        if (oct) {
            occupied = octantHas(node.mask, cell);
        } else {
            bit = uint(cell.x) + uint(cell.y) * 4u + uint(cell.z) * 16u;
            occupied = maskHas(node.mask, bit);
        }
        if (occupied) {
            bool isLeaf = (node.meta & META_LEAF) != 0u;
            bool isHomog = (node.meta & META_HOMOG) != 0u;
            float tc = t; // entry of this cell along the ray
            if (fresh) {
                vec3 te = ((vec3(cell) + 1.0 - step01) * c + origin - ro) * inv;
                tc = max(max(te.x, te.y), max(te.z, 0.0));
                if (tc > 0.0) {
                    axis = te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2);
                }
            }
            float F = tc * lodK; // footprint at this depth
            bool crossed = false;
            if (!oct && !isLeaf && !isHomog && c > F) {
                // interior child still larger than the footprint: descend -
                // unless it is one block of transparent matter, which is
                // crossed from here as the single cell it is (a lake is
                // mostly such blocks, and a low ray runs a long way in
                // them: one step each, not a visit)
                uint childIdx = node.base + popBelow(node.mask, bit);
                Node ch = nodes[childIdx];
                if ((ch.meta & META_HOMOG) != 0u
                    && (materials[ch.base].flags & MAT_TRANSPARENT) != 0u) {
                    if (clearT < 0.0) {
                        clearT = tc;
                        clearMat = ch.base;
                        clearTop = axis == 1 && istep.y < 0;
                        vec3 ab = materials[clearMat].absorb;
                        maxLen = CLEAR_DEPTH / (max(min(ab.x, min(ab.y, ab.z)), 1e-4) * unitM);
                    }
                    inClear = true;
                    clearIn = max(tc, t);
                    crossed = true;
                }
            }
            if (!crossed && !oct && !isLeaf && !isHomog && c > F) {
                uint childIdx = node.base + popBelow(node.mask, bit);
                stkNode[sp] = nodeIdx;
                sp++;
                origin += vec3(cell) * c;
                nodeIdx = childIdx;
                node = nodes[nodeIdx];
                float cc = c * 0.25;
                oct = cc * 2.0 <= F;
                c = oct ? cc * 2.0 : cc;
                gmax = oct ? 1 : 3;
                tDelta = abs(vec3(c) * inv);
                p = ro + rd * t;
                cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(gmax));
                if (onFace) cell[axis] = istep[axis] > 0 ? 0 : gmax;
                tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
                continue;
            }
            if (!crossed) {
            // What the cell holds: one material, or the average of a
            // node taken whole.
            uint matId = 0u;
            uint cm = 0u;
            uint nIdx = nodeIdx;
            bool one = false;
            if (isHomog) {
                matId = node.base;
                one = true;
            } else if (oct) {
                // an octant of mixed content: the node's own average
                cm = node.meta;
            } else if (isLeaf) {
                uint mi = node.base + popBelow(node.mask, bit);
                matId = (mats[mi >> 2] >> ((mi & 3u) * 8u)) & 0xFFu;
                one = true;
            } else {
                nIdx = node.base + popBelow(node.mask, bit);
                cm = nodes[nIdx].meta;
            }
            uint mflags = one ? materials[matId].flags : 0u;
            bool clear = one ? (mflags & MAT_TRANSPARENT) != 0u : (cm & META_CLEAR) != 0u;
            if (!clear) {
                h.valid = true;
                h.t = tc;
                h.normal = vec3(0.0);
                h.normal[axis] = -float(istep[axis]);
                h.cellSize = c;
                h.cellPos = origin + vec3(cell) * c;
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
                clearTop = axis == 1 && istep.y < 0;
                vec3 ab = materials[clearMat].absorb;
                maxLen = CLEAR_DEPTH / (max(min(ab.x, min(ab.y, ab.z)), 1e-4) * unitM);
            }
            inClear = true;
            clearIn = max(tc, t);
            // A node that is one transparent material through and through
            // is crossed in one stride, not a cell at a time: a lake is
            // mostly such blocks, and a low ray runs a long way in them.
            leave = isHomog && sp > 0;
            }
        }
        for (int k = 0; k < MAX_LEVELS; k++) {
            if (!leave) {
                if (tMax.x <= tMax.y && tMax.x <= tMax.z) axis = 0;
                else if (tMax.y <= tMax.z) axis = 1;
                else axis = 2;
                t = tMax[axis];
                if (inClear) {
                    clearLen += t - clearIn;
                    inClear = false;
                    // too deep to see through: the rest is not looked at
                    if (clearLen > maxLen) return h;
                }
                tMax[axis] += tDelta[axis];
                cell[axis] += istep[axis];
                onFace = true;
                fresh = false;
                if (uint(cell[axis]) <= uint(gmax)) break;
            }
            leave = false;
            if (sp == 0) return h;
            sp--;
            nodeIdx = stkNode[sp];
            // the node being left is one parent cell wide
            c = oct ? c * 2.0 : c * 4.0;
            oct = false;
            gmax = 3;
            tDelta = abs(vec3(c) * inv);
            // parent origin: snap this node's origin down to the parent grid
            vec3 parentOrigin = floor(origin / (4.0 * c)) * (4.0 * c);
            cell = ivec3((origin - parentOrigin) / c);
            origin = parentOrigin;
            tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
            node = nodes[nodeIdx];
        }
    }
    h.iters = 0xFFFFFFFFu;
    return h;
}

// Any-hit occlusion query over [tStart, tCap]. Same skeleton as traceSVO,
// no material work. The footprint is max(t * lodK, fFloor): a cone that
// starts fFloor wide. Returns 0 when blocked, 1 otherwise; fails open on
// the iteration cap (a wrongly lit texel beats a flickering black one).
float traceOcc(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
               float tCap, float fFloor) {
    vec3 rdz = mix(rd, vec3(1e-7), lessThan(abs(rd), vec3(1e-7)));
    vec3 inv = 1.0 / rdz;
    ivec3 istep = ivec3(sign(rdz));
    vec3 step01 = max(sign(rdz), 0.0);

    vec3 tA = (vec3(0.0) - ro) * inv;
    vec3 tB = (vec3(S) - ro) * inv;
    vec3 tMin3 = min(tA, tB);
    vec3 tMax3 = max(tA, tB);
    float t0 = max(max(tMin3.x, tMin3.y), tMin3.z);
    float t1 = min(min(tMax3.x, tMax3.y), tMax3.z);
    float t = max(max(t0, 0.0), tStart);
    if (t1 <= t) return 1.0;

    uint stkNode[MAX_LEVELS];
    int sp = 0;
    uint nodeIdx = rootIdx;
    vec3 origin = vec3(0.0);
    float c = S * 0.25;
    bool oct = false;
    int gmax = 3;
    vec3 tDelta = abs(vec3(c) * inv);
    vec3 p = ro + rd * t;
    ivec3 cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
    vec3 tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
    Node node = nodes[nodeIdx];

    for (uint iter = 0u; iter < 640u; iter++) {
        if (t > tCap) return 1.0;
        bool occupied;
        uint bit = 0u;
        if (oct) {
            occupied = octantHas(node.mask, cell);
        } else {
            bit = uint(cell.x) + uint(cell.y) * 4u + uint(cell.z) * 16u;
            occupied = maskHas(node.mask, bit);
        }
        if (occupied) {
            bool atom = (node.meta & (META_LEAF | META_HOMOG)) != 0u;
            float F = max(t * lodK, fFloor);
            if (!oct && !atom && c > F) {
                uint childIdx = node.base + popBelow(node.mask, bit);
                stkNode[sp] = nodeIdx;
                sp++;
                origin += vec3(cell) * c;
                nodeIdx = childIdx;
                node = nodes[nodeIdx];
                float cc = c * 0.25;
                oct = cc * 2.0 <= F;
                c = oct ? cc * 2.0 : cc;
                gmax = oct ? 1 : 3;
                tDelta = abs(vec3(c) * inv);
                p = ro + rd * t;
                cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(gmax));
                tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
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
        }
        for (int k = 0; k < MAX_LEVELS; k++) {
            int axis;
            if (tMax.x <= tMax.y && tMax.x <= tMax.z) axis = 0;
            else if (tMax.y <= tMax.z) axis = 1;
            else axis = 2;
            t = tMax[axis];
            tMax[axis] += tDelta[axis];
            cell[axis] += istep[axis];
            if (uint(cell[axis]) <= uint(gmax)) break;
            if (sp == 0) return 1.0;
            sp--;
            nodeIdx = stkNode[sp];
            c = oct ? c * 2.0 : c * 4.0;
            oct = false;
            gmax = 3;
            tDelta = abs(vec3(c) * inv);
            vec3 parentOrigin = floor(origin / (4.0 * c)) * (4.0 * c);
            cell = ivec3((origin - parentOrigin) / c);
            origin = parentOrigin;
            tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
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
