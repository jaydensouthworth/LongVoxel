// Clouds a scene defines (effects.rs): flat-bottomed heaps of big voxels
// that stand in the sky, shade what is under them and, where it rains,
// veil the air beneath. Worked out along each shaded ray: they are not in
// the tree, and cost nothing where no ray comes near one.
// Requires frame.glsl and atmo.glsl.

const int CLOUD_PUFFS = 8; // to a cloud (effects.rs)

// A cloud is the cells of a grid whose centres lie inside one of its
// heaps: ellipsoids, cut off flat at the base. How far it is at least
// from q (m, from the middle of the base) to the nearest of them;
// negative inside.
float cloudDist(int c, vec3 q) {
    float d = 1e9;
    for (int i = c * CLOUD_PUFFS; i < (c + 1) * CLOUD_PUFFS; i++) {
        vec3 v = q - pc.puffA[i].xyz;
        float rh = pc.puffA[i].w, rv = pc.puffB[i].x;
        v.y *= rh / rv;
        d = min(d, (length(v) - rh) * min(1.0, rv / rh));
    }
    return max(d, -q.y);
}

// What makes a heap of ellipsoids a cloud: its surface pushed out here
// and drawn in there, smoothly, over a few cells' breadth. 0..1 at q (m).
float cloudLump(vec3 q, float breadth) {
    vec3 p = q / breadth;
    ivec3 i = ivec3(floor(p));
    vec3 f = p - vec3(i);
    f = f * f * (3.0 - 2.0 * f);
    float v[8];
    for (int k = 0; k < 8; k++) {
        ivec3 o = i + ivec3(k & 1, (k >> 1) & 1, k >> 2);
        v[k] = float(pcgHash(uint(o.x * 73856093 ^ o.y * 19349663 ^ o.z * 83492791)) & 1023u)
            * (1.0 / 1023.0);
    }
    return mix(mix(mix(v[0], v[1], f.x), mix(v[2], v[3], f.x), f.y),
               mix(mix(v[4], v[5], f.x), mix(v[6], v[7], f.x), f.y), f.z);
}

