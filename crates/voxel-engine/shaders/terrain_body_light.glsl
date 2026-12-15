// Terrain keeps its static local irradiance. Only a surface with a moving
// body's opaque voxel on the segment to an actual lamp needs a new light sum.
layout(std430, binding = 40) readonly buffer EmissionCache { uint lcEmission[]; };

vec3 terrainBodyLighting(vec3 eyeRay, float t, vec3 normal, bool foliage, uint geom, uint slot, vec3 cached) {
    vec3 relative = eyeRay * (t * VOXEL_M);
    vec3 point = pc.pos.xyz + relative;
    uint faceCode = (geom >> 22u) & 7u;
    vec3 face = vec3(0);
    face[faceCode >> 1u] = (faceCode & 1u) == 0u ? -1. : 1.;
    if ((geom & (1u << 30u)) != 0u) normal = face;
    bool blocked = false;
    for (uint i = 0u; i < pc.localLights.x;) {
        LightNode node = lamps[i++];
        if (node.a.w == 0.) {
            if (any(lessThan(point, node.a.xyz)) || any(greaterThan(point, node.b.xyz)))
                i = floatBitsToUint(node.b.w);
            continue;
        }
        vec3 segment = node.a.xyz - point;
        if (dot(segment, segment) >= node.a.w * node.a.w || (!foliage && dot(normal, segment) <= 0.)) continue;
        if (bodyBlocksPointLight(relative, node.a.xyz - pc.pos.xyz, 0xFFFFFFFFu)) {
            blocked = true;
            break;
        }
    }
    if (!blocked) return cached;
    // Resolve discards history on this sample and gives its replacement full
    // weight when the caster leaves; a stationary terrain cache stays valid.
    posedBodySample = true;
    vec3 indirect = pc.localLights.z != 0u ? localUnpack(lcStoredIndirect(slot, lcEmission[slot])) : vec3(0.);
    // Even a lone coloured lamp cannot remove light from a channel it never lit.
    if (pc.localLights.x == 1u)
        return mix(cached, indirect, greaterThan(lamps[0].b.rgb, vec3(0)));
    bool farTree = (geom & (1u << 29u)) != 0u;
    float cell = exp2(2. * float((geom >> 25u) & 15u));
    vec3 surface = point / VOXEL_M;
    if (farTree) surface = surface / pc.misc3.z + pc.farAt.xyz;
    vec3 occluded;
    vec3 visible = sampleBodyLocalTerms(surface, normal, face, cell, farTree, foliage, relative,
                                        0xFFFFFFFFu, true, occluded);
    // Use a per-channel fraction of the cached direct light. Another lamp's
    // colour and the cache's sampled indirect emission survive independently.
    vec3 share = mix(vec3(1), visible / max(visible + occluded, vec3(1e-20)), greaterThan(occluded, vec3(0)));
    return indirect + max(cached - indirect, vec3(0)) * share;
}
