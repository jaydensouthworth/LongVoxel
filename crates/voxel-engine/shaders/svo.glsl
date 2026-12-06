// Shared sparse-voxel-64-tree traversal. Included by trace.comp / beam.comp.
// Expects bindings: 1 = Nodes SSBO, 2 = Mats SSBO (see below).

struct Node {
    uvec2 mask;
    uint base;
    uint meta;
};
layout(std430, binding = 1) readonly buffer Nodes { Node nodes[]; };
layout(std430, binding = 2) readonly buffer Mats { uint mats[]; };

layout(push_constant) uniform Push {
    vec4 pos;     // camera position (meters)
    vec4 right;
    vec4 up;
    vec4 forward;
    vec4 params;  // x = tan(fovy/2), y = aspect, z = width, w = height
    vec4 misc;    // x = time, y = root size (voxels), z = lod bias, w = debug mode
    vec4 misc2;   // x = beam grid width, y = beam enabled, z/w reserved
} pc;

const float VOXEL_M = 0.0625;
const uint META_LEAF = 1u << 31;
const uint META_HOMOG = 1u << 30;
const int MAX_LEVELS = 12;
const vec3 SUN_DIR = normalize(vec3(0.45, 0.65, 0.3));

const vec3 PALETTE[10] = vec3[10](
    vec3(0.0),
    vec3(0.27, 0.50, 0.22), // 1 grass
    vec3(0.40, 0.30, 0.21), // 2 dirt
    vec3(0.46, 0.46, 0.47), // 3 stone
    vec3(0.93, 0.94, 0.97), // 4 snow
    vec3(0.78, 0.72, 0.52), // 5 sand
    vec3(0.16, 0.34, 0.56), // 6 water
    vec3(0.49, 0.44, 0.40), // 7 rock
    vec3(0.42, 0.57, 0.30), // 8 meadow
    vec3(0.56, 0.52, 0.47)  // 9 scree
);

bool maskHas(uvec2 m, uint b) {
    return ((b < 32u ? m.x >> b : m.y >> (b - 32u)) & 1u) == 1u;
}

uint popBelow(uvec2 m, uint b) {
    uint lo = bitCount(m.x & (b >= 32u ? 0xFFFFFFFFu : (1u << b) - 1u));
    uint hi = (b > 32u) ? bitCount(m.y & ((1u << (b - 32u)) - 1u)) : 0u;
    return lo + hi;
}

vec3 metaColor(uint meta) {
    return vec3(
        float(meta & 0xFFu),
        float((meta >> 8) & 0xFFu),
        float((meta >> 16) & 0xFFu)) / 255.0;
}

vec3 sky(vec3 d) {
    float t = clamp(d.y * 0.5 + 0.5, 0.0, 1.0);
    vec3 col = mix(vec3(0.80, 0.86, 0.95), vec3(0.22, 0.42, 0.83), pow(t, 0.8));
    float sun = pow(max(dot(d, SUN_DIR), 0.0), 2000.0);
    col += vec3(1.0, 0.9, 0.7) * sun * 20.0;
    return col;
}

struct Hit {
    float t;      // voxel units
    vec3 color;   // albedo
    vec3 normal;
    bool valid;
    uint iters;
};

// Trace one ray through the 64-tree starting no earlier than tStart.
// lodK: angular threshold — descent stops when childSize < t * lodK.
Hit traceSVO(vec3 ro, vec3 rd, float lodK, float tStart) {
    Hit h;
    h.valid = false;
    h.iters = 0u;
    h.t = 0.0;

    float S = pc.misc.y;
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

    uint nodeIdx = 0u;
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
        uint bit = uint(cell.x) + uint(cell.y) * 4u + uint(cell.z) * 16u;
        if (maskHas(node.mask, bit)) {
            bool isLeaf = (node.meta & META_LEAF) != 0u;
            bool isHomog = (node.meta & META_HOMOG) != 0u;
            if (isHomog) {
                h.valid = true;
                h.t = t;
                h.color = PALETTE[(node.meta >> 24) & 0x3Fu];
                h.normal = vec3(0.0);
                h.normal[axis] = -float(istep[axis]);
                return h;
            }
            if (isLeaf) {
                uint mi = node.base + popBelow(node.mask, bit);
                uint mat = (mats[mi >> 2] >> ((mi & 3u) * 8u)) & 0xFFu;
                h.valid = true;
                h.t = t;
                h.color = PALETTE[mat];
                h.normal = vec3(0.0);
                h.normal[axis] = -float(istep[axis]);
                return h;
            }
            uint childIdx = node.base + popBelow(node.mask, bit);
            if (c < t * lodK) {
                h.valid = true;
                h.t = t;
                h.color = metaColor(nodes[childIdx].meta);
                h.normal = vec3(0.0);
                h.normal[axis] = -float(istep[axis]);
                return h;
            }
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

vec3 cameraRay(vec2 uv) {
    return normalize(
        pc.forward.xyz
        + uv.x * pc.params.x * pc.params.y * pc.right.xyz
        + uv.y * pc.params.x * pc.up.xyz);
}
