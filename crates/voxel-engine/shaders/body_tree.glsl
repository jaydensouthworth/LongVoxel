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

bool bodyBlocksSun(BodyInst receiver, uint self, vec3 origin) {
    int candidate = int(receiver.more.w);
    if (candidate == 0) return false;
    float t;
    int face;
    ivec3 at;
    uint mat;
    if (candidate > 0) {
        return intersectOpaqueBody(insts[pp.instanceBase + uint(candidate - 1)], origin,
                                   pc.sun.xyz, 1e30, t, face, at, mat);
    }
    vec3 inv = 1. / nonzero(pc.sun.xyz);
    for (uint i = 0u; i < pp.nodeCount;) {
        BodyBounds node = bounds[pp.nodeBase + i];
        vec2 range = rayInterval(origin, inv, node.lo, node.hi);
        if (range.y < max(range.x, 0.)) { i = node.end; continue; }
        i++;
        if (node.body == 0xFFFFFFFFu || node.body == self) continue;
        if (intersectOpaqueBody(insts[pp.instanceBase + node.body], origin, pc.sun.xyz,
                                1e30, t, face, at, mat)) return true;
    }
    return false;
}
