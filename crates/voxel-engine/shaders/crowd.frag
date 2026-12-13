#version 460
#extension GL_GOOGLE_include_directive : enable
#include "crowd_shade.glsl"
layout(location=0) in vec3 relative;
layout(location=1) flat in vec3 normal;
layout(location=2) flat in uint material;
layout(location=3) flat in uint style;
layout(location=4) in float occlusion;
void main() {
    outColor = shadeUnit(relative, normal, material, style, occlusion);
}
