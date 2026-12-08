// Clouds a scene defines (effects.rs): flat-bottomed heaps of big voxels
// that stand in the sky, shade what is under them and, where it rains,
// veil the air beneath. Worked out along each shaded ray: they are not in
// the tree, and cost nothing where no ray comes near one.
// Requires frame.glsl and atmo.glsl.

const int CLOUD_PUFFS = 7;

// A cloud is the cells of a grid whose centres lie inside a few heaps
// (ellipsoids, cut off flat at the base) set out from its seed: one in
// the middle, the rest around it, all within the cloud's radius and
// height. xyz = a heap's centre from the middle of the base (m),
// w = its radius (m); `tall`: its height above its centre (m).
vec4 cloudPuff(int c, int i, out float tall) {
    float R = pc.cloudA[c].w;
    float H = pc.cloudB[c].x;
    if (i == 0) {
        tall = 0.78 * H;
        return vec4(0.0, 0.2 * H, 0.0, 0.58 * R);
    }
    uint h = pcgHash(uint(pc.cloudB[c].w) * 31u + uint(i));
    float u = float(h & 255u) / 255.0, v = float((h >> 8) & 255u) / 255.0;
    float a = (float(i) + u * 0.7) * (6.2831853 / float(CLOUD_PUFFS - 1));
    float r = R * (0.30 + 0.14 * v);
    tall = H * (0.38 + 0.34 * float((h >> 16) & 255u) / 255.0);
    return vec4(cos(a) * (R - r), 0.1 * H, sin(a) * (R - r), r);
}

// Is the point q (m, from the middle of the base) inside cloud c?
bool cloudSolid(int c, vec3 q) {
    if (q.y < 0.0) return false;
    for (int i = 0; i < CLOUD_PUFFS; i++) {
        float tall;
        vec4 p = cloudPuff(c, i, tall);
        vec3 d = q - p.xyz;
        d.y *= p.w / tall;
        if (dot(d, d) < p.w * p.w) return true;
    }
    return false;
}

// How much of the sun, and of the sky, reaches a point p (m) under the
// clouds: x and y, each 1 in the open.
vec2 cloudShade(vec3 p) {
    vec2 s = vec2(1.0);
    for (int c = 0; c < int(pc.cloudN.x); c++) {
        vec3 base = pc.cloudA[c].xyz;
        float R = pc.cloudA[c].w;
        float up = base.y + 0.3 * pc.cloudB[c].x - p.y;
        if (up <= 0.0) continue;
        // Where the way to the light passes the cloud's middle height.
        // (The way to a sun that stands a good deal higher than ours: a
        // cloud that rains is the foot of something tall, and it is dark
        // where the rain falls, not a field away from it.)
        vec3 toSun = normalize(pc.sun.xyz + vec3(0.0, 2.0, 0.0));
        vec2 q = p.xz + toSun.xz * (up / toSun.y) - base.xz;
        s.x *= mix(pc.cloudB[c].y, 1.0, smoothstep(0.7 * R, 1.02 * R, length(q)));
        // the share of the sky the cloud takes up from here
        vec3 to = vec3(base.x - p.x, up, base.z - p.z);
        float d2 = dot(to, to);
        s.y *= 1.0 - 0.7 * (R * R / (R * R + d2)) * (up * inversesqrt(d2));
    }
    return s;
}

