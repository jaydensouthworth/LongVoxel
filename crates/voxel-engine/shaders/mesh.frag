#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "atmo.glsl"
#include "svo.glsl"
#include "local_sample.glsl"

layout(binding = 5, r32f) uniform readonly image2D tOut;
layout(constant_id = 2) const bool meshPointLights = true;
layout(push_constant) uniform Pass {
    vec2 target;
    vec2 origin;
    uint firstJoint;
    uint stride;
} pp;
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
    vec3 light = pc.sunColor.rgb * (max(0.0, dot(n, pc.sun.xyz)) * visibility.x);
    light += skyAmbient(n) * visibility.y + pc.ambDown.rgb * (0.55 * (1.0 - visibility.y));
    if (meshPointLights && pc.localLights.x > 0u) {
        vec3 pos = (pc.pos.xyz + relative) / VOXEL_M;
        light += sampleLocalLights(pos, n, n, 1.0, false, false);
    }
    vec3 radiance = aerialPerspective(colour * light, relative / distanceM, distanceM);
    outColor = vec4(tonemap(radiance), 1.0);
}
