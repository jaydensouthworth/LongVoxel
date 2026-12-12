#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "body_depth.glsl"
#include "crowd.glsl"
#include "crowd_sun.glsl"

layout(location=0) in vec3 position;
layout(location=1) in uint face;

layout(location=0) out vec3 relative;
layout(location=1) flat out vec3 normal;
layout(location=2) flat out uint material;
layout(location=3) flat out uint style;

vec3 rotate(vec4 q, vec3 v) {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

void main() {
    Unit u = units[gl_InstanceIndex];
    float t = fract(u.phase)*64.;
    uint a = uint(t), b = (a+1u)&63u;
    uint part = face>>16u;
    PartPose p = poses[a*cp.parts + part];
    PartPose q = poses[b*cp.parts + part];
    vec4 end = dot(p.rotation,q.rotation) < 0. ? -q.rotation : q.rotation;
    vec4 rotation = normalize(mix(p.rotation,end,fract(t)));
    vec3 offset = mix(p.translation.xyz,q.translation.xyz,fract(t));
    vec3 n = vec3(0);
    n[(face>>9u)&3u] = (face&256u) != 0u ? 1. : -1.;
    normal = worldTurn(rotate(rotation,n), u.heading);
    relative = u.position + worldTurn(rotate(rotation,position) + offset, u.heading);
    visibility = dot(normal,pc.sun.xyz) > 0. ? sunVisibility(relative) : 0.;
    gl_Position = projectPoint(relative);
    material = face&255u;
    style = u.style;
}
