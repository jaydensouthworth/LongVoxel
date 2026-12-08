// Clouds a scene defines (effects.rs): flat-bottomed heaps of mist, in
// big voxels, that stand in the sky, shade what is under them and, where
// it rains, veil the air beneath. Gathered along each shaded ray from a
// small volume worked out once: they are not in the tree, and cost
// nothing where no ray comes near one.
// Requires frame.glsl and atmo.glsl.

// A cloud's volume, worked out once (effects.rs): of each cell,
// r = how thick its mist is (0: none), g = how much of the sun's light
// reaches it through the rest of the cloud, b = how many cells it is to
// the nearest that has any (over 255). In the top layer, a = how much
// light comes down that column's way through the cloud: its shadow.
// Clouds lie side by side along x.
layout(binding = 31) uniform sampler3D cloudVol;
const ivec3 CLOUD_GRID = ivec3(96, 40, 96);

// How many cells cloud c is in each direction.
ivec3 cloudCells(int c) {
    int across = clamp(int(ceil(2.0 * pc.cloudA[c].w / pc.cloudC[c].w)), 1, CLOUD_GRID.x);
    return ivec3(across, int(pc.cloudB[c].w), across);
}

// The way light comes down under a cloud. (From a sun that stands a good
// deal higher than ours: a cloud that rains is the foot of something
// tall, and it is dark where the rain falls, not a field away from it.)
vec3 cloudLightDir() {
    return normalize(pc.sun.xyz + vec3(0.0, 2.0, 0.0));
}

// How much of the sun, and of the sky, reaches a point p (m) under the
// clouds: x and y, each 1 in the open.
vec2 cloudShade(vec3 p) {
    vec2 s = vec2(1.0);
    for (int c = 0; c < int(pc.cloudN.x); c++) {
        vec3 q = p - pc.cloudA[c].xyz; // from the middle of the base
        float R = pc.cloudA[c].w;
        float H = pc.cloudB[c].x;
        float cell = pc.cloudC[c].w;
        if (q.y >= 0.0) continue;
        // where the way to the light comes up through the cloud's base
        vec3 l = cloudLightDir();
        vec2 at = (q.xz - l.xz * (q.y / l.y) + R) / cell - 0.5;
        ivec3 n = cloudCells(c);
        if (all(greaterThan(at, vec2(-1.0))) && all(lessThan(at, vec2(n.xz)))) {
            // (its shadow, between the four columns around)
            ivec2 i0 = ivec2(floor(at));
            vec2 f = at - vec2(i0);
            float t[4];
            for (int k = 0; k < 4; k++) {
                ivec2 i = i0 + ivec2(k & 1, k >> 1);
                t[k] = any(lessThan(i, ivec2(0))) || any(greaterThanEqual(i, n.xz))
                    ? 1.0
                    : texelFetch(cloudVol, ivec3(CLOUD_GRID.x * c + i.x, CLOUD_GRID.y - 1, i.y), 0).a;
            }
            float through = mix(mix(t[0], t[1], f.x), mix(t[2], t[3], f.x), f.y);
            s.x *= mix(pc.cloudB[c].y, 1.0, through);
        }
        // the share of the sky the cloud takes up from here
        vec3 to = vec3(-q.x, 0.3 * H - q.y, -q.z);
        float d2 = dot(to, to);
        s.y *= 1.0 - 0.7 * (R * R / (R * R + d2)) * max(to.y, 0.0) * inversesqrt(d2);
    }
    return s;
}

// How wet the rain has a point p (m) under the clouds: 0..1.
float cloudWet(vec3 p) {
    float wet = 0.0;
    for (int c = 0; c < int(pc.cloudN.x); c++) {
        if (pc.cloudB[c].z <= 0.0) continue;
        vec3 q = p - pc.cloudA[c].xyz;
        float rv = 0.6 * pc.cloudA[c].w;
        if (q.y < 0.0) wet = max(wet, 1.0 - smoothstep(0.75 * rv, 1.05 * rv, length(q.xz)));
    }
    return wet;
}

