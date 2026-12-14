#version 460
#extension GL_GOOGLE_include_directive : enable
#include "crowd_shade.glsl"
layout(location=0) in vec3 relative;
layout(location=1) in vec2 uv;
layout(location=2) flat in uint imageOffset;
layout(location=3) flat in uint style;
layout(location=4) flat in vec2 heading;
layout(location=5) flat in vec3 eye;
layout(location=7) in vec3 sky;
void main() {
#ifdef MULTISAMPLE
    // Project the four coverage locations into the depth atlas too.
    // Taking only the centre sample hard-cuts every distant silhouette.
    vec2 x = dFdx(uv)*0.125, y = dFdy(uv)*0.125;
    vec2 a = x+3.*y, b = 3.*x-y;
    uvec4 samples = uvec4(texelOf(imageOffset,uv-a), texelOf(imageOffset,uv+b),
                          texelOf(imageOffset,uv-b), texelOf(imageOffset,uv+a));
    ivec4 covered = ivec4(notEqual(samples,uvec4(0)));
    gl_SampleMask[0] = covered.x | (covered.y<<1) | (covered.z<<2) | (covered.w<<3);
    uint pixel = texelOf(imageOffset,uv);
    if (pixel==0u) pixel = max(max(samples.x,samples.y),max(samples.z,samples.w));
#else
    uint pixel = texelOf(imageOffset,uv);
#endif
    if (pixel==0u) discard;
    vec3 normal = worldTurn(decodeNormal(pixel>>8u),heading);
    float relief = (float(pixel>>24u)*(2./255.)-1.) * cp.radius;
    vec3 surface = relative + eye*relief;
    gl_FragDepth = bodyDepth(dot(surface,pc.forward.xyz));
    outColor = shadeUnit(surface,normal,pixel&255u,style,0.,sky);
}
