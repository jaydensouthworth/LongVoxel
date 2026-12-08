#version 460
// Particles (effects.rs): each instance a quad, placed from its number and
// the time (particle_common.glsl). Drawn over the finished frame;
// particle.frag tests it against the depth the rays found.
//
// Two things are drawn of a kind: the particle itself, a streak along its
// fall (mode 0), and what it leaves where it lands, flat on what it
// landed on (mode 1).

#extension GL_GOOGLE_include_directive : enable

#include "frame.glsl"
#include "atmo.glsl"
#include "weather.glsl"
#include "particle_common.glsl"

layout(push_constant) uniform Pass {
    uint draw;   // which of `draws`
    uint mode;   // 0: the particles; 1: their splashes
    vec2 target; // size of the image drawn to (px)
} pp;

layout(location = 0) out float vDist;
layout(location = 1) out vec4 vColor;      // rgb as shown, a = strength
layout(location = 2) out vec2 vAt;         // across (-1..1) and along (0 at its head .. 1), or the splash's square (-1..1)
layout(location = 3) flat out vec3 vShape; // mode, how far through its time a splash is, cells across it

const float NEAR = 0.15;

void cull() {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    vDist = 0.0;
    vColor = vec4(0.0);
    vAt = vec2(0.0);
    vShape = vec3(0.0);
}

