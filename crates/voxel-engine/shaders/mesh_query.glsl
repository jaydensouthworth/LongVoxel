// A moving mesh is queried at its current pose, in camera-relative metres.
// Actor records and the CPU tree share one 32-byte stride in meshTable.
#include "mesh_source.glsl"
layout(std430, set = 1, binding = 9) readonly buffer MeshFrame { uvec4 posed[]; };
layout(std430, set = 1, binding = 10) readonly buffer MeshTable { uvec4 meshTable[]; };

struct MeshHit {
    vec3 normal;
    vec3 colour;
};

// Two-sided triangles. Orient the hit normal against the incoming ray,
// including skinned faces and transforms with a negative determinant.
bool meshFace(vec3 origin, vec3 dir, vec3 a, vec3 b, vec3 c, inout float t,
              out vec3 n, out vec3 weights) {
    vec3 ab = b - a, ac = c - a;
    vec3 p = cross(dir, ac);
    float det = dot(ab, p);
    if (abs(det) < 1e-12) return false;
    vec3 s = origin - a, q = cross(s, ab);
    vec3 uvw = vec3(dot(s,p), dot(dir,q), dot(ac,q)) / det;
    if (uvw.x < 0. || uvw.y < 0. || uvw.x + uvw.y > 1. || uvw.z <= 0.00025 || uvw.z >= t)
        return false;
    t = uvw.z;
    n = cross(ab, ac) * sign(det);
    weights = vec3(1. - uvw.x - uvw.y, uvw.xy);
    return true;
}

bool meshTrace(vec3 origin, vec3 dir, inout float distanceM, bool anyHit, out MeshHit hit) {
    if (pp.meshCount == 0u || distanceM <= 0.00025) return false;
#ifdef MESH_HARDWARE
    // A single identity instance references every posed actor in this
    // frame, one geometry per record. The portable tree starts immediately
    // after this header when the frame doesn't fit the build budget.
    uvec4 header = meshTable[2u * (pp.meshBase - 1u)];
    if (header.w != 0u) {
        rayQueryEXT q;
        uint flags = gl_RayFlagsOpaqueEXT | (anyHit ? gl_RayFlagsTerminateOnFirstHitEXT : 0u);
        rayQueryInitializeEXT(q, accelerationStructureEXT(header.xy), flags, 255u,
                              origin, 0.00025, dir, distanceM);
        while (rayQueryProceedEXT(q)) {}
        if (rayQueryGetIntersectionTypeEXT(q, true) != gl_RayQueryCommittedIntersectionTriangleEXT)
            return false;
        float t = rayQueryGetIntersectionTEXT(q, true);
        if (t >= distanceM) return false;
        if (anyHit) return true;
        distanceM = t;
        uint pos = 2u * (header.z + uint(rayQueryGetIntersectionGeometryIndexEXT(q, true)));
        uvec4 src = meshTable[pos];
        uint verts = meshTable[pos+1u].x;
        uint k = uint(rayQueryGetIntersectionPrimitiveIndexEXT(q, true));
        uvec3 idx = meshTriangle(src.y + k * 3u);
        vec3 a = uintBitsToFloat(posed[verts + idx.x].xyz);
        vec3 b = uintBitsToFloat(posed[verts + idx.y].xyz);
        vec3 c = uintBitsToFloat(posed[verts + idx.z].xyz);
        vec2 uv = rayQueryGetIntersectionBarycentricsEXT(q, true);
        uvec3 base = src.x + idx * 12u;
        vec3 n = cross(b - a, c - a);
        hit.normal = dot(n, dir) > 0. ? -n : n;
        hit.colour = meshTriple(base.x+3u) * (1. - uv.x - uv.y)
                   + meshTriple(base.y+3u) * uv.x + meshTriple(base.z+3u) * uv.y;
        return true;
    }
#endif
    vec3 inv = 1. / nonzero(dir);
    bool found = false;
    for (uint i = 0u; i < pp.meshCount;) {
        uint record = 2u * (pp.meshBase + i);
        uvec4 low = meshTable[record], high = meshTable[record + 1u];
        vec2 range = rayInterval(origin, inv, uintBitsToFloat(low.xyz), uintBitsToFloat(high.xyz));
        if (range.y < max(range.x, 0.) || range.x >= distanceM) { i = low.w; continue; }
        i++;
        if (high.w == ~0u) continue;
        uvec4 src = meshTable[2u * high.w];       // vertices, indices, triangles, joint base
        uvec4 refit = meshTable[2u * high.w+1u];  // posed base, vertices, tree size
        uint root = refit.x + refit.y;
        uint nodes = refit.z;
        for (uint j = 0u; j < max(1u, nodes);) {
            uint begin = 0u, end = src.z;
            if (nodes != 0u) {
                uvec4 lo = posed[root + 2u * j], hi = posed[root + 2u * j + 1u];
                vec2 pair = rayInterval(origin, inv, uintBitsToFloat(lo.xyz), uintBitsToFloat(hi.xyz));
                if (pair.y < max(pair.x, 0.) || pair.x >= distanceM) {
                    j = lo.w;
                    continue;
                }
                j++;
                uint patchId = hi.w;
                if (patchId == ~0u) continue;
                begin = patchId >> 3u;
                end = begin + (patchId & 7u) + 1u;
            } else {
                // Out of temporary refit space. The actor's box passed,
                // so intersect its original geometry with the same skin.
                j++;
            }
            for (uint k = begin; k < end; k++) {
                uvec3 idx = meshTriangle(src.y + k * 3u);
                uvec3 base = src.x + idx * 12u;
                vec3 a, b, c;
                if (nodes != 0u) {
                    a = uintBitsToFloat(posed[refit.x + idx.x].xyz);
                    b = uintBitsToFloat(posed[refit.x + idx.y].xyz);
                    c = uintBitsToFloat(posed[refit.x + idx.z].xyz);
                } else {
                    a = deformVertex(src.w, base.x);
                    b = deformVertex(src.w, base.y);
                    c = deformVertex(src.w, base.z);
                }
                vec3 n, blend;
                if (!meshFace(origin, dir, a, b, c, distanceM, n, blend)) continue;
                if (anyHit) return true;
                found = true;
                hit.normal = n;
                hit.colour = meshTriple(base.x+3u) * blend.x
                           + meshTriple(base.y+3u) * blend.y
                           + meshTriple(base.z+3u) * blend.z;
            }
        }
    }
    return found;
}

bool meshBlocks(vec3 origin, vec3 dir, float limit) {
    MeshHit ignored;
    return meshTrace(origin, dir, limit, true, ignored);
}
