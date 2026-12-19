#version 460
#extension GL_GOOGLE_include_directive : enable
#ifdef LIVE_UNDER
#define NEAR_RECEIVE
#define UNDER
#endif
#ifdef UNDER
#extension GL_EXT_samplerless_texture_functions : require
layout(set=2,binding=0) uniform texture2DMS figures;
#endif
#include "frame.glsl"
#include "scene_depth.glsl"
#include "atmo.glsl"
#include "body_depth.glsl"
#include "body_display.glsl"
#include "crowd.glsl"
#ifdef NEAR_RECEIVE
#include "crowd_near.glsl"
#endif
layout(binding=0, rgba16f) uniform readonly image2D frameColor;
layout(location=0) in vec3 relative;
layout(location=1) in vec2 uv;
layout(location=2) flat in uint imageOffset;
layout(location=3) flat in vec4 floorPlane;
layout(location=6) in float visibility;
layout(location=7) flat in float skyOpen;
layout(location=0) out vec4 outColor;
layout(depth_less) out float gl_FragDepth;
float tap(ivec2 p) {
    if (any(greaterThanEqual(uvec2(p),uvec2(32u)))) return 0.;
    uint at = (imageOffset&0x7fffffffu) + 4u + uint(p.y*32+p.x);
    return float(bitCount((views[at]>>20u)&15u)) * .25;
}

float silhouette() {
    vec2 texel = uv*32.-0.5;
    ivec2 p = ivec2(floor(texel));
    vec2 w = fract(texel);
    float a = mix(tap(p),tap(p+ivec2(1,0)),w.x);
    float b = mix(tap(p+ivec2(0,1)),tap(p+ivec2(1,1)),w.x);
    return mix(a,b,w.y);
}

void main() {
    if (visibility <= 0.) discard;
#ifdef UNDER
    // Four occupied samples hide this receiver entirely. Colour alpha
    // excludes samples rejected by terrain after early depth testing.
    // Preserve shadows at silhouettes and through sight fades.
    ivec2 p = ivec2(gl_FragCoord.xy);
    if (texelFetch(figures,p,0).a * texelFetch(figures,p,1).a *
        texelFetch(figures,p,2).a * texelFetch(figures,p,3).a == 1.) discard;
#endif
    float shadow = silhouette();
#ifdef NEAR_RECEIVE
    bool live = (imageOffset&0x80000000u)!=0u;
    if (!live && shadow==0.) discard;
#else
    if (shadow==0.) discard;
#endif
    vec2 at = (gl_FragCoord.xy - cp.origin)/cp.target;
    ivec2 pixel = ivec2(at * pc.params.zw);
    float terrainM = sceneDepth(pixel) * VOXEL_M;
    // A receiver under overlapping projections has exactly one depth.
    // Reconstruct its ray identically for every caster. Interpolating
    // the world position along each quad made ties flicker at the ULP.
    vec3 world = cameraRay(vec2(at.x*2.-1., 1.-at.y*2.)) * terrainM;
    if (abs(dot(floorPlane,vec4(world,1.))) > 0.20) discard;
    vec3 normal = normalize(floorPlane.xyz);
#ifdef NEAR_RECEIVE
    if (live) shadow = 1.-nearOcclusion(world,normal,1.-shadow);
    if (shadow<=0.) discard;
#endif
    // What is left in the shadow is what the ground has without the
    // sun: the part of the sky that is open over the figure casting it,
    // and a twentieth of the sunlight, back from whatever stands round.
    // With the whole sky and nothing else, a walker's shadow on open
    // paving was twice as blue as the shadow of a post beside it (0.32
    // of the lit blue against 0.165, 0.09 of the red against 0.075, in
    // a town market at half past ten, 2026-12-16): the mark
    // of something laid over the picture and not standing in it.
    vec3 sun = pc.sunColor.rgb * max(dot(normal,pc.sun.xyz),0.);
    vec3 sky = skyAmbient(normal) * (0.12 + 0.28*skyOpen) + sun * 0.05;
    vec3 lit = fromDisplay(imageLoad(frameColor,pixel).rgb);
    outColor = vec4(toDisplay(lit * mix(vec3(1.),sky/max(sky+sun,vec3(1e-6)),visibility*shadow)),1.);
    gl_FragDepth = bodyDepth(dot(world,pc.forward.xyz));
}
