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
layout(location=5) flat out float coverage;
layout(location=6) out float visibility;
layout(std430, set=1,binding=3) readonly buffer Lighting {uint sunlight[];};
layout(std430, set=1,binding=4) readonly buffer LivePoses {mat3x4 live[];};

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

// A short upright span at the actor's root, independent of pose and
// mesh extents. A riding coat and its satchel fade by exactly the same
// amount. Preserve the subject itself and its immediate surroundings.
float sightCoverage(vec3 root) {
    if (cp.sight.w<=0.) return 1.;
    vec3 aim = cp.sight.xyz + vec3(0,cp.sightHeight,0);
    float along = dot(root.xz,aim.xz);
    float end = dot(aim.xz,aim.xz);
    if (along<=0. || along>=end) return 1.;
    float t = along/end;
    vec3 delta = root - t*aim;
    float side = length(delta.xz);
    float rise = max(0.,abs(delta.y+cp.sightHeight)-0.48);
    float d = length(vec2(side,rise));
    float overlap = 1.-smoothstep(0.27*cp.sight.w,cp.sight.w,d);
    return 1.-0.865*overlap*smoothstep(0.,0.29,(1.-t)*sqrt(end));
}

void main() {
    Unit u = units[gl_InstanceIndex];
    uint part = face>>16u;
    vec3 n = vec3(0), at;
    n[(face>>9u)&3u] = (face&256u) != 0u ? 1. : -1.;
    if ((u.motion & 0x80000000u) != 0u) {
        mat3x4 pose = live[cp.first + (u.motion & 0xffffffu) + part];
        mat3 axes = mat3(pose);
        at = axes * position + vec3(pose[0].w, pose[1].w, pose[2].w);
        // Faces are axis-aligned in part space. Each normal follows
        // exactly one column, even with independent limb lengths.
        n = axes * n;
        n *= inversesqrt(max(dot(n,n), 1e-15));
    } else {
        float t = fract(uintBitsToFloat(u.motion))*64.;
        uint a = uint(t), b = (a+1u)&63u;
        PartPose p = poses[a*cp.parts + part];
        PartPose q = poses[b*cp.parts + part];
        vec4 end = dot(p.rotation,q.rotation) < 0. ? -q.rotation : q.rotation;
        vec4 rotation = normalize(mix(p.rotation,end,fract(t)));
        at = rotate(rotation,position) + mix(p.translation.xyz,q.translation.xyz,fract(t));
        n = rotate(rotation,n);
    }
    normal = worldTurn(n, u.heading);
    relative = u.position + worldTurn(at, u.heading);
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
    coverage = sightCoverage(u.position);
}
