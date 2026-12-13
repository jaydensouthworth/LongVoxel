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
    vec2 target; // size of the frame as it is shown, on the image drawn to (px)
    vec2 origin; // ... and where on that image its corner is
} pp;

layout(location = 0) out float vDist;
layout(location = 1) out vec4 vColor;      // rgb as shown, a = strength
layout(location = 2) out vec2 vAt;         // across (-1..1) and along (0 at its head .. 1), or the splash's square (-1..1)
layout(location = 3) flat out vec3 vShape; // 0 a streak, 1 a splash, 2 a square lying flat, 3 a square facing the eye; how far through its time a splash is; cells across it
layout(location = 4) flat out float vGlow; // how much of its light is added to what is behind
layout(location = 5) flat out float vLace; // a square lying flat: the share of its voxels that show (vShape.y: a number of its own, vShape.z: voxels across)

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

// A square of sides `size` (m) at C (from the camera, m): lying flat, or
// facing the eye. `ring` (0..1; less than 0: no): lying flat, it is drawn
// as a ring, this far spread. False if it is not to be drawn.
bool square(vec3 C, vec2 size, bool flat_, float ring, vec4 color, float glow) {
    vec2 corner = vec2(float(gl_VertexIndex & 1), float(gl_VertexIndex >> 1)) * 2.0 - 1.0;
    vec2 at = corner * size * 0.5;
    vec3 W = C + (flat_ ? vec3(at.x, 0.0, at.y) : pc.right.xyz * at.x + pc.up.xyz * at.y);
    vec3 v = vec3(dot(W, pc.right.xyz), dot(W, pc.up.xyz), dot(W, pc.forward.xyz));
    vec3 vc = vec3(dot(C, pc.right.xyz), dot(C, pc.up.xyz), dot(C, pc.forward.xyz));
    if (vc.z < NEAR || v.z < 0.02) return false;
    vec2 proj = vec2(1.0 / (pc.params.x * pc.params.y), -1.0 / pc.params.x);
    gl_Position = vec4(v.xy * proj, 0.5 * v.z, v.z);
    vDist = length(W);
    // (smaller than a pixel: fainter, not gone)
    float px = max(size.x, size.y) / length(C) * (pp.target.y * 0.5 / pc.params.x);
    vColor = vec4(color.rgb, color.a * clamp(px, 0.15, 1.0));
    vAt = corner;
    vShape = ring >= 0.0 ? vec3(1.0, ring, clamp(floor(size.x / 0.0625 + 0.5), 3.0, 15.0))
                         : vec3(flat_ ? 2.0 : 3.0, 0.0, 0.0);
    vGlow = glow;
    return true;
}

