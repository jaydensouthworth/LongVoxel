// Diffuse illumination of a reflected surface at its world position.
// Requires the atmosphere, weather and reflected-hit helpers.
vec3 mirrorDaylight(uvec2 mg, vec3 at, bool finished) {
    vec3 n = mirrorNormal(mg);
    float sunVis = float(mg.x >> 24) * (1.0 / 255.0);
    float skyVis = float((mg.y >> 14) & 255u) * (1.0 / 255.0);
    if (pc.cloudN.x > 0.0) {
        vec2 under = cloudShade(at);
        sunVis *= under.x;
        skyVis *= under.y;
    }
    float ndl = dot(n, pc.sun.xyz);
    float diff;
    if ((mg.y >> 31) != 0u) {
        // (foliage: as in main)
        diff = clamp((ndl + 0.45) / 1.45, 0.0, 1.0) + 0.22 * max(-ndl, 0.0);
        sunVis += (1.0 - sunVis) * 0.07;
        skyVis += (1.0 - skyVis) * 0.22;
    } else {
        diff = max(ndl, 0.0);
    }
    vec3 bounce = pc.ambDown.rgb * (1.0 - skyVis) * (finished ? 0.19 : 0.55);
    vec3 light = pc.sunColor.rgb * (diff * sunVis) + skyAmbient(n) * skyVis + bounce;
    return light;
}
