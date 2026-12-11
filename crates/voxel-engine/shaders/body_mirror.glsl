// Dynamic geometry is sampled from this frame's instances. It never enters
// the persistent terrain reflection cache used as a start hint next frame.
#include "body_common.glsl"
#include "body_walk.glsl"
#include "local_sample.glsl"
#include "body_surface.glsl"

struct BodyBounds { vec3 lo; uint end; vec3 hi; uint body; };
layout(std430, set = 1, binding = 5) readonly buffer BodyBoundsTree { BodyBounds bounds[]; };
bool bodyReflectionSample = false;

vec2 rayInterval(vec3 origin, vec3 inv, vec3 lo, vec3 hi) {
    vec3 a = (lo - origin) * inv, b = (hi - origin) * inv;
    vec3 enter = min(a, b), leave = max(a, b);
    return vec2(max(max(enter.x, enter.y), enter.z), min(min(leave.x, leave.y), leave.z));
}

// The exact segment from the mirroring surface to the body. The terrain
// mirror's cached distance is logarithmically quantized and can be from
// a previous frame. A new body may also cross a ray previously seeing sky.
bool bodyVisible(vec3 origin, vec3 dir, float distanceM) {
    float end = distanceM / VOXEL_M - 0.02;
    if (end <= 0.02) return false;
    if (traceOcc(0u, pc.misc.y, origin, dir, 0., 0.02, end, 1., false) == 0.) return false;
    if (pc.misc3.w <= 0.5) return true;
    vec3 low = vec3(pc.nearRoot.xyz);
    vec2 near = rayInterval(origin, 1. / nonzero(dir), low, low + pc.misc.y);
    float scale = pc.misc3.z;
    vec3 farOrigin = origin / scale + pc.farAt.xyz;
    uint far = floatBitsToUint(pc.misc3.x);
    float before = near.x < near.y ? min(near.x, end) : end;
    if (before > 0.02 && traceOcc(far, pc.farAt.w, farOrigin, dir, 0., 0.02 / scale, before / scale, 1., false) == 0.) return false;
    return near.x >= near.y || near.y >= end || traceOcc(far, pc.farAt.w, farOrigin, dir, 0.,
        max(near.y, 0.02) / scale, end / scale, 1., false) > 0.;
}

bool bodyMirror(vec3 origin, vec3 dir, out float distanceM, out vec3 color) {
    vec3 inv = 1. / nonzero(dir);
    distanceM = 1e30;
    uint nearest = 0xFFFFFFFFu, material = 0u;
    ivec3 cell = ivec3(0);
    int axis = 0;
    for (uint i = 0u; i < pp.nodeCount;) {
        BodyBounds node = bounds[pp.nodeBase + i];
        vec2 range = rayInterval(origin, inv, node.lo, node.hi);
        if (range.y < max(range.x, 0.) || range.x >= distanceM) { i = node.end; continue; }
        i++;
        if (node.body == 0xFFFFFFFFu) continue;
        BodyInst b = insts[pp.instanceBase + node.body];
        uint m = uint(b.pos.w);
        ivec3 dims = modelDims(m);
        vec3 ro = (unturn(b.rot, origin - b.pos.xyz) + b.com.xyz) / VOXEL_M;
        vec3 rl = nonzero(unturn(b.rot, dir)), li = 1. / rl;
        vec3 enter = min(-ro * li, (vec3(dims) - ro) * li);
        float from = max(max(enter.x, enter.y), max(enter.z, 0.));
        vec3 leave = max(-ro * li, (vec3(dims) - ro) * li);
        if (min(min(leave.x, leave.y), leave.z) <= from || from * VOXEL_M >= distanceM) continue;
        int face = enter.x >= enter.y && enter.x >= enter.z ? 0 : (enter.y >= enter.z ? 1 : 2);
        float t;
        ivec3 at;
        uint mat;
        if (marchBody(m, dims, ro, rl, li, from, b, face, t, at, mat) && t * VOXEL_M < distanceM) {
            nearest = node.body; material = mat; axis = face; cell = at; distanceM = t * VOXEL_M;
        }
    }
    if (nearest == 0xFFFFFFFFu) return false;
    vec3 world = (pc.pos.xyz + origin) / VOXEL_M;
    if (!bodyVisible(world, dir, distanceM)) return false;
    BodyInst b = insts[pp.instanceBase + nearest];
    uint m = uint(b.pos.w);
    uint sky = 0u;
    for (uint i = 0u; i < 16u; i++) sky += (bodyLight[uint(b.com.w) * LIGHT_WORDS + i] >> 8u) & 1u;
    vec3 ro = (unturn(b.rot, origin - b.pos.xyz) + b.com.xyz) / VOXEL_M;
    float t = distanceM / VOXEL_M;
    color = bodyRadiance(b, m, modelDims(m), ro, nonzero(unturn(b.rot, dir)), axis, t, cell, material,
                         float(sky) / 16., world + dir * t);
    // Resting instances can also be removed before the next visit. Their
    // sample leaves zero history weight for its replacement.
    bodyReflectionSample = true;
    return true;
}
