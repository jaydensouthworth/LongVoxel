// Shared sparse-voxel-64-tree traversal. Included by trace.comp / beam.comp.
// Expects bindings: 1 = Nodes SSBO, 2 = Mats SSBO (see below).

struct Node {
    uvec2 mask;
    uint base;
    uint meta;
};
layout(std430, binding = 1) readonly buffer Nodes { Node nodes[]; };
layout(std430, binding = 2) readonly buffer Mats { uint mats[]; };
layout(std430, binding = 4) readonly buffer NodeNormals { uint nodeNormals[]; };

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

layout(push_constant) uniform Push {
    vec4 pos;     // camera position (meters)
    vec4 right;
    vec4 up;
    vec4 forward;
    vec4 params;  // x = tan(fovy/2), y = aspect, z = width, w = height
    vec4 misc;    // x = time, y = root size (voxels), z = lod bias, w = debug mode
    vec4 misc2;   // x = beam grid width, y = beam enabled, z = parity, w = cb
    vec4 misc3;   // x = far root idx (bits), y = far offset, z = scale, w = on
} pc;

const float VOXEL_M = 0.0625;
const uint META_LEAF = 1u << 31;
const uint META_HOMOG = 1u << 30;
const int MAX_LEVELS = 12;
const vec3 SUN_DIR = normalize(vec3(0.45, 0.65, 0.3));

// Material table, registered by content (see material.rs).
struct MaterialDef {
    vec3 albedo;
    float variation;
    float macroVar;
    float roughness;
    float emission;
    uint flags;
};
layout(std430, binding = 9) readonly buffer Materials { MaterialDef materials[]; };
const uint MAT_FOLIAGE = 1u;

bool maskHas(uvec2 m, uint b) {
    return ((b < 32u ? m.x >> b : m.y >> (b - 32u)) & 1u) == 1u;
}

uint popBelow(uvec2 m, uint b) {
    uint lo = bitCount(m.x & (b >= 32u ? 0xFFFFFFFFu : (1u << b) - 1u));
    uint hi = (b > 32u) ? bitCount(m.y & ((1u << (b - 32u)) - 1u)) : 0u;
    return lo + hi;
}

// Average albedo, stored sqrt-encoded.
vec3 metaColor(uint meta) {
    vec3 c = vec3(
        float(meta & 0xFFu),
        float((meta >> 8) & 0xFFu),
        float((meta >> 16) & 0xFFu)) / 255.0;
    return c * c;
}

vec3 sky(vec3 d) {
    float t = clamp(d.y * 0.5 + 0.5, 0.0, 1.0);
    vec3 col = mix(vec3(0.80, 0.86, 0.95), vec3(0.22, 0.42, 0.83), pow(t, 0.8));
    float sun = pow(max(dot(d, SUN_DIR), 0.0), 2000.0);
    col += vec3(1.0, 0.9, 0.7) * sun * 20.0;
    return col;
}

#ifndef COMPOSITE
#define COMPOSITE 0
#endif

struct Hit {
    float t;        // voxel units (first contact)
    vec3 color;     // albedo of first hit element
    vec3 normal;    // face normal of first contact
    bool valid;
    uint iters;
    vec3 accum;     // premultiplied shaded radiance (COMPOSITE)
    float trans;    // remaining transmittance (COMPOSITE)
    uint normalIdx; // node whose smooth normal applies to the hit element
    float cellSize; // hit element size (voxels)
    uint matId;     // material of the hit element (0 = an averaged LOD cell)
    bool foliage;   // hit element is (mostly) foliage
    vec3 cellPos;   // hit element origin (voxels, tree space)
};

