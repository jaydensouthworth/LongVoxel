#version 460
#extension GL_GOOGLE_include_directive : enable
#ifdef MULTISAMPLE
#define RESOLVE_ATLAS
#endif
// A figure this small has its lamps once, from its vertex shader, not at
// every texel under every sample: each of those walks sent a ray to each
// lamp in reach, and they were nine tenths of what drawing these views
// cost (0.26 ms of 0.29 for 650 of them among the market's lanterns at
// 2560x1440, 2026-12-16).
#define FAR_LAMPS
#include "crowd_shade.glsl"
layout(location=0) in vec3 relative;
layout(location=1) in vec2 uv;
layout(location=2) flat in uint imageOffset;
layout(location=3) flat in uint style;
layout(location=4) flat in vec2 heading;
layout(location=5) flat in vec3 eye;
layout(location=7) centroid in vec3 sky;
layout(location=10) flat in uint meshShare;
void main() {
#ifdef MULTISAMPLE
    // Resolve the palette, depth and lighting at the same positions as
    // coverage. A centre texel may be a bright cuff on an otherwise dark
    // sleeve (or air between two fingers). Giving it the entire pixel
    // makes the actor sparkle on every step.
    vec2 x = dFdx(uv)*0.125, y = dFdy(uv)*0.125;
    vec2 a = x+3.*y, b = 3.*x-y;
    uvec4 samples = uvec4(texelOf(imageOffset,uv-a), texelOf(imageOffset,uv+b),
                          texelOf(imageOffset,uv-b), texelOf(imageOffset,uv+a));
    // Reject samples before summing colour and depth. Normalising
    // four contributions by a one-sample mask made changing figures
    // flash up to four times brighter along the mesh boundary.
    if (meshShare != 0u) {
        uint taken = (0xfb910u >> (tierSamples(int(meshShare))*4)) & 15u;
        samples = mix(samples, uvec4(0), notEqual(uvec4(taken)&uvec4(1,2,4,8),uvec4(0)));
    }
    if (all(equal(samples, uvec4(0)))) discard;
    int mask = 0;
    vec3 sum = vec3(0.);
    float depth = 0.;
    for (int i = 0; i < 4; ++i) {
        uint pixel = samples[i];
        if (pixel == 0u) continue;
        // Coalesce duplicates before shading.
        ivec4 same = ivec4(equal(samples, uvec4(pixel)));
        int bits = same.x | (same.y<<1) | (same.z<<2) | (same.w<<3);
        samples &= ~uvec4(-same);
        vec3 normal = worldTurn(decodeNormal(pixel>>8u),heading);
        float relief = (float(pixel>>24u)*(2./255.)-1.) * cp.radius;
        vec3 surface = relative + eye*relief;
        vec4 colour = shadeUnit(surface,normal,pixel&255u,style,0.,sky);
        if (colour.a == 0.) continue;
        mask |= bits;
        sum += colour.rgb * float(bitCount(bits));
        depth = max(depth,bodyDepth(dot(surface,pc.forward.xyz)));
    }
    if (mask == 0) discard;
    gl_SampleMask[0] = mask;
    gl_FragDepth = depth;
    outColor = vec4(sum / float(bitCount(mask)),1.);
#else
    uint pixel = texelOf(imageOffset,uv);
    if (pixel==0u) discard;
    if (meshShare != 0u && tierSamples(int(meshShare)) >= 1) discard;
    vec3 normal = worldTurn(decodeNormal(pixel>>8u),heading);
    float relief = (float(pixel>>24u)*(2./255.)-1.) * cp.radius;
    vec3 surface = relative + eye*relief;
    gl_FragDepth = bodyDepth(dot(surface,pc.forward.xyz));
    outColor = shadeUnit(surface,normal,pixel&255u,style,0.,sky);
#endif
}
