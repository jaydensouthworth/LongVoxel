#version 460
// Particles (effects.rs): each instance a quad, placed from its number and
// the time (particle_common.glsl). Drawn over the finished frame;
// particle.frag tests it against the depth the rays found.
//
// Two things are drawn of a kind: the particle itself, a streak along its
// fall (mode 0), and what it leaves where it lands, flat on what it
// landed on (mode 1). Mode 2 draws the simulated particles, from the
// ring they are kept in.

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
layout(location = 3) flat out vec3 vShape; // 0 a streak, 1 a splash, 2 a square lying flat, 3 a square facing the eye; how far through its time a splash is; cells across it
layout(location = 4) flat out float vGlow; // how much of its light is added to what is behind

const float NEAR = 0.15;

void cull() {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    vDist = 0.0;
    vColor = vec4(0.0);
    vAt = vec2(0.0);
    vShape = vec3(0.0);
    vGlow = 0.0;
}

// What light there is at P (from the camera, m) for a particle to catch:
// the sky's, and the sun's where no cloud stands in the way. As shown.
vec3 lightAt(vec3 P) {
    vec2 lit = cloudShade(pc.pos.xyz + P);
    return tonemap((pc.ambUp.rgb * 1.5 * lit.y + pc.sunColor.rgb * 0.2 * lit.x) * 0.6);
}

// A streak from `head` back to `tail` (from the camera, m), `width`
// metres wide and never thinner on screen than `least` pixels (0: as
// thin as it is, and fainter the thinner). False if it is not to be
// drawn.
bool streak(vec3 head, vec3 tail, float width, float least, vec4 color, float glow) {
    vec2 half_ = pp.target * 0.5;
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    vec3 v0 = vec3(dot(head, pc.right.xyz), dot(head, pc.up.xyz), dot(head, pc.forward.xyz));
    vec3 v1 = vec3(dot(tail, pc.right.xyz), dot(tail, pc.up.xyz), dot(tail, pc.forward.xyz));
    if (v0.z < NEAR || v1.z < NEAR) return false;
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
    float wTrue = 0.5 * width / dist * (half_.y / pc.params.x);
    float w = max(max(wTrue, 0.5 * least), 0.6);
    float strength = least > 0.0 ? 1.0 : min(wTrue / w, 1.0);
    // (narrowing to its tail)
    float wAt = atTail ? w * 0.45 : w;
    vec2 s = (atTail ? s1 + dirPx * w : s0 - dirPx * w) + nrm * side * wAt;
    gl_Position = vec4(s / half_, 0.5, 1.0);
    vDist = dist;
    vColor = vec4(color.rgb, color.a * strength);
    vAt = vec2(side, atTail ? 1.0 : 0.0);
    vShape = vec3(0.0);
    vGlow = glow;
    return true;
}

// A square of side `size` (m) at C (from the camera, m): lying flat, or
// facing the eye. False if it is not to be drawn.
bool square(vec3 C, float size, bool flat_, vec4 color, float glow) {
    vec2 corner = vec2(float(gl_VertexIndex & 1), float(gl_VertexIndex >> 1)) * 2.0 - 1.0;
    vec3 W = C + (flat_ ? vec3(corner.x, 0.0, corner.y)
                        : pc.right.xyz * corner.x + pc.up.xyz * corner.y) * (0.5 * size);
    vec3 v = vec3(dot(W, pc.right.xyz), dot(W, pc.up.xyz), dot(W, pc.forward.xyz));
    vec3 vc = vec3(dot(C, pc.right.xyz), dot(C, pc.up.xyz), dot(C, pc.forward.xyz));
    if (vc.z < NEAR || v.z < 0.02) return false;
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    gl_Position = vec4(v.xy * proj, 0.5 * v.z, v.z);
    vDist = length(W);
    // (smaller than a pixel: fainter, not gone)
    float px = size / length(C) * (pp.target.y * 0.5 / pc.params.x);
    vColor = vec4(color.rgb, color.a * clamp(px, 0.15, 1.0));
    vAt = corner;
    vShape = vec3(flat_ ? 2.0 : 3.0, 0.0, 0.0);
    vGlow = glow;
    return true;
}

void main() {
    if (pp.mode == 2u) {
        // a simulated particle (pp.draw: which frame's orders it is under)
        uvec4 win = simFrames[pp.draw].window;
        Particle p = pool[(win.x + uint(gl_InstanceIndex)) & win.w];
        if (p.velLife.w <= 0.0) {
            cull();
            return;
        }
        EffectParams fx = effectTable[uint(p.misc.x)];
        float through = p.posAge.w / p.velLife.w;
        vec3 P = p.posAge.xyz - simFrames[pp.draw].camTime.xyz;
        float size = mix(fx.size.x, fx.size.y, through) * p.misc.w;
        vec4 color = mix(fx.color0, fx.color1, through);
        color.a *= smoothstep(0.0, 0.05, through);
        color.rgb *= mix(vec3(1.0), lightAt(P), fx.more.x);
        bool lying = fx.flags.w > 0.5 || p.misc.z > 0.5;
        bool ok;
        if (!lying && fx.size.z > 0.0) {
            ok = streak(P, P - p.velLife.xyz * fx.size.z, size, 0.0, color, fx.size.w);
        } else {
            ok = square(P, size, lying, color, fx.size.w);
        }
        if (!ok) cull();
        return;
    }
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

    vec3 light = lightAt(P);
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
        vGlow = d.misc.w;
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
    float dist = length(head);
    vec4 color = vec4(d.color.rgb * light,
                      d.color.a * (1.0 - smoothstep(0.6 * range, 0.9 * range, dist))
                          * smoothstep(0.5 * near, near, dist));
    if (!streak(head, tail, d.velocity.w, d.misc.z, color, d.misc.w)) cull();
}
