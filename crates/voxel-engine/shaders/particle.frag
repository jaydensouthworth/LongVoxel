#version 460
// A particle's pixels (see particle.vert): kept where the particle is
// nearer than what the ray through the pixel found.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"
#include "particle_common.glsl"
// (the gases' picture of the frame: gas.comp)
#define GAS_LAYER_SET 2
#include "gaslayer.glsl"

// this frame's depths, along the ray, in voxels (resolve.comp)
layout(binding = 5, r32f) uniform readonly image2D tOut;

layout(push_constant) uniform Pass {
    uint draw;
    uint mode;
    vec2 target;
    vec2 origin;
} pp;

layout(location = 0) in float vDist;
layout(location = 1) in vec4 vColor;
layout(location = 2) in vec2 vAt;
layout(location = 3) flat in vec3 vShape;
layout(location = 4) flat in float vGlow;
layout(location = 5) flat in float vLace;

// (colour times strength, and how much of what is behind is covered)
layout(location = 0) out vec4 outColor;

void main() {
    // (the frame may have been traced at another size than it is shown at)
    float scene = imageLoad(tOut, ivec2((gl_FragCoord.xy - pp.origin) * pc.params.zw / pp.target)).r * VOXEL_M;
    float glow = vGlow;
    float a;
    vec3 col = vColor.rgb;
    if (vShape.x > 2.5) {
        // a square facing the eye: gone over the last two voxels before
        // a surface
        float radius = vShape.z;
        a = vColor.a * clamp((scene - vDist) / max(0.125, radius), 0.0, 1.0);
        if (radius > 0.0) {
            float falloff = max(0.0, 1.0 - dot(vAt, vAt));
            a *= falloff * falloff;
        }
        // (and, if it is one that shows only against something: gone
        // where nothing stands near behind it - vShape.y metres)
        if (vShape.y > 0.0) a *= 1.0 - smoothstep(0.5 * vShape.y, vShape.y, scene - vDist);
    } else if (vShape.x > 1.5) {
        // a square lying on what it landed on: seen unless something
        // stands in front
        if (vDist > scene + 0.25) discard;
        a = vColor.a;
        if (vLace < 1.0) {
            // lace: of the voxels it covers, only some
            vec2 cell = min(floor((vAt * 0.5 + 0.5) * vShape.z), vShape.z - 1.0);
            uint hsh = pcgHash(uint(cell.x) + uint(cell.y) * 31u + uint(vShape.y) * 977u);
            if (float(hsh & 0xFFFFu) > vLace * 65535.0) discard;
        }
    } else if (vShape.x > 0.5) {
        // A splash: a ring spreading over what the drop landed on, drawn
        // in squares - of the size a voxel is, as everything here is. It
        // lies on the surface: seen unless something stands in front.
        if (vDist > scene + 0.25) discard;
        float cells = vShape.z;
        vec2 cell = (floor((vAt * 0.5 + 0.5) * cells) + 0.5) / cells * 2.0 - 1.0;
        float ring = abs(length(cell) - (0.25 + 0.6 * vShape.y));
        float on = ring < 1.1 / cells ? 1.0 : 0.0;
        // (and at first the drop itself, breaking: the middle square)
        if (vShape.y < 0.35 && max(abs(cell.x), abs(cell.y)) < 1.0 / cells) on = 1.0;
        a = vColor.a * on * (1.0 - vShape.y) * (1.0 - vShape.y);
    } else {
        // A streak: brightest at its head, gone by its tail; crisp at its
        // sides. Gone over the last two voxels before a surface, not at
        // a line.
        float along = vAt.y;
        a = vColor.a * clamp((scene - vDist) * 8.0, 0.0, 1.0)
            * (1.0 - smoothstep(0.75, 1.0, abs(vAt.x))) * mix(1.0, 0.1, along * along);
        col *= mix(1.25, 0.8, along);
    }
    if (pc.gasN.x > 0.0) {
        // What gas stands in front of it hides it. (The gas itself is in
        // the picture already - gas.frag: drawn over it as if it were
        // not there, a blast's sparks and rubble shone at full strength
        // all through its smoke.)
        vec4 dep = textureLod(gasWhere, (gl_FragCoord.xy - pp.origin) / pp.target, 0.0);
        a *= 1.0 - dep.b * gasNearer(dep, vDist);
    }
    if (a < 0.004) discard;
    // some of its light is laid over what is behind, the rest added to it
    outColor = vec4(col * a, a * (1.0 - glow));
}
