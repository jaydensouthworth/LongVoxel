struct BodyBounds { vec3 lo; uint end; vec3 hi; uint body; };
layout(std430, set = 1, binding = 5) readonly buffer BodyBoundsTree { BodyBounds bounds[]; };

vec2 rayInterval(vec3 origin, vec3 inv, vec3 lo, vec3 hi) {
    vec3 a = (lo - origin) * inv, b = (hi - origin) * inv;
    vec3 enter = min(a, b), leave = max(a, b);
    return vec2(max(max(enter.x, enter.y), enter.z), min(min(leave.x, leave.y), leave.z));
}

// Test the candidate's posed voxel geometry. Bounds alone cannot distinguish
// a hole in the model or an empty corner of a rotated box.
bool intersectOpaqueBody(BodyInst b, vec3 origin, vec3 dir, float limit,
                         out float t, out int face, out ivec3 at, out uint mat) {
    uint m = uint(b.pos.w);
    ivec3 dims = modelDims(m);
    vec3 ro = (unturn(b.rot, origin - b.pos.xyz) + b.com.xyz) / VOXEL_M;
    vec3 rl = nonzero(unturn(b.rot, dir)), li = 1. / rl;
    vec3 enter = min(-ro * li, (vec3(dims) - ro) * li);
    float from = max(max(enter.x, enter.y), max(enter.z, 0.));
    vec3 leave = max(-ro * li, (vec3(dims) - ro) * li);
    if (min(min(leave.x, leave.y), leave.z) <= from || from * VOXEL_M >= limit) return false;
    face = enter.x >= enter.y && enter.x >= enter.z ? 0 : (enter.y >= enter.z ? 1 : 2);
    return marchBody(m, dims, ro, rl, li, from, b, face, t, at, mat, true) && t * VOXEL_M < limit;
}

bool bodyBlocksRay(vec3 origin, vec3 dir, float limit, uint skipBody) {
    vec3 inv = 1. / nonzero(dir);
    for (uint i = 0u; i < pp.nodeCount;) {
        BodyBounds node = bounds[pp.nodeBase + i];
        vec2 interval = rayInterval(origin, inv, node.lo, node.hi);
        if (interval.y < max(interval.x, 0.) || interval.x >= limit) {
            i = node.end;
            continue;
        }
        i++;
        if (node.body == 0xFFFFFFFFu || node.body == skipBody) continue;
        float t;
        int face;
        ivec3 at;
        uint mat;
        if (intersectOpaqueBody(insts[pp.instanceBase + node.body], origin, dir,
                                limit, t, face, at, mat)) return true;
    }
    return false;
}

bool bodyBlocksSun(BodyInst receiver, uint self, vec3 origin) {
    int candidate = int(receiver.more.w);
    if (candidate == 0) return false;
    if (candidate > 0) {
        float t;
        int face;
        ivec3 at;
        uint mat;
        return intersectOpaqueBody(insts[pp.instanceBase + uint(candidate - 1)], origin,
                                   pc.sun.xyz, 1e30, t, face, at, mat);
    }
    return bodyBlocksRay(origin, pc.sun.xyz, 1e30, self);
}

#ifdef MESH_RAYS
#include "mesh_query.glsl"
#endif

// Both endpoints use the current camera as their floating origin, in metres.
// Clip at the lamp so a body behind it cannot shadow the receiver.
bool bodyBlocksPointLight(vec3 origin, vec3 lamp, uint skipBody) {
    vec3 segment = lamp - origin;
    float distanceM = length(segment);
    if (distanceM <= 0.0001) return false;
    vec3 dir = segment / distanceM;
    if (bodyBlocksRay(origin, dir, distanceM, skipBody)) return true;
#ifdef MESH_RAYS
    return meshBlocks(origin, dir, distanceM);
#else
    return false;
#endif
}
