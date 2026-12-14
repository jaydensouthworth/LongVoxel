#version 460
#extension GL_GOOGLE_include_directive : enable
#include "body_depth.glsl"
#extension GL_EXT_samplerless_texture_functions : require
layout(binding=0) uniform texture2DMS colour;
layout(binding=1) uniform texture2DMS depth;
layout(location=0) out vec4 outColor;
layout(push_constant) uniform Window {
    vec4 bounds;
    float pixel;
} window;

// Opposing samples on the same sloping patch cancel. Only the local
// crease between layers should darken. Exclude silhouettes and the
// opposite wall of the room. Depth is in the camera's forward direction.
float elevation(ivec2 p, float z, float r2) {
    p = clamp(p, ivec2(window.bounds.xy), ivec2(window.bounds.zw));
    float d = clamp(z-bodyForward(texelFetch(depth,p,0).x), -0.1, 0.1);
    if (d < -0.035) return -1.;
    return d * inversesqrt(r2+d*d) * (1.-smoothstep(0.012,0.056,abs(d)));
}

float crease(ivec2 p, float z, float pitch) {
    const ivec2 offsets[6] = ivec2[6](
        ivec2(3,0),ivec2(0,3),ivec2(4,4),ivec2(-4,4),ivec2(11,1),ivec2(-1,11));
    float sum = 0.;
    for (int i=0; i<6; ++i) {
        ivec2 v = offsets[i];
        float r2 = dot(vec2(v),vec2(v))*pitch*pitch;
        sum += max(elevation(p+v,z,r2)+elevation(p-v,z,r2)-0.15,0.);
    }
    return min(sum*0.08,0.205);
}

void main() {
    ivec2 p = ivec2(gl_FragCoord.xy);
    // Clear samples are black and transparent. The background is already
    // resolved by the terrain pass, so supply premultiplied coverage.
    vec4 sum = texelFetch(colour,p,0) + texelFetch(colour,p,1)
             + texelFetch(colour,p,2) + texelFetch(colour,p,3);
    if (sum.a==0.) discard;
    // Reversed depth. Keep the front surface for subsequent bodies and fog.
    gl_FragDepth = max(max(texelFetch(depth,p,0).r,texelFetch(depth,p,1).r),
                       max(texelFetch(depth,p,2).r,texelFetch(depth,p,3).r));
    float z = bodyForward(gl_FragDepth);
    float pitch = z * window.pixel;
    if (pitch < 0.006 && sum.a == 4.) {
        float contact = crease(p,z,pitch);
        sum.rgb *= 1.-contact*(1.-smoothstep(0.002,0.006,pitch));
    }
    outColor = sum*0.25;
}
