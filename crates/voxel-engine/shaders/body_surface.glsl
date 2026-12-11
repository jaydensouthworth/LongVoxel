// Specialize the body pipelines at creation so scenes without point lights
// do not carry the per-light voxel walk in either direct or reflected shading.
layout(constant_id = 2) const bool bodyPointLights = true;

// Linear radiance of the same posed body voxel in a direct or reflected ray.
vec3 bodyRadiance(BodyInst b, uint self, uint m, ivec3 dims, vec3 ro, vec3 rl, int axis, float tHit,
                  ivec3 cell, uint mat, float skyVis, vec3 worldHit) {
    vec3 nl = vec3(0.0);
    nl[axis] = -sign(rl[axis]);
    vec3 n = turn(b.rot, nl);
    MaterialDef md = materials[mat];
    // (a grain to each voxel, as the world's have: svo.glsl, voxelShade)
    uint vh = pcgHash(uint(cell.x) * 73856093u ^ uint(cell.y) * 19349663u ^ uint(cell.z) * 83492791u
                      ^ (m + 1u) * 2654435761u);
    float grain = float(vh & 0xFFFFu) * (1.0 / 65535.0) - 0.5;
    vec3 albedo = md.albedo * max(1.0 + md.variation * grain * 1.6, 0.2);

    // The sun: past the body's own voxels, here; past the world's, as
    // bodylight.comp found for the cell of the body's box this is in. (A
    // ray toward the sun from every pixel of a body, every frame, was
    // 1.6 ms of a frame with a heap of thirty in a forest clearing; the
    // world's own surfaces are not lit that way either.)
    float ndl = dot(n, pc.sun.xyz);
    // (leaves, as the world's are lit - shade.comp: light wraps round
    // them and leaks through from behind, they pass some of it on to
    // what they shade, and they are not shaded voxel by voxel by the
    // rest of their own crown, which the world lights as a medium. A
    // tree come down as a body was half as bright as those standing
    // round it.)
    bool leaf = (md.flags & MAT_FOLIAGE) != 0u;
    float diff = leaf ? clamp((ndl + 0.45) / 1.45, 0.0, 1.0) + 0.22 * max(-ndl, 0.0) : max(ndl, 0.0);
    float sunVis = 0.0;
    if ((leaf || ndl > 0.0) && pc.sun.y > 0.0) {
        vec3 from = ro + rl * tHit + nl * 0.5;
        vec3 sl = nonzero(unturn(b.rot, pc.sun.xyz));
        bool own = false;
        if (!leaf && all(greaterThanEqual(from, vec3(0.0))) && all(lessThan(from, vec3(dims)))) {
            int ax = 0;
            float ts;
            ivec3 cs;
            uint ms;
#ifdef BODY_REFLECTIONS
            own = marchBody(m, dims, from, sl, 1.0 / sl, 0.0, b, ax, ts, cs, ms, true);
#else
            own = marchBody(m, dims, from, sl, 1.0 / sl, 0.0, b, ax, ts, cs, ms, false);
#endif
        }
        if (!own) {
            ivec3 lc = clamp(ivec3(floor(from / vec3(dims) * 8.0)), ivec3(0), ivec3(7));
            sunVis = float(bodyLight[uint(b.com.w) * LIGHT_WORDS + lightCell(dims, lc)] & 1u);
        }
    }
    // The other bodies move independently of the receiver's terrain lighting
    // cache. Sample their current voxels at the centre of this voxel face.
    if (sunVis > 0. && b.more.w != 0.) {
        vec3 face = vec3(cell) + 0.5 + nl * 0.5;
        vec3 origin = b.pos.xyz + turn(b.rot, face * VOXEL_M - b.com.xyz);
        if (bodyBlocksSun(b, self, origin)) sunVis = 0.;
    }
#ifdef MESH_RECEIVER
    if (sunVis > 0.) {
        vec3 face = vec3(cell) + 0.5 + nl * 0.5;
        vec3 origin = b.pos.xyz + turn(b.rot, face * VOXEL_M - b.com.xyz);
        sunVis *= 1.0 - meshShadow(origin, vec3(0));
    }
#endif
    if (leaf) {
        sunVis = 0.8 * sunVis + (1.0 - 0.8 * sunVis) * 0.07;
        skyVis += (1.0 - skyVis) * 0.22;
    }
    vec3 bounce = pc.ambDown.rgb * (1.0 - skyVis) * 0.55;
    vec3 light = pc.sunColor.rgb * (diff * sunVis) + skyAmbient(n) * skyVis + bounce;
    if (bodyPointLights && pc.localLights.x > 0u) {
        // Stable within a voxel face as the camera or the light moves. Bias
        // just outside the face, leaving neighbouring voxels able to occlude.
        vec3 face = vec3(cell) + 0.5 + nl * 0.501;
        vec3 origin = b.pos.xyz + turn(b.rot, face * VOXEL_M - b.com.xyz);
        light += sampleBodyLocalLights(worldHit, n, leaf, origin, leaf ? self : 0xFFFFFFFFu);
    }
    vec3 radiance = albedo * light;
    if (md.emission > 0.) radiance += emittedRadiance(md.albedo, md.emission);
    return radiance;
}