void main() {
    // With the eye under water none of it is drawn: rain, leaves, foam
    // and motes are things of the air and of the surface, laid over the
    // picture as it is - and through the water they would not show as
    // they are (the rain fell in full strength across a look along the
    // lake's bed).
    if (pc.light2.w > 0.5) {
        cull();
        return;
    }
    vLace = 1.0;
    if (pp.mode == 2u) {
        // a simulated particle (pp.draw: which frame's orders it is
        // under): the newest first
        uvec4 win = simFrames[pp.draw].window;
        Particle p = pool[(simHead - 1u - uint(gl_InstanceIndex)) & win.z];
        if (p.velLife.w <= 0.0) {
            cull();
            return;
        }
        EffectParams fx = effectTable[uint(p.misc.x)];
        uint own = uint(p.misc.y);
        float through = clamp(p.posAge.w / p.velLife.w, 0.0, 1.0);
        vec3 P = p.posAge.xyz - simFrames[pp.draw].camTime.xyz;
        float size = mix(fx.size.x, fx.size.y, through) * p.misc.w;
        float mid = fx.keys.x;
        vec4 color = through < mid ? mix(fx.color0, fx.color1, through / mid)
                                   : mix(fx.color1, fx.color2, (through - mid) / (1.0 - mid));
        bool lying = fx.flags.w > 0.5 || p.misc.z > 0.5;
        if (fx.more.x > 0.0) {
            // Lit as the world's voxels are: its colour for what it
            // reflects of the sun (if a ray from it to the sun found the
            // way clear, and no cloud is over it) and of the sky.
            vec2 cs = cloudShade(pc.pos.xyz + P);
            vec3 light = pc.sunColor.rgb * ((lying ? max(pc.sun.y, 0.0) : 0.6) * cs.x * p.aux.x)
                + pc.ambUp.rgb * ((lying ? 1.0 : 0.75) * cs.y);
            color.rgb = mix(color.rgb, tonemap(pow(color.rgb, vec3(2.2)) * light), fx.more.x);
        }
        color.a *= 1.0 - fx.keys.w * (1.0 - p.aux.x);
        if (fx.view.x > 0.0) color.a *= smoothstep(0.4 * fx.view.x, fx.view.x, length(P));
        if (fx.extra.y > 0.0) {
            // The swash. A wave's front is at one depth of water at a
            // time, and that depth lessens: it runs in to the shore. A
            // fleck shows from when the front reaches it, and - one fleck
            // sooner than another - is gone again behind it. At the
            // water's very edge some are always there.
            // (a front is not straight: it is ahead here and behind there
            // along the shore)
            // (two waves over the ground, which is the world's: `w` is
            // from the tree's corner, and how far along each the corner
            // is, is `phase.yz`)
            vec2 w = simOrigin(pp.draw).xz + p.posAge.xz;
            float ph = fract(p.aux.y / fx.extra.y + simFrames[pp.draw].camTime.w * fx.extra.z
                             + 0.16 * sin(w.x * 0.23 + w.y * 0.31 + pc.phase.y) + 0.07 * sin(w.x * 0.9 - w.y * 0.7 + pc.phase.z)
                             + float(own & 255u) * (0.06 / 255.0));
            float foam = max(exp(-5.0 * ph), p.aux.y < 0.045 ? 0.5 : 0.0);
            if (foam < 0.1 + 0.6 * float((own >> 8) & 255u) / 255.0) color.a = 0.0;
            // (brightest at the front)
            color.a *= 0.55 + 0.45 * exp(-9.0 * ph);
        }
        if (color.a <= 0.0) {
            cull();
            return;
        }
        bool ok;
        if (lying) {
            // What lies on the world lies in its grid: whole voxels, at
            // whole voxels. (The origin is a whole number of them.)
            float vox = max(floor(size / VOXEL_M + 0.5), 1.0);
            vec2 c = (floor(p.posAge.xz / VOXEL_M - 0.5 * vox + 0.5) + 0.5 * vox) * VOXEL_M;
            P.xz = c - simFrames[pp.draw].camTime.xz;
            ok = square(P, vec2(vox * VOXEL_M), true, fx.keys.y > 0.5 ? through : -1.0, color, fx.size.w);
            if (ok && fx.keys.y <= 0.5) {
                vShape.yz = vec2(float(own & 4095u), vox);
                vLace = fx.view.y;
            }
        } else if (fx.size.z > 0.0) {
            ok = streak(P, P - p.velLife.xyz * fx.size.z, size, 0.0, color, fx.size.w);
        } else {
            // (tumbling, it shows now its face, now its edge)
            float face = fx.extra.w > 0.0
                ? mix(0.25, 1.0, abs(sin(p.posAge.w * 6.2831853 * fx.extra.w + float(own & 1023u) * 0.0123)))
                : 1.0;
            ok = square(P, vec2(size * face, size), false, -1.0, color, fx.size.w);
            // vShape.z carries the physical radius for a soft particle,
            // and stays zero for the standard square profile.
            if (ok) vShape.yz = vec2(fx.meet.y, fx.meet.z * size * 0.5);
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
        // (kept as a height of the world: see landing.comp)
        land = uintBitsToFloat(l.x) - (pc.pos.y + float(pc.corner[0].y) * VOXEL_M);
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
