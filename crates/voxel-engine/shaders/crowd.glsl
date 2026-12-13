// Shared with src/crowd.rs and src/crowd/atlas.rs. The model and all
// animation samples are resident. Only the instance array is streamed.
layout(push_constant) uniform CrowdPass {
    vec2 target;
    vec2 origin;
    float centerY;
    float radius;
    uint parts;
    uint first;
    vec2 extent; // horizontal radius and vertical half extent
    uint phases;
    float sightHeight;
    vec4 sight; // eye-relative actor anchor, radius in metres
} cp;

struct Unit {
    vec3 position;
    float phase;
    vec2 heading;
    uint style;
    uint gradient;
};
struct PartPose { vec4 rotation; vec4 translation; };
layout(std430, set = 1, binding = 0) readonly buffer Instances { Unit units[]; };
layout(std430, set = 1, binding = 1) readonly buffer Poses { PartPose poses[]; };
layout(std430, set = 1, binding = 2) readonly buffer Views { uint views[]; };

vec3 worldTurn(vec3 v, vec2 heading) {
    vec2 xz = v.x * heading + v.z * vec2(-heading.y, heading.x);
    return vec3(xz.x, v.y, xz.y);
}

vec4 projectPoint(vec3 relative) {
    vec3 v = vec3(dot(relative, pc.right.xyz), dot(relative, pc.up.xyz), dot(relative, pc.forward.xyz));
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    return vec4(v.xy * proj, BODY_NEAR, v.z);
}

// Direction in the character's own coordinate system. Both orthographic
// axes are reconstructed continuously, even when the view rounds to a pole.
uint viewOf(Unit u, vec3 toward, vec3 right) {
    float c = dot(u.heading, vec2(-right.z, right.x));
    float s = dot(u.heading, right.xz);
    uint yaw = uint(int(round(atan(s,c) * (16.0 / 6.28318530718)))) & 15u;
    uint elev = uint(round(asin(clamp(toward.y, -1., 1.)) * (8.0 / 3.14159265359) + 4.0));
    uint phase = uint(round(fract(u.phase) * float(cp.phases))) & (cp.phases - 1u);
    return ((phase * 9u + elev) * 16u + yaw) * 1028u;
}

vec4 viewRectangle(uint offset) {
    return uintBitsToFloat(uvec4(views[offset],views[offset+1],views[offset+2],views[offset+3]));
}

uint texelOf(uint offset, vec2 uv) {
    uvec2 p = uvec2(clamp(uv*32.0, vec2(0.), vec2(31.)));
    return views[offset + 4u + p.y*32u + p.x];
}
