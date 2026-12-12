#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "body_depth.glsl"

// Resolved terrain (ray length in voxels) and reverse-Z character depth.
// Neither the world history nor the body's depth receives the guides.
layout(binding = 5, r32f) uniform readonly image2D tOut;
layout(binding = 17, r32f) uniform readonly image2D tNear;
layout(set = 1, binding = 6) uniform sampler2D bodyDepths;
layout(push_constant) uniform Pass {
    vec2 size;
    vec2 offset;
    vec2 phase;
    float distanceM;
    float reach;
    vec2 toZero;
    uint axis;
    uint bodies;
} pp;
layout(location = 0) out vec4 outColor;

vec3 axisColor(uint k) {
    if (k == 0u) return vec3(0.99, 0.45, 0.39);
    if (k == 1u) return vec3(0.38, 0.92, 0.61);
    return vec3(0.39, 0.70, 1.0);
}

// Filter each direction independently. Looking along a plane must not
// dissolve the lines still running cleanly toward the horizon.
vec2 lines(vec2 p, vec2 width, float spacing) {
    vec2 dist = abs(fract(p / spacing + 0.5) - 0.5) * spacing;
    return (1.0 - smoothstep(vec2(0.05), vec2(1.05), dist / width)) *
        (1.0 - smoothstep(vec2(0.06), vec2(0.21), width / spacing));
}

void main() {
    vec2 at = (gl_FragCoord.xy - pp.offset) / pp.size;
    vec3 rd = cameraRay((at * 2.0 - 1.0) * vec2(1.0, -1.0));
    uint n = pp.axis, u = (n + 1u) % 3u, v = (n + 2u) % 3u;
    float d = rd[n];
    float t = pp.distanceM / (abs(d) > 1e-7 ? d : 1e-7);
    vec2 delta = vec2(rd[u], rd[v]) * clamp(t, 0.0, pp.reach * 2.0);
    vec2 width = max(fwidth(delta), vec2(0.000001));
    vec2 resolution = pc.params.zw;
    ivec2 ip = clamp(ivec2(at * resolution), ivec2(0), ivec2(resolution) - 1);
    float pixelAngle = fwidth(d) * max(pp.size.x / resolution.x, pp.size.y / resolution.y);
    if (abs(d) <= 1e-7 || t <= 0.0 || t > pp.reach) discard;

    // Display and trace pixels have different footprints. A traced ray
    // can meet the same floor several metres sooner at grazing angles.
    // Compare normal distances within one jitter footprint. As in the
    // gas compositor, prefer the pixel's own recent rays at rest.
    float held = imageLoad(tNear, ip).r;
    bool rest = (floatBitsToUint(held) & NEAR_AGE_MASK) < NEAR_HOLD_REST / 2u && pc.pos.xyz == pc.prevPos.xyz
        && pc.forward.xyz == pc.prevForward.xyz && pc.up.xyz == pc.prevUp.xyz;
    float scene = (rest ? nearDepth(held) : imageLoad(tOut, ip).r) * VOXEL_M;
    float bias = 0.0005 + scene * pixelAngle * (rest ? 1.15 : 3.25);
    if ((t - scene) * abs(d) > bias) discard;
    if (pp.bodies != 0u) {
        float z = texelFetch(bodyDepths, ivec2(gl_FragCoord.xy), 0).r;
        if (z > 0.0 && bodyForward(z) < t * dot(rd, pc.forward.xyz)) discard;
    }
    vec2 p = delta + pp.phase;
    vec2 fine = 0.14 * lines(p, width, VOXEL_M);
    vec2 sub = 0.23 * lines(p, width, 0.25);
    vec2 major = 0.43 * lines(p, width, 1.0);
    vec2 broad = 0.53 * lines(p, width, 8.0);
    vec2 far = 0.59 * lines(p, width, 64.0);
    vec2 a = max(max(fine, sub), max(major, max(broad, far)));
    vec2 axes = 1.0 - smoothstep(vec2(0.33), vec2(1.42), abs(delta - pp.toZero) / width);
    float accent = max(axes.x, axes.y);
    float alpha = max(max(a.x, a.y), accent * 0.98);
    alpha *= 1.0 - smoothstep(0.68, 1.0, t / pp.reach);
    vec3 ink = mix(vec3(0.71, 0.81, 0.84), axisColor(axes.x > axes.y ? v : u), accent);
    // Shared composite pipeline uses ONE, SRC_ALPHA.
    outColor = vec4(ink * alpha, 1.0 - alpha);
}
