// Dynamic geometry is sampled from this frame's instances. It never enters
// the persistent terrain reflection cache used as a start hint next frame.
#include "body_common.glsl"
#include "body_walk.glsl"
#include "body_tree.glsl"
#define BODY_POINT_SHADOWS
#include "local_sample.glsl"
#include "body_surface.glsl"

bool posedBodySample = false;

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

#ifdef MESH_RAYS
vec3 reflectedMeshLight(MeshHit hit, vec3 relative) {
    vec3 n = normalize(hit.normal);
    vec3 pos = (pc.pos.xyz + relative) / VOXEL_M;
    float height = pc.tops.x - pos.y;
    float direct = pc.sun.y > 0. ? max(0., dot(n, pc.sun.xyz)) : 0.;
    float sky = 1.;
    if (height > 0.) {
        if (direct > 0.) direct *= traceOcc(0u, pc.misc.y, pos, pc.sun.xyz,
            max(pc.sun.w, 0.004), 0.25, min(4800., height / pc.sun.y), 0.5, true);
        sky = traceOcc(0u, pc.misc.y, pos, vec3(0, 1, 0), 0.15, 0.5, min(160., height), 0.5, false);
    }
    if (direct > 0. && (bodyBlocksRay(relative, pc.sun.xyz, 1e30, ~0u)
            || meshBlocks(relative, pc.sun.xyz, 1e30))) direct = 0.;
    vec3 light = pc.sunColor.rgb * direct + skyAmbient(n) * sky + pc.ambDown.rgb * (0.55 * (1. - sky));
    if (bodyPointLights && pc.localLights.x > 0u)
        light += sampleBodyLocalLights(pos, n, false, relative, ~0u);
    return hit.colour * light;
}
#endif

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
        int face;
        float t;
        ivec3 at;
        uint mat;
        if (intersectOpaqueBody(b, origin, dir, distanceM, t, face, at, mat)) {
            nearest = node.body; material = mat; axis = face; cell = at; distanceM = t * VOXEL_M;
        }
    }
    vec3 world = (pc.pos.xyz + origin) / VOXEL_M;
#ifdef MESH_RAYS
    MeshHit mesh;
    if (meshTrace(origin, dir, distanceM, false, mesh)) {
        if (!bodyVisible(world, dir, distanceM)) return false;
        color = reflectedMeshLight(mesh, origin + dir * distanceM);
        posedBodySample = true;
        return true;
    }
#endif
    if (nearest == 0xFFFFFFFFu) return false;
    if (!bodyVisible(world, dir, distanceM)) return false;
    BodyInst b = insts[pp.instanceBase + nearest];
    uint m = uint(b.pos.w);
    uint sky = 0u;
    for (uint i = 0u; i < 16u; i++) sky += (bodyLight[uint(b.com.w) * LIGHT_WORDS + i] >> 8u) & 1u;
    vec3 ro = (unturn(b.rot, origin - b.pos.xyz) + b.com.xyz) / VOXEL_M;
    float t = distanceM / VOXEL_M;
    color = bodyRadiance(b, nearest, m, modelDims(m), ro, nonzero(unturn(b.rot, dir)), axis, t, cell, material,
                         float(sky) / 16., world + dir * t);
    // Resting instances can also be removed before the next visit. Their
    // sample leaves zero history weight for its replacement.
    posedBodySample = true;
    return true;
}
