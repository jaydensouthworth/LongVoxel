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
    return normalize(pc.sun.xyz + vec3(0.0, 0.7, 0.0));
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
            s.x *= mix(pc.cloudB[c].y, 1.0, smoothstep(-2.0 * cell, 3.0 * cell, d));
        }
        // the share of the sky the cloud takes up from here
        vec3 to = vec3(-q.x, 0.3 * H - q.y, -q.z);
        float d2 = dot(to, to);
        s.y *= 1.0 - 0.7 * (R * R / (R * R + d2)) * max(to.y, 0.0) * inversesqrt(d2);
    }
    return s;
}

// What is seen along `dir` from the eye, once the clouds are in the way:
// `col` is the radiance of what lies `len` metres along it (pass a large
// number for the sky).
vec3 cloudOver(vec3 col, vec3 dir, float len) {
    for (int c = 0; c < int(pc.cloudN.x); c++) {
        float R = pc.cloudA[c].w;
        float H = pc.cloudB[c].x;
        float cell = pc.cloudC[c].w;
        vec3 ro = pc.pos.xyz - pc.cloudA[c].xyz; // the eye, from the middle of the base
        vec3 inv = 1.0 / mix(dir, vec3(1e-6), lessThan(abs(dir), vec3(1e-6)));

        // the cloud's own box
        vec3 lo = vec3(-R, 0.0, -R), hi = vec3(R, H, R);
        vec3 ta = (lo - ro) * inv, tb = (hi - ro) * inv;
        vec3 tn = min(ta, tb), tf = max(ta, tb);
        float t0 = max(max(tn.x, tn.y), max(tn.z, 0.0));
        float t1 = min(min(tf.x, tf.y), min(tf.z, len));
        float seen = len; // how far the ray gets
        if (t0 < t1) {
            // Cell by cell through it, to the first that is cloud. Where
            // the nearest cloud is a way off, that much of the ray is
            // passed over in one step.
            float t = t0 + 1e-3 * cell;
            // (how far the lumps move its surface, at most, and how broad
            // they are)
            float lump = 0.085 * R, breadth = 0.17 * R;
            for (int k = 0; k < 72 && t < t1; k++) {
                ivec3 ci = ivec3(floor((ro + dir * t) / cell));
                vec3 centre = (vec3(ci) + 0.5) * cell;
                float d = cloudDist(c, centre);
                bool solid = false;
                if (d < lump && centre.y > 0.0) {
                    solid = d + lump * (1.0 - 2.0 * cloudLump(centre, breadth)) < 0.0;
                }
                d -= lump;
                if (solid) {
                    // the face it came in by
                    vec3 te = ((vec3(ci) + vec3(lessThan(dir, vec3(0.0)))) * cell - ro) * inv;
                    int axis = te.x >= te.y && te.x >= te.z ? 0 : (te.y >= te.z ? 1 : 2);
                    float th = max(te[axis], t0);
                    vec3 n = vec3(0.0);
                    n[axis] = dir[axis] > 0.0 ? -1.0 : 1.0;
                    // Lit as anything else is - and shaded by itself: how
                    // much cloud lies between this cell and the sun.
                    float between = 0.0;
                    vec3 from = centre + n * cell;
                    for (int j = 0; j < 3; j++) {
                        float s = cell * (2.0 + 5.0 * float(j * j));
                        between += clamp(-cloudDist(c, from + pc.sun.xyz * s) / (2.0 * cell), 0.0, 1.0);
                    }
                    // (A cloud passes light around inside itself: a face
                    // turned from the sun is not black, only one with
                    // cloud between it and the sun is dark.)
                    float sun = clamp((dot(n, pc.sun.xyz) + 0.7) / 1.7, 0.0, 1.0) * exp(-1.3 * between);
                    // (from below it has the sky's light at second hand,
                    // not the green the ground sends up; and less of it
                    // the lower in the cloud)
                    float up = clamp(centre.y / H, 0.0, 1.0);
                    vec3 amb = (n.y >= 0.0 ? skyAmbient(n) : pc.ambSide.rgb * 0.5) * mix(0.6, 1.1, up);
                    uint h = pcgHash(uint(ci.x * 73856093 ^ ci.y * 19349663 ^ ci.z * 83492791));
                    vec3 body = pc.cloudC[c].rgb * (0.94 + 0.12 * float(h & 255u) / 255.0);
                    col = aerialPerspective(body * (pc.sunColor.rgb * sun + amb), dir, th);
                    seen = th;
                    break;
                }
                vec3 tx = ((vec3(ci) + vec3(greaterThan(dir, vec3(0.0)))) * cell - ro) * inv;
                t = max(min(min(tx.x, tx.y), tx.z), t + d - 0.87 * cell) + 1e-3 * cell;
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
                        * cloudShade(pc.pos.xyz + dir * (0.5 * (v0 + v1))).y;
                    col = mix(col, grey, through);
                }
            }
        }
    }
    return col;
}