// Shaded, fogged color of one contribution. `n` may be a face normal, a
// smooth node normal, or a blend of the two.
vec3 shadeCell(vec3 albedo, vec3 n, float faceness, float tM, float altM,
               vec3 skyCol, float shadow, float ao) {
    float ndl = max(dot(n, SUN_DIR), 0.0) * shadow;
    // face tint only makes sense for crisp near-field faces
    // keep the voxel-face read subtle: strong per-face tints made the
    // near/far shading transition sweep as a visible band while panning
    float faceTint = mix(
        1.0,
        n.y > 0.5 ? 1.0 : (n.y < -0.5 ? 0.86 : (abs(n.x) > 0.5 ? 0.95 : 0.91)),
        faceness);
    // cool sky ambient from above, faint warm bounce from below
    vec3 ambient = mix(vec3(0.17, 0.15, 0.13), vec3(0.25, 0.28, 0.33),
                       n.y * 0.5 + 0.5) * ao;
    vec3 col = albedo * (ambient + vec3(1.0, 0.95, 0.82) * ndl * 1.45) * faceTint;
    // aerial perspective, thicker at valley altitudes
    float dens = 0.00006 * exp(-max(altM - 600.0, 0.0) / 1800.0);
    float fog = 1.0 - exp(-tM * dens);
    return mix(col, skyCol, fog);
}

