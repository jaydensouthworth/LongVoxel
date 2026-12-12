#version 460
#extension GL_GOOGLE_include_directive : enable
#include "frame.glsl"
#include "atmo.glsl"
#include "body_depth.glsl"
#include "body_display.glsl"
#include "crowd.glsl"
layout(binding=5, r32f) uniform readonly image2D tOut;
layout(binding=0, rgba16f) uniform readonly image2D frameColor;
layout(location=0) in vec3 relative;
layout(location=1) in vec2 uv;
layout(location=2) flat in uint imageOffset;
layout(location=3) flat in vec4 floorPlane;
layout(location=6) in float visibility;
layout(location=0) out vec4 outColor;
void main() {
    if (visibility <= 0. || texelOf(imageOffset,uv)==0u) discard;
    vec2 at = (gl_FragCoord.xy - cp.origin)/cp.target;
    ivec2 pixel = ivec2(at * pc.params.zw);
    float terrainM = imageLoad(tOut,pixel).r * VOXEL_M;
    vec3 world = normalize(relative) * terrainM;
    if (abs(dot(floorPlane,vec4(world,1.))) > 0.20) discard;
    vec3 normal = normalize(floorPlane.xyz);
    vec3 sky = skyAmbient(normal);
    vec3 sun = pc.sunColor.rgb * max(dot(normal,pc.sun.xyz),0.);
    vec3 lit = fromDisplay(imageLoad(frameColor,pixel).rgb);
    outColor = vec4(toDisplay(lit * mix(vec3(1.),sky/max(sky+sun,vec3(1e-6)),visibility)),1.);
    gl_FragDepth = bodyDepth(dot(world,pc.forward.xyz));
}
