#version 460
#extension GL_EXT_samplerless_texture_functions : require
layout(binding=0) uniform texture2DMS colour;
layout(binding=1) uniform texture2DMS depth;
layout(location=0) out vec4 outColor;
void main() {
    ivec2 p = ivec2(gl_FragCoord.xy);
    // Clear samples are black and transparent. The background is already
    // resolved by the terrain pass, so supply premultiplied coverage.
    vec4 sum = texelFetch(colour,p,0) + texelFetch(colour,p,1)
             + texelFetch(colour,p,2) + texelFetch(colour,p,3);
    if (sum.a==0.) discard;
    outColor = sum*0.25;
    // Reversed depth. Keep the front surface for subsequent bodies and fog.
    gl_FragDepth = max(max(texelFetch(depth,p,0).r,texelFetch(depth,p,1).r),
                       max(texelFetch(depth,p,2).r,texelFetch(depth,p,3).r));
}
