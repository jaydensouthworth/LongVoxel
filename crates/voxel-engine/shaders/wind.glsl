// The scene's wind (effects.rs), as the passes that show it ask of it:
// the shade pass, for the paler side of leaves and blades a gust turns
// up, and the sway walk, for how far it has their voxels leaning.
// Requires frame.glsl.

// How strong the wind is at p (world metres, x and z): the scene's, and
// more in the zones where it blows harder.
float windStrength(vec2 p) {
    float s = 1.0;
    for (int i = 0; i < int(pc.wind2.z); i++) {
        vec4 z = pc.windZone[i];
        s += z.w * (1.0 - smoothstep(0.6 * z.z, z.z, distance(p, z.xy)));
    }
    return pc.wind.z * s;
}

// The gust passing over p just now: 0 between gusts, 1 at the height of
// one. Gusts are waves that travel with the wind, in runs that a longer
// swell across them lets through. `ahead`: radians further along the
// wave (what stands at p may answer a little early or late).
float gustAt(vec2 p, float ahead) {
    float k = pc.wind2.y / VOXEL_M; // radians a metre
    float along = dot(pc.wind.xy, p);
    float across = dot(vec2(-pc.wind.y, pc.wind.x), p);
    float swell = 0.55 + 0.45 * sin(across * k * 0.37 + along * k * 0.21 - pc.wind2.w);
    return swell * max(sin(along * k - pc.wind.w + ahead), 0.0);
}