// The way light comes down under a cloud. (From a sun that stands
// somewhat higher than ours: a cloud that rains is the foot of something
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
        if (q.y >= 0.5 * H) continue;
        vec3 l = cloudLightDir();
        // where the way to the light passes through the cloud: three
        // heights of it
        vec3 mid = q + l * ((0.4 * H - q.y) / l.y);
        if (dot(mid.xz, mid.xz) < 1.3 * R * 1.3 * R) {
            float d = 1e9;
            for (int j = 0; j < 3; j++) {
                float h = (0.12 + 0.3 * float(j)) * H;
                if (h > q.y) d = min(d, cloudDist(c, q + l * ((h - q.y) / l.y)));
            }
            // (a cloud's edge is thin: its shadow has no edge to speak of)
            s.x *= mix(pc.cloudB[c].y, 1.0, smoothstep(-5.0 * cell, 7.0 * cell, d));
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

// What is seen along `dir` from `origin` (m), once the clouds are in the
// way: `col` is the radiance of what lies `len` metres along it (pass a
// large number for the sky).
//
// A cloud is not a thing with a surface. Each of its cells is a block of
// mist: it takes some of the light that comes through it from behind and
// gives some of its own - the sun's, as much as gets to that cell through
// the cloud, and the sky's. A ray gathers that cell by cell until
// nothing more shows through: the cloud's edge is its thin cells, its
// body what a few of them add up to, and its underside dark because the
// sun does not reach it.
vec3 cloudOverFrom(vec3 col, vec3 origin, vec3 dir, float len) {
    for (int c = 0; c < int(pc.cloudN.x); c++) {
        float R = pc.cloudA[c].w;
        float H = pc.cloudB[c].x;
        float cell = pc.cloudC[c].w;
        vec3 ro = origin - pc.cloudA[c].xyz; // from the middle of the base
        vec3 inv = 1.0 / mix(dir, vec3(1e-6), lessThan(abs(dir), vec3(1e-6)));

        // the cloud's own box
        vec3 lo = vec3(-R, 0.0, -R), hi = vec3(R, H, R);
        vec3 ta = (lo - ro) * inv, tb = (hi - ro) * inv;
        vec3 tn = min(ta, tb), tf = max(ta, tb);
        float t0 = max(max(tn.x, tn.y), max(tn.z, 0.0));
        float t1 = min(min(tf.x, tf.y), min(tf.z, len));
        float seen = len; // how far the ray gets before the cloud has it
        if (t0 < t1) {
            // Cell by cell through it. Where the nearest cloud is a way
            // off, that much of the ray is passed over in one step.
            float t = t0 + 1e-3 * cell;
            // (how far the lumps move its surface, at most, and how broad
            // they are: broad enough that none comes away from the body)
            float lump = 0.055 * R, breadth = 0.2 * R;
            float through = 1.0;  // how much still shows through
            vec3 own = vec3(0.0); // the cloud's light gathered so far
            float first = -1.0;
            // (towards the sun a cloud's thin parts are bright)
            float ahead = pow(max(dot(dir, pc.sun.xyz), 0.0), 6.0);
            for (int k = 0; k < 72 && t < t1 && through > 0.03; k++) {
                ivec3 ci = ivec3(floor((ro + dir * t) / cell));
                vec3 centre = (vec3(ci) + 0.5) * cell;
                float d = cloudDist(c, centre);
                float inside = -1.0; // how deep in the cloud the cell is (m)
                if (d < lump && centre.y > 0.0) {
                    inside = -(d + lump * (1.0 - 2.0 * cloudLump(centre, breadth)));
                }
                vec3 tx = ((vec3(ci) + vec3(greaterThan(dir, vec3(0.0)))) * cell - ro) * inv;
                float tOut = min(min(tx.x, tx.y), tx.z);
                if (inside > 0.0) {
                    // thin at the cloud's edge, thick two cells in
                    float thick = 0.11 * clamp(0.3 + inside / (2.0 * cell), 0.3, 1.0);
                    float takes = 1.0 - exp(-thick * (min(tOut, t1) - t));
                    // how much cloud lies between this cell and the sun
                    float between = 0.0;
                    for (int j = 0; j < 2; j++) {
                        float sd = cell * (2.5 + 9.0 * float(j));
                        between += clamp(-cloudDist(c, centre + pc.sun.xyz * sd) / (2.0 * cell), 0.0, 1.0);
                    }
                    float sun = exp(-1.6 * between);
                    // (the sky's light, less of it the lower in the cloud)
                    float up = clamp(centre.y / H, 0.0, 1.0);
                    uint h = pcgHash(uint(ci.x * 73856093 ^ ci.y * 19349663 ^ ci.z * 83492791));
                    vec3 light = pc.sunColor.rgb * (sun * (0.55 + 1.2 * ahead))
                        + mix(pc.ambSide.rgb * 0.45, pc.ambUp.rgb * 0.9, up);
                    own += through * takes * pc.cloudC[c].rgb * light
                        * (0.95 + 0.1 * float(h & 255u) / 255.0);
                    through *= 1.0 - takes;
                    if (first < 0.0) first = t;
                    t = tOut + 1e-3 * cell;
                } else {
                    t = max(tOut, t + (d - lump) - 0.87 * cell) + 1e-3 * cell;
                }
            }
            if (first >= 0.0) {
                // (haze between the eye and the cloud, as on anything)
                float got = 1.0 - through;
                col = col * through + aerialPerspective(own / max(got, 1e-3), dir, first) * got;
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
                    col = mix(col, grey, through);
                }
            }
        }
    }
    return col;
}

vec3 cloudOver(vec3 col, vec3 dir, float len) {
    return cloudOverFrom(col, pc.pos.xyz, dir, len);
}
