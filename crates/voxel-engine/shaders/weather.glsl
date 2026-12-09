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

// ---- gases ----------------------------------------------------------------
//
// A puff of gas, drawn as voxels: the simulation has how much of it there
// is in each cell of a coarse grid (voxel-sim, gas.rs); what is drawn is
// finer cubes - a quarter of a cell at most, coarser the farther off, as
// the world's own detail is - gathered into billows: lumps of cubes a
// metre or so across, in larger ones, with a thin veil between. Where
// the gas is thick the billows are all of it, a mass with faces; where
// it thins they are fewer and fainter, and part. Which cubes are of a
// billow is by where they are in the world, smoothly from place to
// place.
//   (Each cube was there or not by a number of its own, at first, as
// likely as there was gas for: thick smoke a stipple of cubes and gaps,
// thin smoke a scatter of specks, and where a cell was taken as veil
// beside one taken cube by cube, a straight edge - a dither, and what
// it was said to look like.)
//
// Laid over what a ray shows, as the clouds are, sample by sample: so a
// puff ends exactly where that sample's own ray met the world, is in
// what the water mirrors, and is steadied from frame to frame with the
// rest of the picture. (It was drawn onto the finished frame at first,
// every pixel every frame, cut off at the frame's depth for the pixel -
// which for a pixel not traced that frame is a guess from its
// neighbours, different every frame: a puff shimmered round every tree,
// 0.11% of the picture changing by more than 8/255 a frame at rest. With
// each such pixel's own ray walked through the world to settle it,
// 0.044%, and 2.3 ms of a frame for a blast's smoke among trees.)

// The puffs' grids, side by side along x. Of each cell: r = the square
// root of its density (of what a full byte stands for), g = how much of
// the sun's light reaches it, b = whether it or a cell beside it holds
// enough to be seen, a = the most (as r) that it or any cell beside it
// holds. Read cell by cell, and smoothly from cell to cell.
layout(binding = 29) uniform sampler3D gasVol;
layout(binding = 30) uniform sampler3D gasSmooth;

const vec3 GAS_GRID = vec3(48.0, 40.0, 48.0);
const float GAS_SLOTS = 8.0;
// A puff is billows - cubes that are there, in lumps - and a thin veil
// between them. Of what the gas at a place would hide, this share is
// the veil's where there are billows.
const float GAS_HAZE = 0.22;
// The billows are no fewer than this share of the cubes, however thin
// the gas (each the fainter for it), and all of them where a cube of the
// gas alone would hide most of what is behind it.
const float GAS_FEWEST = 0.1;
// What a cube of the gas would hide, as an exponent, where billows begin
// to show and where they have their full share. Below the first there
// is the veil alone: where a cell and all those beside it hold less, a
// ray takes the cell in one piece and goes on.
const float GAS_SHOWS = 0.004, GAS_FULL = 0.014;
// A ray takes this many cubes of a puff one by one, where there are
// billows; what lies deeper it takes a cell at a time, as veil, the
// billows fading into that over the last few. What is seen of a puff's
// shape is its near side; behind that the billows only add up, to much
// what the gas spread evenly would hide - and were most of what a puff
// cost, a ray going hundreds of cubes through one.
const float GAS_DEEP = 12.0, GAS_DEEP_FADE = 5.0;

// Where the billows are: a number from 0 to 1 at each place, smooth from
// place to place - lumps a metre or so across in larger ones of four -
// and drifting upward. A cube is one of a billow where there is gas
// enough for the number at its middle: the thicker the gas, the more of
// the lumps are there, and where it thins they shrink and part and are
// gone lump by lump. (A cube was there or not by a number of its own, at
// first, unlike its neighbour's: thick smoke a stipple of cubes and gaps,
// thin smoke a scatter of specks - a dither, whatever else was done to
// it.)
// (Waves through one another, a few to the lump: the eight numbers at the
// corners of a lattice, blended, were sixteen hashes a cube and twice
// what the pass cost. `at`: metres of the world, less than 64 - its
// waves fit that; `vox`: the cube's edge - cubes as large as the small
// lumps take the large ones alone.)
float gasWaves(vec3 p) {
    return dot(sin(p), cos(p.yzx));
}
float gasBillow(vec3 at, float vox) {
    // (They could drift upward with the gas, by the clock in gasN.y:
    // not until it has been looked at in motion. As it is the gas moves
    // through them.)
    float rise = 0.0;
    vec3 a = (at - vec3(0.0, rise, 0.0)) * (6.2831853 / 4.0);
    float big = gasWaves(a + 1.3 * sin(a.zxy * 0.5));
    if (vox > 0.6) return 0.5 + 0.3 * big;
    vec3 b = (at - vec3(0.0, rise * 1.6, 0.0)) * (6.2831853 / 1.28) + vec3(1.7, 4.1, 2.9);
    return 0.5 + 0.2 * big + 0.13 * gasWaves(b + 0.8 * sin(a.yzx));
}