void main() {
    ParticleDrawParams d = draws[pp.draw];
    uint n = uint(gl_InstanceIndex);
    uint line, h;
    float k;
    vec3 P = particleAt(d, n, line, k, h);
    float ph = float(h >> 8) * (6.2831853 / 16777216.0);
    float wt = d.boxOrigin.w;
    P += d.misc.y * vec3(sin(wt + ph), 0.0, cos(wt * 0.83 + ph * 1.7));

    // in its zone? (whose edge is ragged)
    vec3 q = P - d.zone.xyz;
    float edge = d.zone.w * (0.8 + 0.2 * float((h >> 4) & 255u) / 255.0);
    if (dot(q.xz, q.xz) >= edge * edge || q.y <= 0.0 || q.y >= d.misc.x) {
        cull();
        return;
    }
    // Behind a cloud? (Clouds are not in the depths the rays found: a
    // particle is hidden if the way to it from the eye passes through a
    // cloud's base - a disc, near enough.)
    for (int c = 0; c < int(pc.cloudN.x); c++) {
        vec3 eye = pc.pos.xyz - pc.cloudA[c].xyz; // from the middle of the base
        float py = eye.y + P.y;
        if (eye.y * py < 0.0) {
            vec2 at = eye.xz + P.xz * (eye.y / (eye.y - py));
            if (dot(at, at) < 0.72 * pc.cloudA[c].w * pc.cloudA[c].w) {
                cull();
                return;
            }
        }
    }

    vec3 vel = d.velocity.xyz * (k / 6.0);
    // where it lands (height from the camera), if that is known
    bool lands = d.cell.y >= 0;
    float land = -1e30;
    bool water = false;
    if (lands) {
        uvec2 l = landings[uint(d.cell.y) + n - uint(d.cell.w)];
        if ((l.y & LAND_VALID) == 0u || (l.y & LAND_LINE) != line) {
            // not found yet for the line it is on: not drawn until it is
            cull();
            return;
        }
        land = uintBitsToFloat(l.x) - pc.pos.y;
        water = (l.y & LAND_WATER) != 0u;
    }

    // what light there is for it to catch: the sky's, and the sun's where
    // no cloud stands in the way
    vec2 lit = cloudShade(pc.pos.xyz + P);
    vec3 light = tonemap((pc.ambUp.rgb * 1.5 * lit.y + pc.sunColor.rgb * 0.2 * lit.x) * 0.6);
    vec2 half_ = pp.target * 0.5;
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    float range = d.boxSize.w, near = d.boxCentre.w;

    if (pp.mode == 1u) {
        // its splash: for a moment after it has gone into what it lands on
        float since = (land - P.y) / max(-vel.y, 1e-3);
        float lasts = water ? d.splash.w : d.splash.y;
        float size = water ? d.splash.z : d.splash.x;
        if (since < 0.0 || since >= lasts || land < -1e29) {
            cull();
            return;
        }
        float through = since / lasts;
        vec3 C = vec3(P.xz + d.velocity.xz / d.velocity.y * (land - P.y), land + 0.03).xzy;
        vec2 corner = vec2(float(gl_VertexIndex & 1), float(gl_VertexIndex >> 1)) * 2.0 - 1.0;
        float r = size * (0.4 + 0.6 * through);
        vec3 W = C + vec3(corner.x, 0.0, corner.y) * r;
        vec3 v = vec3(dot(W, pc.right.xyz), dot(W, pc.up.xyz), dot(W, pc.forward.xyz));
        float dist = length(C);
        if (v.z < NEAR || dist > range) {
            cull();
            return;
        }
        gl_Position = vec4(v.xy * proj, 0.5 * v.z, v.z);
        vDist = length(W);
        float fade = (1.0 - smoothstep(0.6 * range, 0.9 * range, dist));
        vColor = vec4(d.splashColor.rgb * light, d.splashColor.a * fade);
        vAt = corner;
        // (cells across: its ring is drawn in squares the size of a voxel,
        // or of what a voxel is at that distance if that is more)
        float cellsAcross = clamp(floor(2.0 * r / 0.0625 + 0.5), 3.0, 15.0);
        vShape = vec3(1.0, through, cellsAcross);
        return;
    }

    // the particle: a streak from where it is (its head) back along the
    // way it came, cut off where it lands
    vec3 head = P;
    vec3 tail = P - vel * d.travel.w;
    if (lands) {
        if (tail.y < land) {
            cull();
            return;
        }
        if (head.y < land) head = tail + (head - tail) * ((tail.y - land) / (tail.y - head.y));
    }
    vec3 v0 = vec3(dot(head, pc.right.xyz), dot(head, pc.up.xyz), dot(head, pc.forward.xyz));
    vec3 v1 = vec3(dot(tail, pc.right.xyz), dot(tail, pc.up.xyz), dot(tail, pc.forward.xyz));
    if (v0.z < NEAR || v1.z < NEAR) {
        cull();
        return;
    }
    // in pixels from the image's centre
    vec2 s0 = v0.xy / v0.z * proj * half_;
    vec2 s1 = v1.xy / v1.z * proj * half_;
    vec2 along = s1 - s0;
    float len = length(along);
    vec2 dirPx = len > 1e-3 ? along / len : vec2(0.0, 1.0);
    vec2 nrm = vec2(-dirPx.y, dirPx.x);
    bool atTail = (gl_VertexIndex >> 1) == 1;
    float side = float(gl_VertexIndex & 1) * 2.0 - 1.0;
    float dist = length(atTail ? tail : head);
    // half its width on screen: never thinner than the kind's least
    // width, nor than a pixel or so - then fainter in proportion
    float wTrue = 0.5 * d.velocity.w / dist * (half_.y / pc.params.x);
    float w = max(max(wTrue, 0.5 * d.misc.z), 0.6);
    float strength = d.misc.z > 0.0 ? 1.0 : min(wTrue / w, 1.0);
    // (narrowing to its tail)
    float wAt = atTail ? w * 0.45 : w;
    vec2 s = (atTail ? s1 + dirPx * w : s0 - dirPx * w) + nrm * side * wAt;
    gl_Position = vec4(s / half_, 0.5, 1.0);
    vDist = dist;
    vColor = vec4(d.color.rgb * light,
                  d.color.a * strength * (1.0 - smoothstep(0.6 * range, 0.9 * range, dist))
                      * smoothstep(0.5 * near, near, dist));
    vAt = vec2(side, atTail ? 1.0 : 0.0);
    vShape = vec3(0.0, d.misc.w, 0.0);
}
