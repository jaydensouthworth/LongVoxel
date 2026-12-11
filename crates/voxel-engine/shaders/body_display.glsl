// The curve of atmo.glsl's tonemap() (without its exposure), and back.
vec3 toDisplay(vec3 x) {
    x = clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
    return pow(x, vec3(1.0 / 2.2));
}

vec3 fromDisplay(vec3 c) {
    vec3 y = pow(clamp(c, 0.0, 0.999), vec3(2.2));
    vec3 A = 2.43 * y - 2.51, B = 0.59 * y - 0.03, C = 0.14 * y;
    return (-B - sqrt(max(B * B - 4.0 * A * C, 0.0))) / (2.0 * A);
}
