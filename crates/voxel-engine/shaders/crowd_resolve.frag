#version 460
#extension GL_GOOGLE_include_directive : enable
#include "body_depth.glsl"
#extension GL_EXT_samplerless_texture_functions : require
layout(binding=0) uniform texture2DMS colour;
layout(binding=1) uniform texture2DMS depth;
#ifdef CACHED_RECEIVERS
layout(binding=2) uniform texture2D receivers;
#endif
layout(location=0) out vec4 outColor;
layout(push_constant) uniform Window {
    vec4 bounds;
    float pixel;
} window;

// Opposing samples cancel on a sloping patch. Interleave short
// and long baselines so a mug can darken the board next to its
// foot without also darkening the opposite wall. Centre the depth
// range in metres even as the window resolution and lens change.
float elevation(ivec2 p, float z, float r2, float reach) {
    p = clamp(p, ivec2(window.bounds.xy), ivec2(window.bounds.zw));
    // A rejected world sample is transparent even if it won the early
    // depth test. Treat it exactly like clear depth for nearby creases.
#ifdef CACHED_RECEIVERS
    float depth0 = abs(texelFetch(receivers,p,0).x);
#else
    float depth0 = texelFetch(depth,p,0).x * texelFetch(colour,p,0).a;
#endif
    float d = clamp(z-bodyForward(depth0), -reach, reach);
    float light = d * inversesqrt(r2+d*d);
    return mix(light, d < 0.? -1. : 0., smoothstep(reach*0.28, reach, abs(d)));
}

float crease(ivec2 p, float z, float pitch) {
    // A small, fixed spiral in screen space. No temporal accumulation
    // on this layer: keep contacts still and the cloth free of grain.
    const ivec2 offsets[8] = ivec2[8](
        ivec2( 2,  0),ivec2( 0, 3),ivec2( 3,  3),ivec2( 4, -4),
        ivec2( 7,  2),ivec2(-3, 9),ivec2(10, -4),ivec2( 4, 11));
    float sum=0.;
    for(int i=0;i<8;++i) {
        ivec2 v=offsets[i];
        float rr = dot(vec2(v),vec2(v))*pitch*pitch;
        float reach = 0.034+float(i)*0.022;
        float a = elevation(p+v,z,rr,reach);
        float b = elevation(p-v,z,rr,reach);
        sum += max(0.,a+b-0.14);
    }
    return min(sum*0.092,0.286);
}

void main() {
    ivec2 p = ivec2(gl_FragCoord.xy);
#ifdef CACHED_RECEIVERS
    if (window.pixel<0.) {
        float d=texelFetch(receivers,p,0).x;
        if (d>=0.) discard;
        outColor=vec4(0.);
        gl_FragDepth=-.999*d;
        return;
    }
#endif
    // Clear samples are black and transparent. The background is already
    // resolved by the terrain pass, so supply premultiplied coverage.
    vec4 a = texelFetch(colour,p,0), b = texelFetch(colour,p,1);
    vec4 c = texelFetch(colour,p,2), d = texelFetch(colour,p,3);
    vec4 sum = a + b + c + d;
#ifndef CACHED_RECEIVERS
    if (window.pixel<0.) {
        // Seed reverse Z just behind a fully covered sample. Its max
        // in the actual resolve always wins, even if the surface moved.
        if(sum.a<4.)discard;
        outColor=vec4(0.);
        gl_FragDepth=0.999*texelFetch(depth,p,0).r;
        return;
    }
#endif
    if (sum.a==0.) discard;
    // Early depth can include terrain-rejected samples. Each layer
    // sample has binary alpha, including at partially covered pixels.
    // Keep only visible samples for subsequent bodies, creases and fog.
    gl_FragDepth = max(max(a.a*texelFetch(depth,p,0).r,b.a*texelFetch(depth,p,1).r),
                       max(c.a*texelFetch(depth,p,2).r,d.a*texelFetch(depth,p,3).r));
    float z = bodyForward(gl_FragDepth);
    float pitch = z * window.pixel;
    if (pitch < 0.006 && sum.a == 4.) {
        float contact = crease(p,z,pitch);
        sum.rgb *= 1.-contact*(1.-smoothstep(0.0031,0.006,pitch));
    }
    outColor = sum*0.25;
}
