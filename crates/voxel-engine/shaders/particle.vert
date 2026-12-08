#version 460
// Particles (effects.rs): each instance a quad, placed from its number and
// the time. Drawn over the finished frame; particle.frag tests it against
// the depth the rays found.
//
// A particle's place is a point of a cube of space, side L, that repeats
// through the world: where it started (from its number) plus how far it
// has travelled since, wrapped into the copy of the cube around a point
// ahead of the camera. Turning or moving the camera changes which copy is
// drawn, never where anything in it is.

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"

layout(push_constant) uniform Draw {
    vec4 boxOrigin; // xyz = the cube's centre, in cubes (fraction only); w = L (m)
    vec4 boxCentre; // xyz = the cube's centre from the camera (m); w = time (s)
    vec4 travel;    // xyz = velocity * time / 6L (fraction only); w = streak time (s)
    vec4 velocity;  // xyz = m/s; w = width (m)
    vec4 zone;      // xyz = the zone's axis at its floor, from the camera (m); w = radius (m)
    vec4 zone2;     // x = height (m), y = wander (m), z = wander (1/s), w = seed
    vec4 color;
    vec4 target;    // xy = size of the image drawn to (px); zw = trace pixels per pixel of it
} dc;

layout(location = 0) out float vDist;
layout(location = 1) out float vAlpha;
layout(location = 2) out float vSide;

void main() {
    uint i = uint(gl_InstanceIndex);
    uint h0 = pcgHash(i * 3u + uint(dc.zone2.w));
    uint h1 = pcgHash(h0 + 1u);
    uint h2 = pcgHash(h1 + 1u);
    uint h3 = pcgHash(h2 + 1u);
    vec3 u = vec3(float(h0), float(h1), float(h2)) * (1.0 / 4294967296.0);
    // (speeds in whole sixths: only then is the fraction of the distance
    // travelled the fraction of a multiple of what was passed in)
    float k = 5.0 + float(h3 % 3u);
    float L = dc.boxOrigin.w;
    vec3 rel = (fract(u + k * dc.travel.xyz - dc.boxOrigin.xyz + 0.5) - 0.5) * L;
    float t = dc.boxCentre.w;
    float ph = float(h3 >> 8) * (6.2831853 / 16777216.0);
    float wt = t * dc.zone2.z * 6.2831853;
    vec3 P = rel + dc.boxCentre.xyz
        + dc.zone2.y * vec3(sin(wt + ph), 0.0, cos(wt * 0.83 + ph * 1.7));

    // in its zone? (whose edge is ragged)
    vec3 q = P - dc.zone.xyz;
    float edge = dc.zone.w * (0.8 + 0.2 * float((h3 >> 4) & 255u) / 255.0);
    bool inside = dot(q.xz, q.xz) < edge * edge && q.y > 0.0 && q.y < dc.zone2.x;

    vec3 P1 = P - dc.velocity.xyz * (k / 6.0) * dc.travel.w; // where it was
    vec3 v0 = vec3(dot(P, pc.right.xyz), dot(P, pc.up.xyz), dot(P, pc.forward.xyz));
    vec3 v1 = vec3(dot(P1, pc.right.xyz), dot(P1, pc.up.xyz), dot(P1, pc.forward.xyz));
    const float NEAR = 0.15;
    vDist = 0.0;
    vAlpha = 0.0;
    vSide = 0.0;
    if (!inside || v0.z < NEAR || v1.z < NEAR) {
        gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        return;
    }
    // in pixels from the image's centre
    vec2 half_ = dc.target.xy * 0.5;
    vec2 f = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x) * half_;
    vec2 s0 = v0.xy / v0.z * f;
    vec2 s1 = v1.xy / v1.z * f;
    vec2 along = s1 - s0;
    float len = length(along);
    vec2 d = len > 1e-3 ? along / len : vec2(0.0, 1.0);
    vec2 n = vec2(-d.y, d.x);
    bool tail = (gl_VertexIndex >> 1) == 1;
    float side = float(gl_VertexIndex & 1) * 2.0 - 1.0;
    float dist = length(tail ? P1 : P);
    // half its width on screen; never thinner than a pixel or so, but
    // fainter in proportion
    float wTrue = 0.5 * dc.velocity.w / dist * (half_.y / pc.params.x);
    float w = max(wTrue, 0.6);
    vec2 s = (tail ? s1 + d * w : s0 - d * w) + n * side * w;
    gl_Position = vec4(s / half_, 0.5, 1.0);
    vDist = dist;
    vAlpha = dc.color.a * min(wTrue / w, 1.0)
        * (1.0 - smoothstep(0.6 * L, 0.9 * L, dist)) * smoothstep(0.3, 1.2, dist);
    vSide = side;
}
