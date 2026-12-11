// One RGB9E5 irradiance value in the unused word for each light-cache slot.
vec3 localUnpack(uint v) {
    uvec3 mantissa = uvec3(v, v >> 9u, v >> 18u) & 511u;
    return vec3(mantissa) * exp2(float(v >> 27u) - 24.0);
}
uint localPack(vec3 rgb) {
    rgb = clamp(rgb, vec3(0), vec3(65408.0));
    float peak = max(max(rgb.r, rgb.g), rgb.b);
    // Raise the shared exponent if rounding would carry a mantissa into bit 9.
    float e = max(-15.0, floor(log2(max(peak, exp2(-24.0)))) + 1.0);
    float stepSize = exp2(e - 9.0);
    if (floor(peak / stepSize + 0.5) >= 512.0) { e += 1.0; stepSize *= 2.0; }
    uvec3 m = uvec3(rgb / stepSize + 0.5);
    return m.r | (m.g << 9u) | (m.b << 18u) | (uint(e + 15.0) << 27u);
}