int gasLeast(vec3 v) {
    return v.x <= v.y && v.x <= v.z ? 0 : (v.y <= v.z ? 1 : 2);
}

// What the puffs do to what is seen along `rd` from `origin` (m), of
// something `len` metres along it: as `cloudAffine`, and laid over what
// that has made of it (a puff is nearer than the clouds).
//   `billows`: with its billows, cube by cube - for the eye's own ray,
// asked for in one place of a shader. Without, the gas is its veil
// alone, as thick on the whole: what a mirror shows of it. (The walk
// by cubes written into the shading pass seven times over - once for
// every place that lays the clouds over something - made that pass
// twice as slow for every pixel, smoke in it or not.)
// (how much of what was behind them the puffs took, the last time they
// were laid over something: for whoever wants to know that it was seen
// through gas - shade.comp)
float gasTook = 0.0;
void gasAffine(vec3 origin, vec3 rd, float len, bool billows, inout float keep, inout vec3 add) {
    gasTook = 0.0;
    vec3 inv = 1.0 / (rd + vec3(equal(rd, vec3(0.0))) * 1e-9);
    vec3 pos = vec3(greaterThan(rd, vec3(0.0)));
    // (towards the sun its thin parts are bright)
    float ahead = pow(max(dot(rd, pc.sun.xyz), 0.0), 4.0);
    // What lights the veil, and a cube by each of the three faces the
    // ray can come in by - before the sun's share that reaches the place.
    // (Worked out once a ray, and only for a ray that comes to a puff's
    // grid at all.)
    vec3 skyUp = vec3(0.0);
    float sunVeil = 0.5 + 0.8 * ahead;
    vec3 skyFace[3];
    vec3 sunFace = vec3(0.0);
    bool lights = false;
    // (the grids of a kind come finest first: taken the other way about,
    // what is nearer is laid over what is further)
    for (int g = int(pc.gasN.x) - 1; g >= 0; g--) {
        float cell = pc.gasLo[g].w, sub = pc.gasMore[g].x, vox = cell / sub;
        // the grid's low corner from where the ray begins, and the box
        // of the cells to look at
        vec3 low = pc.gasLo[g].xyz - (origin - pc.pos.xyz);
        vec3 lo = low + pc.gasFrom[g].xyz * cell, hi = low + pc.gasUpto[g].xyz * cell;
        vec3 ta = lo * inv, tb = hi * inv;
        vec3 tn = min(ta, tb), tf = max(ta, tb);
        float t0 = max(max(tn.x, tn.y), max(tn.z, 0.0));
        float t1 = min(min(tf.x, tf.y), min(tf.z, len));
        if (pc.gasInnerLo[g].w > 0.5) {
            // (what a grid of finer cells shows is not walked through
            // here: from where the ray leaves that box, if it begins in
            // it - as the eye's rays do - or as far as where it enters)
            vec3 shift = origin - pc.pos.xyz;
            vec3 ha = (pc.gasInnerLo[g].xyz - shift) * inv, hb = (pc.gasInnerHi[g].xyz - shift) * inv;
            vec3 hn = min(ha, hb), hf = max(ha, hb);
            float h0 = max(max(hn.x, hn.y), hn.z), h1 = min(min(hf.x, hf.y), hf.z);
            if (h1 > max(h0, 0.0)) {
                if (h0 <= t0) t0 = max(t0, h1);
                else t1 = min(t1, h0);
            }
        }
        if (t1 <= t0) continue;
        if (!lights) {
            lights = true;
            skyUp = skyAmbient(vec3(0.0, 1.0, 0.0)) * 0.8;
            for (int a = 0; a < 3; a++) {
                vec3 n = vec3(0.0);
                n[a] = -sign(rd[a]);
                skyFace[a] = skyAmbient(n) * 0.85;
                sunFace[a] = 0.36 + 0.5 * max(dot(n, pc.sun.xyz), 0.0) + 0.8 * ahead;
            }
        }
        vec3 g0 = -low / cell, gd = rd / cell; // the ray, in cells
        ivec3 n0 = ivec3(pc.gasFrom[g].xyz), n1 = ivec3(pc.gasUpto[g].xyz) - 1;
        ivec3 v0 = n0 * int(sub), v1 = (n1 + 1) * int(sub) - 1;
        ivec3 world = ivec3(pc.gasMore[g].yzw);
        int slot = int(pc.gasFrom[g].w);
        float eps = 1e-3 * vox;
        float t = t0 + eps;
        float through = 1.0;   // how much still shows through
        vec3 mine = vec3(0.0); // the puff's light gathered so far
        float first = -1.0;
        int side = gasLeast(-tn); // the side of a cube the ray comes in by
        // (the cell the ray is being walked through cube by cube, if any;
        // and how many cubes of billows it has been through)
        ivec3 inCubes = ivec3(-1);
        float cubes = 0.0;
        // (how much gas, and how much of the sun's light, in the middle
        // of the ray's way through that cell)
        vec2 inCell = vec2(0.0);
        for (int k = 0; k < 360 && t < t1 && through > 0.05; k++) {
            vec3 p = g0 + gd * t;
            ivec3 ci = clamp(ivec3(floor(p)), n0, n1);
            vec3 tc = ((vec3(ci) + pos) * cell + low) * inv;
            int outC = gasLeast(tc);
            // (deep enough: what is left of the cell being walked by cubes
            // is taken in one piece, as every cell after it)
            if (ci == inCubes && cubes >= GAS_DEEP) inCubes = ivec3(-1);
            if (ci != inCubes) {
                vec4 about = texelFetch(gasVol, ivec3(int(GAS_GRID.x) * slot + ci.x, ci.y, ci.z), 0);
                if (about.b == 0.0) {
                    // (none in this cell or beside it: on to the next)
                    side = outC;
                    t = max(tc[outC], t) + eps;
                    continue;
                }
                // How much there is along the ray's way through this
                // cell. Where that is too thin for billows to show - or
                // the ray is deep in the puff already - what the ray
                // gathers there is taken in one piece: what the gas
                // spread evenly would give, which is what its billows
                // and its veil give between them. And if all the cells
                // beside it are thin too, the piece runs on into the
                // next by most of a cell's width. (Walked cube by cube,
                // the veil about ten blasts was most of what the smoke
                // cost: a ray went hundreds of cubes for a few
                // hundredths of its light.)
                bool thinAbout = pc.gasColour[g].a * about.a * about.a * pc.gasUpto[g].w * vox < GAS_SHOWS;
                bool byCubes = billows && !thinAbout && cubes < GAS_DEEP;
                // (thin all about, or deep in the puff: on into the next)
                float tGo = min(max(tc[outC], t) + (thinAbout || cubes >= GAS_DEEP ? 0.9 * cell : 0.0), t1);
                vec3 c = g0 + gd * (0.5 * (t + tGo));
                vec3 uvw = vec3((GAS_GRID.x * float(slot) + clamp(c.x, 0.5, GAS_GRID.x - 0.5)) / (GAS_GRID.x * GAS_SLOTS),
                                c.y / GAS_GRID.y, c.z / GAS_GRID.z);
                vec2 v = textureLod(gasSmooth, uvw, 0.0).rg;
                float rho = v.r * v.r * pc.gasUpto[g].w;
                if (byCubes && pc.gasColour[g].a * rho * vox > GAS_SHOWS) {
                    // (enough for billows, here or beside: by cubes -
                    // every one of the cell with as much gas as there is
                    // in the middle of the ray's way through it. Read
                    // for each cube at the cube's own middle, the reads
                    // were a third of what a puff cost.)
                    inCubes = ci;
                    inCell = vec2(rho, v.g);
                } else {
                    float takes = 1.0 - exp(-pc.gasColour[g].a * rho * (tGo - t));
                    if (takes > 0.002) {
                        vec3 light = pc.sunColor.rgb * (v.g * sunVeil) + skyUp;
                        mine += through * takes * pc.gasColour[g].rgb * light;
                        through *= 1.0 - takes;
                        if (first < 0.0) first = t;
                    }
                    side = outC;
                    t = tGo + eps;
                    continue;
                }
            }
            ivec3 vi = clamp(ivec3(floor(p * sub)), v0, v1);
            vec3 tx = ((vec3(vi) + pos) * vox + low) * inv;
            int out_ = gasLeast(tx);
            float rho = inCell.x;
            vec2 v = vec2(0.0, inCell.y);
            // What a cube of it would hide, were the gas spread evenly -
            // and so how much of it is in billows here, how many of the
            // cubes those are, and whether this is one: by the number
            // of its place in the world. What the gas hides is the same
            // on the whole either way: the billows have it gathered.
            float tau = pc.gasColour[g].a * rho * vox;
            float share = (1.0 - GAS_HAZE) * smoothstep(GAS_SHOWS, GAS_FULL, tau)
                * clamp((GAS_DEEP - cubes) / GAS_DEEP_FADE, 0.0, 1.0);
            if (tau > GAS_SHOWS) cubes += 1.0;
            float many = clamp(GAS_FEWEST + 2.5 * tau, GAS_FEWEST, 1.0);
            ivec3 w = vi + world;
            float tOut = min(max(tx[out_], t), t1);
            // (the veil's part, by how far the ray goes through the
            // cube; a billow's cube beside it, a thing with faces: each
            // face lit as it lies to the sun, and each cube its own
            // shade, a little)
            float veil = pc.gasColour[g].a * rho * (1.0 - share) * (tOut - t);
            float body = 0.0;
            vec3 light = pc.sunColor.rgb * (v.g * sunVeil) + skyUp;
            if (share > 0.0 && smoothstep(0.1, 0.9, gasBillow(mod((vec3(w) + 0.5) * vox, 64.0), vox)) < many) {
                uint h = pcgHash(uint(w.x * 73856093 ^ w.y * 19349663 ^ w.z * 83492791));
                body = tau * share / many;
                float shade = 0.9 + 0.2 * float((h >> 16u) & 255u) / 255.0;
                light = mix(light, (pc.sunColor.rgb * (v.g * sunFace[side]) + skyFace[side]) * shade,
                            body / (body + veil + 1e-6));
            }
            float takes = 1.0 - exp(-(veil + body));
            if (takes > 0.002) {
                mine += through * takes * pc.gasColour[g].rgb * light;
                through *= 1.0 - takes;
                if (first < 0.0) first = t;
            }
            side = out_;
            t = max(tx[out_], t) + eps;
        }
        if (first >= 0.0) {
            // (haze between the eye and the puff, as on anything)
            float got = 1.0 - through;
            gasTook = 1.0 - (1.0 - gasTook) * through;
            keep *= through;
            add = add * through + aerialPerspective(mine / max(got, 1e-3), rd, first) * got;
        }
    }
}

// Is there anything of this kind - a cloud, a puff of gas - to lay over
// what the rays show?
bool veils() {
    return pc.cloudN.x > 0.0 || pc.gasN.x > 0.0;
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
void cloudAffine(vec3 origin, vec3 dir, float len, bool billows, out float keep, out vec3 add) {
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
    if (pc.gasN.x > 0.0) gasAffine(origin, dir, len, billows, keep, add);
}

// What is seen along `dir` from `origin`, once the clouds are in the way:
// `col` is the radiance of what lies `len` metres along it.
// (`billows`: see gasAffine - true in one place of a shader at most.)
vec3 cloudOverFrom(vec3 col, vec3 origin, vec3 dir, float len, bool billows) {
    float keep;
    vec3 add;
    cloudAffine(origin, dir, len, billows, keep, add);
    return col * keep + add;
}

vec3 cloudOver(vec3 col, vec3 dir, float len, bool billows) {
    return cloudOverFrom(col, pc.pos.xyz, dir, len, billows);
}