// What the clouds do to what is seen along `dir` from `origin` (m), of
// something `len` metres along it (a large number for the sky): its
// radiance comes through as `keep` times itself, plus `add`. (Both are
// given, and not the sum, because the sum can then be undone: the lake's
// mirror reads last frame's image, which has the clouds laid over it as
// the eye saw them, and wants what stood behind them.)
//
// A cloud is not a thing with a surface. Each of its cells is a block of
// mist: it takes some of the light that comes through it from behind and
// gives some of its own - the sun's, as much as gets to that cell through
// the cloud, and the sky's. A ray gathers that cell by cell until
// nothing more shows through: the cloud's edge is its thin cells, its
// body what a few of them add up to, and its underside dark because the
// sun does not reach it.
void cloudAffine(vec3 origin, vec3 dir, float len, out float keep, out vec3 add) {
    keep = 1.0;
    add = vec3(0.0);
    for (int c = 0; c < int(pc.cloudN.x); c++) {
        float R = pc.cloudA[c].w;
        float H = pc.cloudB[c].x;
        float cell = pc.cloudC[c].w;
        vec3 ro = origin - pc.cloudA[c].xyz; // from the middle of the base
        vec3 inv = 1.0 / mix(dir, vec3(1e-6), lessThan(abs(dir), vec3(1e-6)));

        // the cloud's own box, in its cells
        ivec3 n = cloudCells(c);
        vec3 lo = vec3(-R, 0.0, -R), hi = lo + vec3(n) * cell;
        vec3 ta = (lo - ro) * inv, tb = (hi - ro) * inv;
        vec3 tn = min(ta, tb), tf = max(ta, tb);
        float t0 = max(max(tn.x, tn.y), max(tn.z, 0.0));
        float t1 = min(min(tf.x, tf.y), min(tf.z, len));
        float seen = len; // how far the ray gets before the cloud has it
        if (t0 < t1) {
            // Cell by cell through it, a read of the volume a cell. Where
            // the nearest mist is some cells off, that many are passed
            // over in one step.
            float t = t0 + 1e-3 * cell;
            float through = 1.0;  // how much still shows through
            vec3 own = vec3(0.0); // the cloud's light gathered so far
            float first = -1.0;
            // (towards the sun a cloud's thin parts are bright)
            float ahead = pow(max(dot(dir, pc.sun.xyz), 0.0), 6.0);
            vec3 g0 = (ro - lo) / cell, gd = dir / cell; // the ray, in cells
            for (int k = 0; k < 96 && t < t1 && through > 0.03; k++) {
                ivec3 ci = clamp(ivec3(floor(g0 + gd * t)), ivec3(0), n - 1);
                vec4 v = texelFetch(cloudVol, ivec3(CLOUD_GRID.x * c + ci.x, ci.y, ci.z), 0);
                vec3 tx = ((vec3(ci) + vec3(greaterThan(dir, vec3(0.0)))) * cell + lo - ro) * inv;
                float tOut = min(min(tx.x, tx.y), tx.z);
                if (v.r > 0.0) {
                    float takes = 1.0 - exp(-0.11 * v.r * (min(tOut, t1) - t));
                    // (the sky's light, less of it the lower in the cloud)
                    float up = clamp((float(ci.y) + 0.5) * cell / H, 0.0, 1.0);
                    uint h = pcgHash(uint(ci.x * 73856093 ^ ci.y * 19349663 ^ ci.z * 83492791));
                    vec3 light = pc.sunColor.rgb * (v.g * (0.55 + 1.2 * ahead))
                        + mix(pc.ambSide.rgb * 0.45, pc.ambUp.rgb * 0.9, up);
                    own += through * takes * pc.cloudC[c].rgb * light
                        * (0.95 + 0.1 * float(h & 255u) / 255.0);
                    through *= 1.0 - takes;
                    if (first < 0.0) first = t;
                    t = tOut + 1e-3 * cell;
                } else {
                    // (nothing within that many cells: the ray may go
                    // one fewer before it has to look again)
                    t = max(tOut, t + (v.b * 255.0 - 1.0) * cell) + 1e-3 * cell;
                }
            }
            if (first >= 0.0) {
                // (haze between the eye and the cloud, as on anything)
                float got = 1.0 - through;
                keep *= through;
                add = add * through + aerialPerspective(own / max(got, 1e-3), dir, first) * got;
                if (through < 0.5) seen = first;
            }
        }

        // rain under it, seen from outside: the air between the base and
        // the ground, greyed by as much of it as the ray passes through
        float veil = pc.cloudB[c].z;
        if (veil > 0.0) {
            float rv = 0.6 * R;
            // (an upright cylinder: where the ray is within rv of the axis)
            float a = dot(dir.xz, dir.xz);
            float b = dot(ro.xz, dir.xz);
            float cc = dot(ro.xz, ro.xz) - rv * rv;
            float disc = b * b - a * cc;
            if (a > 1e-8 && disc > 0.0) {
                float sq = sqrt(disc);
                float v0 = max((-b - sq) / a, 0.0);
                float v1 = min((-b + sq) / a, seen);
                // ... and below the base
                if (dir.y > 1e-6) v1 = min(v1, -ro.y / dir.y);
                else if (dir.y < -1e-6) v0 = max(v0, -ro.y / dir.y);
                else if (ro.y > 0.0) v1 = v0;
                if (v1 > v0) {
                    // thickest along the axis and thinning to nothing at
                    // the edge
                    vec2 mid = ro.xz + dir.xz * (0.5 * (v0 + v1));
                    float core = 1.0 - dot(mid, mid) / (rv * rv);
                    float through = 1.0 - exp(-veil * (v1 - v0) * 1.5 * core);
                    vec3 grey = (skyAmbient(vec3(0.0, 1.0, 0.0)) * 0.42 + pc.ambSide.rgb * 0.2)
                        * cloudShade(origin + dir * (0.5 * (v0 + v1))).y;
                    keep *= 1.0 - through;
                    add = mix(add, grey, through);
                }
            }
        }
    }
}

// What is seen along `dir` from `origin`, once the clouds are in the way:
// `col` is the radiance of what lies `len` metres along it.
vec3 cloudOverFrom(vec3 col, vec3 origin, vec3 dir, float len) {
    float keep;
    vec3 add;
    cloudAffine(origin, dir, len, keep, add);
    return col * keep + add;
}

vec3 cloudOver(vec3 col, vec3 dir, float len) {
    return cloudOverFrom(col, pc.pos.xyz, dir, len);
}
