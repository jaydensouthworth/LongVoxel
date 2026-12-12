#version 460
#extension GL_GOOGLE_include_directive : enable
#ifdef MESH_HARDWARE_EARLY
#define MESH_EARLY
#define MESH_HARDWARE
#endif
#ifdef MESH_HARDWARE
#extension GL_EXT_ray_query : require
#endif
#include "frame.glsl"
#include "atmo.glsl"
#include "svo.glsl"
#include "body_common.glsl"
#include "mesh_pass.glsl"
#define MESH_RAYS
#include "body_walk.glsl"
#include "body_tree.glsl"
#define BODY_POINT_SHADOWS
#include "local_sample.glsl"
#define MESH_RECEIVER
#include "mesh_sun.glsl"

#ifdef MESH_EARLY
// The mesh is last, and this depth attachment has no later readers.
// A triangle behind the terrain can still write depth on discard.
// Every fragment it rejects is farther behind that same terrain.
layout(early_fragment_tests) in;
#endif
layout(binding = 5, r32f) uniform readonly image2D tOut;
layout(constant_id = 2) const bool meshPointLights = true;
layout(location = 0) in vec3 relative;
layout(location = 1) in vec3 colour;
layout(location = 2) in vec2 visibility;
layout(location = 0) out vec4 outColor;

void main() {
    // Flat faces follow the deformed surface, including reflected scales.
    vec3 n = normalize(cross(dFdx(relative), dFdy(relative)));
    vec2 at = (gl_FragCoord.xy - pp.origin) / pp.target;
    float distanceM = length(relative);
    if (distanceM > imageLoad(tOut, ivec2(at * pc.params.zw)).r * VOXEL_M) discard;
    if (dot(n, relative) > 0.0) n = -n;
    float direct = max(0.0, dot(n, pc.sun.xyz)) * visibility.x;
    if (direct > 0.0) {
        direct *= 1.0 - meshShadow(relative, n);
        if (pp.nodeCount > 0u && bodyBlocksRay(relative, pc.sun.xyz, 1e30, 0xFFFFFFFFu)) direct = 0.0;
    }
    vec3 light = pc.sunColor.rgb * direct;
    light += skyAmbient(n) * visibility.y + pc.ambDown.rgb * (0.55 * (1.0 - visibility.y));
    if (meshPointLights && pc.localLights.x > 0u) {
        vec3 pos = (pc.pos.xyz + relative) / VOXEL_M;
        light += sampleBodyLocalLights(pos, n, false, relative, 0xFFFFFFFFu);
    }
    vec3 radiance = aerialPerspective(colour * light, relative / distanceM, distanceM);
    outColor = vec4(tonemap(radiance), 1.0);
}
