// Dielectric finish. GGX and the height-correlated Smith visibility
// term, with pi already folded into the sky and disc irradiance units.
// Keep the lobe wider than an unresolved glint on a voxel edge.
vec3 highlight(MaterialDef m, vec3 n, vec3 view, float sunVis, float skyVis, vec3 local) {
    vec3 sun = pc.sun.xyz;
    float v = clamp(dot(n, view), 0.001, 1.);
    float l = max(dot(n, sun), 0.);
    vec3 halfVec = sun + view;
    halfVec *= inversesqrt(max(1.e-7, dot(halfVec, halfVec)));
    float h = clamp(dot(halfVec, n), 0., 1.);
    float f = m.f0 + (1. - m.f0) * pow(1. - clamp(dot(view, halfVec), 0., 1.), 5.);
    float alpha = max(0.14, m.roughness * m.roughness);
    float a2 = alpha * alpha;
    float q = 1. - (1. - a2) * h * h;
    float d = a2 / (q * q);
    float smith = 0.5 / max(l * sqrt(v*v*(1.-a2)+a2) + v * sqrt(l*l*(1.-a2)+a2), 1.e-6);
    vec3 spec = pc.sunColor.rgb * (min(1.25, l * f * d * smith) * sunVis);
    vec3 r = reflect(-view, n);
    vec3 broad = mix(skyAmbient(r), skyAmbient(n), alpha) * skyVis + local;
    float grazing = max(1. - m.roughness, m.f0);
    return spec + broad * (m.f0 + (grazing - m.f0) * pow(1. - v, 5.)) * (1. - alpha * 0.64);
}