// Trace one ray through the 64-tree starting no earlier than tStart.
// lodK: angular pixel footprint. Elements larger than the footprint are
// descended or hit; subpixel elements are alpha-composited (analytic AA).
Hit traceSVO(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tStart,
             float tLimit, vec3 skyCol) {
    Hit h;
    h.valid = false;
    h.iters = 0u;
    h.t = 0.0;
    h.accum = vec3(0.0);
    h.trans = 1.0;
    h.normalIdx = 0u;
    h.cellSize = 1.0;
    h.matId = 0u;
    h.foliage = false;
    h.cellPos = vec3(0.0);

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
    float tEnter = max(t0, 0.0);
    float t = max(tEnter, tStart);
    if (t1 <= t) return h;

    bool onFace = (t == t0) && (t0 > 0.0);
    int axis = 1;
    if (onFace) {
        if (tMin3.x >= tMin3.y && tMin3.x >= tMin3.z) axis = 0;
        else if (tMin3.y >= tMin3.z) axis = 1;
        else axis = 2;
    }

    // Stack holds only node indices; origin/cell/tMax are recomputed on pop
    // (origins are exact multiples of cell sizes — float math is exact here).
    uint stkNode[MAX_LEVELS];
    int sp = 0;

    uint nodeIdx = rootIdx;
    vec3 origin = vec3(0.0);
    float c = S * 0.25;
    vec3 tDelta = abs(vec3(c) * inv);

    vec3 p = ro + rd * t;
    ivec3 cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
    if (onFace) cell[axis] = istep[axis] > 0 ? 0 : 3;
    vec3 tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;

    Node node = nodes[nodeIdx];

    for (uint iter = 0u; iter < 2048u; iter++) {
        h.iters = iter + 1u;
        if (t > tLimit) return h; // caller continues in a coarser tree
        uint bit = uint(cell.x) + uint(cell.y) * 4u + uint(cell.z) * 16u;
        if (maskHas(node.mask, bit)) {
            bool isLeaf = (node.meta & META_LEAF) != 0u;
            bool isHomog = (node.meta & META_HOMOG) != 0u;
            bool atom = isLeaf || isHomog;
#if COMPOSITE
            // coarsen with accumulated opacity: detail behind haze is invisible
            float F = t * lodK * (1.0 + 2.5 * (1.0 - h.trans));
#else
            float F = t * lodK; // pixel footprint at this depth
#endif
            if (!atom && c > F) {
                // interior child still super-footprint: descend
                uint childIdx = node.base + popBelow(node.mask, bit);
                stkNode[sp] = nodeIdx;
                sp++;
                origin += vec3(cell) * c;
                nodeIdx = childIdx;
                node = nodes[nodeIdx];
                c *= 0.25;
                tDelta *= 0.25;
                p = ro + rd * t;
                cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
                if (onFace) cell[axis] = istep[axis] > 0 ? 0 : 3;
                tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
                continue;
            }
            // resolve element albedo + volume fraction + normal source
            vec3 albedo;
            float volFrac = 1.0;
            uint normalIdx = nodeIdx;
            uint matId = 0u;
            bool foliage;
            if (isHomog) {
                matId = node.base;
                albedo = materials[matId].albedo;
                foliage = (materials[matId].flags & MAT_FOLIAGE) != 0u;
            } else if (isLeaf) {
                uint mi = node.base + popBelow(node.mask, bit);
                matId = (mats[mi >> 2] >> ((mi & 3u) * 8u)) & 0xFFu;
                albedo = materials[matId].albedo;
                foliage = (materials[matId].flags & MAT_FOLIAGE) != 0u;
            } else {
                uint childIdx = node.base + popBelow(node.mask, bit);
                Node ch = nodes[childIdx];
                albedo = metaColor(ch.meta);
                foliage = ((ch.meta >> 24) & 1u) != 0u;
                volFrac = float(bitCount(ch.mask.x) + bitCount(ch.mask.y)) * (1.0 / 64.0);
                normalIdx = childIdx;
            }
            if (!h.valid) {
                h.valid = true;
                h.t = t;
                h.color = albedo;
                h.normal = vec3(0.0);
                h.normal[axis] = -float(istep[axis]);
                h.normalIdx = normalIdx;
                h.cellSize = c;
                h.matId = matId;
                h.foliage = foliage;
                h.cellPos = origin + vec3(cell) * c;
            }
#if COMPOSITE
            // opacity = screen coverage x optical depth through the cell:
            // full crossings of solid cells saturate immediately (fast),
            // grazing corner clips stay fractional (that's the AA)
            float dt = max(min(tMax.x, min(tMax.y, tMax.z)) - t, 0.0);
            float a;
            if (atom && c > F) {
                a = 1.0;
            } else {
                float coverage = min(1.0, (c * c) / (F * F));
                float optical = 1.0 - exp2(-9.0 * volFrac * dt / c);
                a = coverage * optical;
            }
            if (a < 0.02) a = 0.0;
            if (a > 0.0) {
            // blend crisp face normal (near) into smooth node normal (far)
            float faceness = clamp((c / F - 2.0) * (1.0 / 6.0), 0.0, 1.0);
            vec3 fn_ = vec3(0.0);
            fn_[axis] = -float(istep[axis]);
            vec3 n = fn_;
            if (faceness < 0.999) {
                n = normalize(mix(nodeNormal(normalIdx), fn_, faceness));
            }
            float altM = (ro.y + rd.y * t) * VOXEL_M;
            vec3 lit = shadeCell(albedo, n, faceness, t * VOXEL_M, altM, skyCol, 1.0, 1.0);
            h.accum += h.trans * a * lit;
            h.trans *= 1.0 - a;
            if (h.trans < 0.08) {
                h.accum /= (1.0 - h.trans); // renormalize residual
                h.trans = 0.0;
                return h;
            }
            }
            // subpixel contribution absorbed; keep marching
#else
            return h;
#endif
        }
        for (int k = 0; k < MAX_LEVELS; k++) {
            if (tMax.x <= tMax.y && tMax.x <= tMax.z) axis = 0;
            else if (tMax.y <= tMax.z) axis = 1;
            else axis = 2;
            t = tMax[axis];
            tMax[axis] += tDelta[axis];
            cell[axis] += istep[axis];
            onFace = true;
            if (uint(cell[axis]) <= 3u) break;
            if (sp == 0) return h;
            sp--;
            nodeIdx = stkNode[sp];
            c *= 4.0;
            tDelta *= 4.0;
            // parent origin: snap child origin down to the parent node grid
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

// Cheap any-hit occlusion query (sun shadows). Same traversal skeleton as
// traceSVO, binary semantics, no material/normal work. Returns 0 when
// something super-footprint blocks the ray, 1 otherwise. Fails open on
// iteration cap: a wrongly lit pixel beats a flickering black one.
float traceShadow(uint rootIdx, float S, vec3 ro, vec3 rd, float lodK, float tCap,
                  float fFloor) {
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
    float t = max(t0, 0.0);
    if (t1 <= t) return 1.0;

    uint stkNode[MAX_LEVELS];
    int sp = 0;
    uint nodeIdx = rootIdx;
    vec3 origin = vec3(0.0);
    float c = S * 0.25;
    vec3 tDelta = abs(vec3(c) * inv);
    vec3 p = ro + rd * t;
    ivec3 cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
    vec3 tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
    Node node = nodes[nodeIdx];

    for (uint iter = 0u; iter < 512u; iter++) {
        if (t > tCap) return 1.0;
        uint bit = uint(cell.x) + uint(cell.y) * 4u + uint(cell.z) * 16u;
        if (maskHas(node.mask, bit)) {
            bool atom = (node.meta & (META_LEAF | META_HOMOG)) != 0u;
            float F = max(t * lodK, fFloor);
            if (!atom && c > F) {
                uint childIdx = node.base + popBelow(node.mask, bit);
                stkNode[sp] = nodeIdx;
                sp++;
                origin += vec3(cell) * c;
                nodeIdx = childIdx;
                node = nodes[nodeIdx];
                c *= 0.25;
                tDelta *= 0.25;
                p = ro + rd * t;
                cell = clamp(ivec3(floor((p - origin) / c)), ivec3(0), ivec3(3));
                tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
                continue;
            }
            return 0.0;
        }
        for (int k = 0; k < MAX_LEVELS; k++) {
            if (tMax.x <= tMax.y && tMax.x <= tMax.z) {
                t = tMax.x; tMax.x += tDelta.x; cell.x += istep.x;
                if (uint(cell.x) <= 3u) break;
            } else if (tMax.y <= tMax.z) {
                t = tMax.y; tMax.y += tDelta.y; cell.y += istep.y;
                if (uint(cell.y) <= 3u) break;
            } else {
                t = tMax.z; tMax.z += tDelta.z; cell.z += istep.z;
                if (uint(cell.z) <= 3u) break;
            }
            if (sp == 0) return 1.0;
            sp--;
            nodeIdx = stkNode[sp];
            c *= 4.0;
            tDelta *= 4.0;
            vec3 parentOrigin = floor(origin / (4.0 * c)) * (4.0 * c);
            cell = ivec3((origin - parentOrigin) / c);
            origin = parentOrigin;
            tMax = ((vec3(cell) + step01) * c + origin - ro) * inv;
            node = nodes[nodeIdx];
        }
    }
    return 1.0;
}

uint pcgHash(uint v) {
    v = v * 747796405u + 2891336453u;
    v = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (v >> 22u) ^ v;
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

// cosine-ish hemisphere sample around n, decorrelated per pixel and frame
vec3 aoDir(vec3 n, uvec2 pix, uint frame) {
    uint h = pcgHash(pix.x * 1973u + pix.y * 9277u + frame * 26699u);
    uint h2 = pcgHash(h);
    float a = float(h & 0xFFFFu) * (6.2831853 / 65536.0);
    float z = float(h2 & 0xFFFFu) * (2.0 / 65536.0) - 1.0;
    float r = sqrt(max(1.0 - z * z, 0.0));
    vec3 sphere = vec3(r * cos(a), r * sin(a), z);
    return normalize(n + sphere * 0.92);
}

vec3 cameraRay(vec2 uv) {
    return normalize(
        pc.forward.xyz
        + uv.x * pc.params.x * pc.params.y * pc.right.xyz
        + uv.y * pc.params.x * pc.up.xyz);
}
