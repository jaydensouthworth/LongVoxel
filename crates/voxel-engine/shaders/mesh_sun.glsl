// Normalised coordinates. Light travels toward larger Z. The projection
// stays orthographic for every camera distance and surface aspect.
mat3 meshSunBasis() {
    vec3 axis = abs(pc.sun.y) < 0.98 ? vec3(0, 1, 0) : vec3(1, 0, 0);
    vec3 x = normalize(cross(axis, pc.sun.xyz));
    vec3 y = cross(pc.sun.xyz, x);
    return mat3(x, y, -pc.sun.xyz);
}

vec3 meshSunPosition(vec3 relative) {
    vec3 p = (relative - pp.volume.xyz) * (0.5 / pp.volume.w);
    return 0.5 + p * meshSunBasis();
}

#ifdef MESH_RECEIVER
layout(set = 1, binding = 7) uniform sampler2D meshDepth;

// One bilinearly filtered depth comparison. Comparing before blending
// prevents a foreground edge from manufacturing an intermediate depth.
float meshShadow(vec3 relative, vec3 normal) {
    if (pp.volume.w <= 0.0 || pc.sun.y <= 0.02) return 0.0;
    float size = float(textureSize(meshDepth, 0).x);
    float texel = 2.0 * pp.volume.w / size;
    vec3 p = meshSunPosition(relative + normal * (texel * 1.25));
    if (any(lessThan(p, vec3(0))) || any(greaterThan(p.xy, vec2(1)))) return 0.0;
    vec4 z = textureGather(meshDepth, p.xy);
    // A cleared texel must also be clear below the caster volume.
    float cutoff = min(p.z - 0.75 / size, 1.0);
    vec4 test = vec4(lessThan(z, vec4(cutoff)));
    vec2 f = fract(p.xy * size - 0.5);
    float coverage = mix(mix(test.w, test.z, f.x), mix(test.x, test.y, f.x), f.y);
    // Fade over the last metre below the local map.
    return coverage * (1.0 - smoothstep(7., 8., (p.z - 1.) * (2.0 * pp.volume.w)));
}
#endif
