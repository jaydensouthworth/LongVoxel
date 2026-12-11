#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "atmo.glsl"
#include "svo.glsl"
#include "body_depth.glsl"
#include "body_display.glsl"
#include "mesh_pass.glsl"
#define MESH_RECEIVER
#include "mesh_sun.glsl"

layout(binding = 5, r32f) uniform readonly image2D tOut;
layout(binding = 0, rgba16f) uniform readonly image2D frameColor;
layout(location = 0) out vec4 outColor;

void main() {
    vec2 at = (gl_FragCoord.xy - pp.origin) / pp.target;
    ivec2 pixel = ivec2(at * pc.params.zw);
    float d = imageLoad(tOut, pixel).r;
    if (d > 1e29) discard;
    vec3 rd = cameraRay((at * 2.0 - 1.0) * vec2(1, -1));
    vec3 relative = rd * (d * VOXEL_M);
    float shade = meshShadow(relative, vec3(0));
    if (shade <= 0.0) discard;
    // Terrain hidden from the sun by the world already has a shadow.
    vec3 p = (pc.pos.xyz + relative) / VOXEL_M;
    float cap = min((pc.tops.x - p.y) / pc.sun.y, 4800.0);
    if (cap > 0.75) {
        shade *= traceOcc(0u, pc.misc.y, p - rd * 0.05, pc.sun.xyz, 0.004, 0.5, cap, 0.5, true);
        if (shade <= 0.0) discard;
    }
    vec3 sky = skyAmbient(vec3(0,1,0)) * 0.85;
    vec3 sun = pc.sunColor.rgb * max(pc.sun.y, 0.15);
    vec3 lit = fromDisplay(imageLoad(frameColor, pixel).rgb);
    vec3 factor = sky / max(sky + sun, vec3(1e-6));
    outColor = vec4(toDisplay(lit * mix(vec3(1), factor, shade)), 1.0);
    gl_FragDepth = bodyDepth(dot(relative, pc.forward.xyz));
}