// What is seen along `dir` from the eye, once the clouds are in the way:
// `col` is the radiance of what lies `len` metres along it (pass a large
// number for the sky).
vec3 cloudOver(vec3 col, vec3 dir, float len) {
    for (int c = 0; c < int(pc.cloudN.x); c++) {
        vec3 base = pc.cloudA[c].xyz;
        float R = pc.cloudA[c].w;
        float H = pc.cloudB[c].x;
        float cell = pc.cloudC[c].w;
        vec3 ro = pc.pos.xyz - base; // the eye, from the middle of the base
        vec3 inv = 1.0 / mix(dir, vec3(1e-6), lessThan(abs(dir), vec3(1e-6)));

        // the cloud's own box
        vec3 lo = vec3(-R, 0.0, -R), hi = vec3(R, H, R);
        vec3 ta = (lo - ro) * inv, tb = (hi - ro) * inv;
        vec3 tn = min(ta, tb), tf = max(ta, tb);
        float t0 = max(max(tn.x, tn.y), max(tn.z, 0.0));
        float t1 = min(min(tf.x, tf.y), min(tf.z, len));
        float seen = len; // how far the ray gets
        if (t0 < t1) {
            // cell by cell through it, to the first that is cloud
            vec3 p = ro + dir * (t0 + 1e-3 * cell);
            ivec3 ci = ivec3(floor(p / cell));
            ivec3 stp = ivec3(sign(dir));
            vec3 tNext = (vec3(ci + max(stp, ivec3(0))) * cell - ro) * inv;
            vec3 tStep = abs(inv) * cell;
            int axis = tn.x >= tn.y && tn.x >= tn.z ? 0 : (tn.y >= tn.z ? 1 : 2);
            float t = t0;
            for (int k = 0; k < 96 && t < t1; k++) {
                if (cloudSolid(c, (vec3(ci) + 0.5) * cell)) {
                    vec3 n = vec3(0.0);
                    n[axis] = -float(stp[axis]);
                    // lit like anything else (no light comes through it:
                    // its underside has only what the ground sends up),
                    // each cell a shade of its own
                    uint h = pcgHash(uint(ci.x * 73856093 ^ ci.y * 19349663 ^ ci.z * 83492791));
                    vec3 body = pc.cloudC[c].rgb * (0.9 + 0.2 * float(h & 255u) / 255.0);
                    // (from below it has the sky's light at second hand,
                    // not the green the ground sends up)
                    vec3 light = pc.sunColor.rgb * max(dot(n, pc.sun.xyz), 0.0)
                        + (n.y >= 0.0 ? skyAmbient(n) : pc.ambSide.rgb * (1.0 + 0.5 * n.y));
                    // (and darker towards its base, where it is thickest
                    // overhead)
                    float up = clamp((float(ci.y) + 0.5) * cell / H, 0.0, 1.0);
                    col = aerialPerspective(body * light * mix(0.62, 1.12, up), dir, t);
                    seen = t;
                    break;
                }
                axis = tNext.x <= tNext.y && tNext.x <= tNext.z ? 0 : (tNext.y <= tNext.z ? 1 : 2);
                t = tNext[axis];
                tNext[axis] += tStep[axis];
                ci[axis] += stp[axis];
            }
        }

        // rain under it, seen from outside: the air between the base and
        // the ground, greyed by as much of it as the ray passes through
        float veil = pc.cloudB[c].z;
        if (veil > 0.0) {
            float rv = 0.72 * R;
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
                    // the edge, and falling in sheets: more of it in one
                    // direction from the axis than in the next
                    vec2 mid = ro.xz + dir.xz * (0.5 * (v0 + v1));
                    float core = 1.0 - dot(mid, mid) / (rv * rv);
                    float sheet = atan(mid.y, mid.x) * 24.0;
                    uint sk = uint(int(floor(sheet)) + 4096) * 7u + uint(pc.cloudB[c].w);
                    float fs = fract(sheet);
                    float sheets = 0.7 + 0.6 * mix(float(pcgHash(sk) & 255u), float(pcgHash(sk + 7u) & 255u),
                                                   fs * fs * (3.0 - 2.0 * fs)) / 255.0;
                    float through = 1.0 - exp(-veil * (v1 - v0) * 1.5 * core * sheets);
                    vec3 grey = (skyAmbient(vec3(0.0, 1.0, 0.0)) * 0.42 + pc.ambSide.rgb * 0.2)
                        * cloudShade(pc.pos.xyz + dir * (0.5 * (v0 + v1))).y;
                    col = mix(col, grey, through);
                }
            }
        }
    }
    return col;
}
