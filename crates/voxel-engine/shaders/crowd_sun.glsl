#include "svo.glsl"

// Near the eye keep exact vertex rays. For smaller projected characters
// share a 2 x 8 x 2 lattice of sunlight samples among all moving parts.
bool vertexSun(vec3 center, vec2 extent) {
    float z = dot(center,pc.forward.xyz);
    // A sculpted character can have tens of thousands of vertices.
    // Keep exact samples for close-ups and share the lattice earlier.
    float limit = hasPaint() ? 440. : 144.;
    return extent.y * pc.params.w > z * pc.params.x * limit;
}

vec3 sunExtent(vec2 extent) {
    return vec3(extent.x*0.58,extent.y*0.87,extent.x*0.58);
}

float sunVisibility(vec3 relative) {
    vec3 p = (pc.pos.xyz + relative) / VOXEL_M;
    float cap = (pc.tops.x - p.y) / max(pc.sun.y,0.001);
    if (pc.sun.y <= 0. || cap <= 0.75) return 1.;
    return traceOcc(0u, pc.misc.y, p, pc.sun.xyz, max(pc.sun.w,0.004), 0.25, min(cap,4800.), 0.5, true);
}
