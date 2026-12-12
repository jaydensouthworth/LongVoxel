#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "svo.glsl"
#include "body_depth.glsl"

layout(location = 0) in vec3 position;
layout(location = 1) in vec3 albedo;
layout(location = 2) in uvec4 joint;
layout(location = 3) in vec4 weight;

#include "mesh_skin.glsl"
#include "mesh_pass.glsl"
#include "mesh_sun.glsl"

layout(location = 0) out vec3 relative;
layout(location = 1) out vec3 colour;
layout(location = 2) out vec2 visibility;

void main() {
    relative = meshPosition(pp.firstJoint + gl_InstanceIndex * pp.stride, position, joint, weight);
    if (pp.depthPass != 0u) {
        vec3 p = meshSunPosition(relative);
        gl_Position = vec4(p.xy * 2.0 - 1.0, p.z, 1.0);
        return;
    }
    colour = albedo;
    vec3 v = vec3(dot(relative, pc.right.xyz), dot(relative, pc.up.xyz), dot(relative, pc.forward.xyz));
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    gl_Position = vec4(v.xy * proj, v.z - BODY_NEAR, v.z);

    // Sample the voxel world once per vertex. In the open above the
    // terrain there is nothing to block the sun or sky.
    visibility = vec2(float(pc.sun.y > 0.0), 1.0);
    vec3 pos = (pc.pos.xyz + relative) / VOXEL_M;
    float height = pc.tops.x - pos.y;
    if (height > 0.0) {
        if (pc.sun.y > 0.0) {
            float cap = min(4800.0, height / pc.sun.y);
            visibility.x = traceOcc(0u, pc.misc.y, pos, pc.sun.xyz, max(pc.sun.w, 0.004), 0.25, cap, 0.5, true);
        }
        visibility.y = traceOcc(0u, pc.misc.y, pos, vec3(0, 1, 0), 0.15, 0.5, min(160.0, height), 0.5, false);
    }
}
