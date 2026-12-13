#version 460
#extension GL_GOOGLE_include_directive : enable
#include "crowd_shade.glsl"
layout(location=0) in vec3 relative;
layout(location=1) in vec3 normal;
layout(location=2) flat in uint material;
layout(location=3) flat in uint style;
layout(location=4) in float occlusion;
layout(location=5) flat in float coverage;
layout(location=7) in float sky;
void main() {
    if (coverage<1.) {
        // Match the same screen-space samples across overlapping layers.
        // Revealed surfaces write depth normally with no transparency sort.
        float noise = fract(52.982 * fract(dot(floor(gl_FragCoord.xy),vec2(0.06711,0.00584))));
        if (noise > coverage) discard;
    }
    outColor = shadeUnit(relative, normalize(normal), material, style, occlusion, sky);
}
