#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "body_depth.glsl"

// Read-only editor layer. Preview geometry never gets into simulation,
// radiance history, the terrain acceleration structure or object picking.
layout(binding = 5, r32f) uniform readonly image2D tOut;
layout(binding = 17, r32f) uniform readonly image2D tNear;
layout(set = 1, binding = 6) uniform sampler2D bodyDepths;
layout(set = 2, binding = 0, std430) readonly buffer Stamp {
    uint data[];
};
layout(push_constant) uniform Ghost {
    vec2 display;
    vec2 offset;
    vec3 origin;
    float unit;
    vec4 inverseRotation;
    uvec3 size;
    uint bodies;
} obj;
layout(location = 0) out vec4 outColor;

vec3 local(vec3 v) {
    vec4 q = obj.inverseRotation;
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}
float largest(vec3 v) { return max(v.x, max(v.y, v.z)); }
float smallest(vec3 v) { return min(v.x, min(v.y, v.z)); }
uint linearIndex(uvec3 v, uvec3 dim) {
    return v.x + dim.x * (v.y + dim.y * v.z);
}

void main() {
    vec2 at = (gl_FragCoord.xy - obj.offset) / obj.display;
    vec3 world = cameraRay((at * 2.0 - 1.0) * vec2(1.0, -1.0));
    vec3 dir = local(world);
    vec3 side = mix(vec3(-1.0), vec3(1.0), greaterThanEqual(dir, vec3(0.0)));
    vec3 rcp = side / max(abs(dir), vec3(1e-8));
    vec3 a = -obj.origin * rcp;
    vec3 b = (vec3(obj.size) - obj.origin) * rcp;
    vec3 near = min(a, b);
    float enter = largest(near);
    float t = max(0.0, enter);
    float end = smallest(max(a, b));
    if (t >= end) discard;

    ivec2 dims = ivec2(pc.params.zw);
    ivec2 ip = clamp(ivec2(at * dims), ivec2(0), dims - 1);
    float held = imageLoad(tNear, ip).r;
    bool rest = (floatBitsToUint(held) & NEAR_AGE_MASK) < NEAR_HOLD_REST / 2u
        && pc.pos.xyz == pc.prevPos.xyz && pc.forward.xyz == pc.prevForward.xyz && pc.up.xyz == pc.prevUp.xyz;
    float scene = (rest ? nearDepth(held) : imageLoad(tOut, ip).r) * VOXEL_M;
    if (obj.bodies != 0u) {
        float z = texelFetch(bodyDepths, ivec2(gl_FragCoord.xy), 0).r;
        if (z > 0.0) scene = min(scene, bodyForward(z) / max(0.0001, dot(world, pc.forward.xyz)));
    }
    end = min(end, (scene + 0.002) / obj.unit);
    if (t >= end) discard;

    vec3 face = -side * vec3(equal(near, vec3(enter)));
    ivec3 cell = clamp(ivec3(floor(obj.origin + t * dir + side * 0.00025)), ivec3(0), ivec3(obj.size)-1);
    uvec3 blocks = (obj.size + 3u) >> 2;
    uint bits = 256u + (obj.size.x * obj.size.y * obj.size.z + 3u) / 4u;
    uint count = obj.size.x + obj.size.y + obj.size.z;
    for (uint i = 0u; i < count; ++i) {
        uvec3 p = uvec3(cell);
        if (any(greaterThanEqual(p, obj.size))) break;
        uint k = linearIndex(p >> 2, blocks);
        bool mixed = (data[bits + k / 32u] & (1u << (k & 31u))) != 0u;
        if (mixed) {
            uint n = linearIndex(p, obj.size);
            uint id = (data[256u + n / 4u] >> (8u * (n & 3u))) & 255u;
            if (id != 0u) {
                vec3 color = unpackUnorm4x8(data[id]).rgb;
                float light = 0.76 + 0.41 * max(0.0, dot(normalize(face), local(normalize(vec3(-1., 2., 1.)))));
                vec3 tint = mix(color * light, vec3(0.39, 0.99, 0.82), 0.25);
                // The guide pipeline expects premultiplied light and transmittance.
                outColor = vec4(tint * 0.72, 0.28);
                return;
            }
        }

        // Advance across the next occupied brick or voxel face. Set the
        // crossed coordinates explicitly to avoid re-entering a cell after
        // a cancellation between a distant ray origin and t * dir.
        ivec3 corner = mixed ? cell : (cell & ~ivec3(3));
        ivec3 plane = corner + max(ivec3(side), ivec3(0)) * (mixed ? 1 : 4);
        vec3 sides = (vec3(plane) - obj.origin) * rcp;
        float stepT = smallest(sides);
        if (stepT >= end) break;
        bvec3 crossed = equal(sides, vec3(stepT));
        ivec3 across = plane + min(ivec3(side), ivec3(0));
        ivec3 next = mixed ? cell : clamp(ivec3(floor(obj.origin + dir * stepT)), corner, corner + 3);
        cell = mix(next, across, crossed);
        face = -side * vec3(crossed);
    }
    discard;
}
