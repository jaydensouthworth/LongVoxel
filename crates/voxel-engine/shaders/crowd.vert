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
layout(location=4) out float occlusion;
layout(location=6) out float visibility;
layout(std430, set=1,binding=3) readonly buffer Lighting {uint sunlight[];};

float layer(uint bits, vec2 at) {
    vec4 v = vec4((uvec4(bits) >> uvec4(0,1,2,3)) & 1u);
    vec2 x = mix(v.xz,v.yw,at.x);
    return mix(x.x,x.y,at.y);
}

float unitSun(vec3 center) {
    if (pc.sun.y<=0. || dot(normal,pc.sun.xyz)<=0.) return 0.;
    if (vertexSun(center)) return sunVisibility(relative);
    vec3 t = clamp((relative-center)/sunExtent() * 0.5 + 0.5,0.,1.);
    float y = t.y*7.;
    uint low = min(uint(y),6u);
    uint bits = sunlight[gl_InstanceIndex] >> (low*4u);
    return mix(layer(bits,t.xz),layer(bits>>4u,t.xz),y-float(low));
}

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
    // Ease out as details become smaller than a pixel. The distant
    // depth image stores the average silhouette without corner terms.
    float projected = max(cp.extent.x,cp.extent.y)*cp.target.y/pc.params.x;
    float depth = dot(relative,pc.forward.xyz);
    float fade = 1. - smoothstep(projected/128.,projected/38.,depth);
    occlusion = float((face>>11u)&31u)*(0.72/31.)*fade;
    visibility = unitSun(u.position+vec3(0.,cp.centerY,0.));
    gl_Position = projectPoint(relative);
    material = face&255u;
    style = u.style;
}
