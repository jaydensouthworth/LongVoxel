#version 460
#extension GL_GOOGLE_include_directive : enable
#include "crowd_shade.glsl"
layout(location=0) in vec3 relative;
layout(location=1) in vec2 uv;
layout(location=2) flat in uint imageOffset;
layout(location=3) flat in uint style;
layout(location=4) flat in vec2 heading;
layout(location=5) flat in vec3 eye;
layout(location=7) in float sky;
void main() {
    uint pixel = texelOf(imageOffset,uv);
    if (pixel==0u) discard;
    vec3 normal = worldTurn(decodeNormal(pixel>>8u),heading);
    float relief = (float(pixel>>24u)*(2./255.)-1.) * cp.radius;
    vec3 surface = relative + eye*relief;
    gl_FragDepth = bodyDepth(dot(surface,pc.forward.xyz));
    outColor = shadeUnit(surface,normal,pixel&255u,style,0.,sky);
}
