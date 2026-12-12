// Evaluate shadow rays at shared vertices. The far quad interpolates
// from foot to shoulder height, independent of the camera's elevation.
#include "svo.glsl"
layout(location=6) out float visibility;

float sunVisibility(vec3 relative) {
    vec3 p = (pc.pos.xyz + relative) / VOXEL_M;
    float cap = (pc.tops.x - p.y) / max(pc.sun.y,0.001);
    if (pc.sun.y <= 0. || cap <= 0.75) return 1.;
    return traceOcc(0u, pc.misc.y, p, pc.sun.xyz, max(pc.sun.w,0.004), 0.25, min(cap,4800.), 0.5, true);
}
