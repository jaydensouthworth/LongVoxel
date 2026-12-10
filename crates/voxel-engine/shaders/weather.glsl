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
// Smoke and dust (voxel-sim, gas.rs): how much there is in each cell of
// four grids about the eye - cells of a metre, of three, nine and
// twenty-seven -
// every kind of gas together. Of each cell: what a metre of the gas in
// it hides, how much of the sun reaches it - both as they are and as
// they were a step ago - and its colour (this crate's gas.rs).
//
// They are a picture of their own, made every frame from the gas as it
// stands (gas.comp) and laid over the finished frame (gas.frag): thick
// gas as cubes anchored in the world, with faces, in lumps that drift
// with it; thin gas, and the air about and between the cubes, as a veil
// with no edges of its own. What is here is what those two read the gas
// by - and the veil a mirror's ray is given of it (`gasAffine`), which is
// all of it that is still laid over a traced sample: the lake's image of
// a plume.
//   (It was laid over every traced sample, at first, as the clouds are -
// so as to end exactly where each sample's own ray met the world, and
// be steadied from frame to frame with the rest of the picture. But a
// puff is never the same from one frame to the next, and a picture
// traced a sixteenth at a time shows each pixel as of its own last
// sample, carried on by the depth of the ground behind the puff: the
// smoke smeared with the background when the eye moved, stood as the
// pattern the pixels are traced in, was left in history where the gas
// had gone, and made what was seen through it shimmer. And before
// that it was drawn onto the finished frame every pixel every frame, as
// now, but cut off at the frame's depth for the pixel by a walk that
// decided cube or veil cell by cell - 2.3 ms of a frame, and squares
// the size of the cells. Now the walk through the cells is made for a
// sixteenth of the pixels, reads the gas smoothly and decides nothing;
// each pixel's own depth cuts what it found; and only where that says
// the gas is thick are cubes looked for, a few steps of the pixel's own
// ray.)
//   (A grid to each kind of gas, at first, walked one after another and
// laid over one another - the kind there was most of in front: see
// voxel-sim's gas.rs, `GasShot`.)

// The grids, side by side along x: the cells of grid g in the image's
// slot g, their tints four slots on. Read smoothly from cell to cell.
layout(binding = 30) uniform sampler3D gasSmooth;

const vec3 GAS_GRID = vec3(48.0, 40.0, 48.0);
const float GAS_SLOTS = 8.0;
const vec3 GAS_TINTS = vec3(4.0 / GAS_SLOTS, 0.0, 0.0);
// What is drawn of a grid is what lies within this many of its cells
// from the eye, each way: that much is in the grid wherever the eye
// stands in the step the grid's corner moves by (four cells). From this
// share of that on it hands over to the next coarser grid, which holds
// the same gas: over a band, the one fading as the other comes.
//   (Each grid was drawn to its own sides, and the coarser from where the
// finer ended: a wall in thin smoke that jumped four metres as the eye
// crossed a line.)
const vec3 GAS_REACH = vec3(20.0, 16.0, 20.0);
const float GAS_HAND = 0.8;
// A ray is let go when this much still shows through what it has passed
// - and that much is taken off every ray. (Let go at a twentieth with
// the twentieth left in, what showed through thick smoke was whatever
// the walk's last step had happened to leave: a tiling of the cells.)
const float GAS_LEFT = 0.01;

// A cube of gas is there where a metre of the gas at its middle hides
// more than the lumps ask at that place: something between these two
// (exponents), by a field of lumps that drifts with the gas. Under the
// first there are no cubes at all - thin smoke is veil; over the second
// every cube is there - a mass with faces.
const float GAS_CUBE_LO = 0.12, GAS_CUBE_HI = 0.7;
// Where there are cubes at all they are no fewer than this share of the
// places there are for them: the least is asked over that much of the
// field. Smoke that thins does not end as a scatter of lone cubes - nor
// does a ray go through cube after cube that is not there, looking for
// the one in fifty that is.
const float GAS_FEWEST = 0.25;
// The gas is looked at for a cube up to half this far from the cube's
// middle, each way (metres; four times it for the coarser cubes): the
// depth of the billows.
const float GAS_WARP = 2.6;
// ... and it comes by degrees: all there once the gas hides this share
// more than is asked.
const float GAS_RIM = 0.2;
// A cube is at least this many pixels across: a quarter of a metre while
// that is so many, then half a metre, and so on up to four metres -
// chosen for each cube by how far off its own middle is (`gasCube`).
//   (One size to a grid, at first, by how near the nearest gas in the
// grid was: every cube of every plume doubled in one frame when a nearer
// puff faded out, or the eye came within 62 m.)
const float GAS_CUBE_PX = 8.0;
const int GAS_CUBE_SIZES = 4;
// What a cell of a wide grid holds is the gas of a plume narrower than
// the cell, spread through it: for whether a cube of it is there, a
// metre of it is taken to hide this many times what the cell says - by
// the grid, the finest first. (Judged as the cells say, a blast's smoke
// was a mass of cubes from sixty metres and a faint blur from a hundred
// and fifty, where its fifteen metres are two cells of nine.) What the
// veil hides is not touched by it: that is the gas's own.
const float GAS_CUBE_GAIN[4] = float[4](1.0, 1.25, 2.5, 5.0);
// How the sun's light comes off a cube's face: so much whichever way the
// face lies (x), and so much more as it faces the sun (y).
const vec2 GAS_FACE = vec2(0.40, 0.50);
// No cubes nearer the eye than x of their own edges; all of them from y
// on. Inside a cloud it is fog. (A cube an arm's length off is a square
// hundreds of pixels across, and the whole picture stepped as the eye
// crossed one's face.)
const vec2 GAS_NEAR = vec2(6.0, 16.0);

// Where the cells of grid g are read for the place p (m from the eye).
vec3 gasUvw(int g, vec3 p) {
    vec3 c = (p - pc.gasLo[g].xyz) / pc.gasLo[g].w;
    return vec3((GAS_GRID.x * float(g) + clamp(c.x, 0.5, GAS_GRID.x - 0.5)) / (GAS_GRID.x * GAS_SLOTS),
                c.y / GAS_GRID.y, c.z / GAS_GRID.z);
}

bool gasHas(int g) {
    return pc.gasUpto[g].x > pc.gasFrom[g].x;
}

// How far toward the end of grid g's reach the place p is: 1 at the end.
float gasOut(int g, vec3 p) {
    vec3 a = abs(p) / (GAS_REACH * pc.gasLo[g].w);
    return max(a.x, max(a.y, a.z));
}

// How much of what grid g holds at p counts: all of it, but in the bands
// where it hands over to the grid coarser than it and takes over from
// the finer.
float gasShare(int g, vec3 p) {
    float w = 1.0 - smoothstep(GAS_HAND, 1.0, gasOut(g, p));
    if (g > 0 && gasHas(g - 1)) w *= smoothstep(GAS_HAND, 1.0, gasOut(g - 1, p));
    return w;
}

// What a read of grid g's cells says, at the moment this frame is of -
// between the state a step ago and the last (the square roots are what
// is blended): x = how much a metre of the gas hides (an exponent),
// y = how much of the sun's light reaches it.
vec2 gasNow(vec4 v, int g) {
    float s = mix(v.b, v.r, pc.gasN.y);
    return vec2(s * s * pc.gasUpto[g].w, mix(v.a, v.g, pc.gasN.y));
}

// The gas at the place p (m from the eye), from the finest grid that
// reaches it - and, where that one is handing over, the next: as
// `gasNow`, but that what a metre of it hides is as a cube of it is
// judged by (GAS_CUBE_GAIN). `g`: the grid its colour is to be read in.
vec2 gasAt(vec3 p, out int g) {
    int n = int(pc.gasN.x);
    for (g = 0; g < n; g++) {
        float u = gasOut(g, p);
        if (u >= 1.0 || !gasHas(g)) continue;
        vec2 e = gasNow(textureLod(gasSmooth, gasUvw(g, p), 0.0), g) * vec2(GAS_CUBE_GAIN[g], 1.0);
        float w = smoothstep(GAS_HAND, 1.0, u);
        if (w > 0.0) {
            vec2 next = vec2(0.0, e.y);
            if (g + 1 < n && gasHas(g + 1)) {
                next = gasNow(textureLod(gasSmooth, gasUvw(g + 1, p), 0.0), g + 1) * vec2(GAS_CUBE_GAIN[g + 1], 1.0);
            }
            e = mix(e, next, w);
        }
        return e;
    }
    g = 0;
    return vec2(0.0, 1.0);
}

// What lights the gas at a place the sun reaches a share `lit` of:
// `sun` - how the sun's light comes off it toward the eye; `sky` - the
// sky's. (Under smoke the sky is hidden as the sun is, if less: the
// underside of a plume is dark.)
vec3 gasLight(float lit, float sun, vec3 sky) {
    return pc.sunColor.rgb * (lit * sun) + sky * mix(0.6, 1.0, lit);
}

#ifdef GAS_SET
// The field the lumps are cut from (gas.rs, `lumps`): four numbers from 0
// to 1 at each place, smooth from place to place, the same again after
// 64 cells each way.
layout(set = GAS_SET, binding = 7) uniform sampler3D gasLumps;

// How much there is of the cube of edge `s` whose low corner is at `c0`
// (metres in the cubes' lattice, which is the world's; the eye is at
// `anchor` in it): 0 - it is not there - to 1.
//
// A cube is there where the gas hides more than is asked: both by a
// field of lumps - four metres across with lumps of two on them, for
// cubes of a quarter and half a metre; four times that for the coarser
// cubes of what is far off. The field says how much is asked at the
// place (little in a lump, much between two), and how far to one side
// of the cube's middle the gas is looked at: so that a plume with a
// front as sharp as a blast's - none here, all it has a metre on - is
// billows a metre or two deep, not a wall one cube deep in relief. The
// lumps go with the gas - with the wind, and up or down as it goes:
// nailed to the world, the gas went through them, and smoke that had
// stopped billowing was a pattern that stood still.
//   It comes by degrees - all there once the gas hides GAS_RIM more than
// is asked - so that a cube comes and goes as the gas thickens and
// thins, and does not blink.
//   `e`: the gas where it was looked at (as gasAt), `at`: where that was
// (from the eye), `g`: the grid its colour is to be read in.
//   (One read of the field: a second, for finer lumps on these, was a
// quarter of what a cube cost to ask about. And the field kept, not
// worked out - gas.rs, `lumps`.)
float gasCubeIs(vec3 c0, float s, vec3 anchor, out vec2 e, out vec3 at, out int g) {
    vec3 mid = c0 + 0.5 * s;
    vec3 q = mid - pc.gasMore[1].xyz;
    bool fine = s < 0.75;
    vec4 lump = fine ? textureLod(gasLumps, q * (1.0 / 16.0), 0.0) : textureLod(gasLumps, q * (1.0 / 64.0), 0.0).gbar;
    at = mid - anchor + (lump.gba - 0.5) * (fine ? GAS_WARP : 4.0 * GAS_WARP);
    e = gasAt(at, g);
    if (e.x <= GAS_CUBE_LO) return 0.0;
    float asks = GAS_CUBE_LO * exp2(max(lump.r - GAS_FEWEST, 0.0) * (log2(GAS_CUBE_HI / GAS_CUBE_LO) / (1.0 - GAS_FEWEST)));
    return smoothstep(1.0, 1.0 + GAS_RIM, e.x / asks);
}
#endif

// How far off a cube a quarter of a metre wide is GAS_CUBE_PX pixels
// across (m).
float gasCubeFar() {
    return 0.125 * pc.params.w / (pc.params.x * GAS_CUBE_PX);
}

// The edge of the cubes about `dist` metres off: a quarter of a metre,
// and twice that from each doubling of gasCubeFar() on. (By comparing,
// here and below: with a logarithm and a power for it, four cubes asked
// about were sixteen of those to a pixel of smoke.)
float gasCubeNear(float dist) {
    float r = dist / gasCubeFar();
    return r < 1.0 ? 0.25 : r < 2.0 ? 0.5 : r < 4.0 ? 1.0 : r < 8.0 ? 2.0 : 4.0;
}

// The cube the place `q` is in (metres in the cubes' lattice, which is
// the world's; the eye is at `anchor` in it, and `q` is `t` metres from
// the eye): its edge, and `c0`, its low corner. Of the cubes about the
// place - a quarter of a metre, a half, and so on to four metres
// (GAS_CUBE_SIZES doublings) - it is the largest whose own middle is far
// enough off for its size (`far`: gasCubeFar()), so that whoever asks
// about any place in a cube is given that cube, and a cube is one size
// all over. (By how far off the place itself is, where that leaves no
// doubt: everywhere but within a cube or two of where the sizes change.)
float gasCubeOf(vec3 q, float t, vec3 anchor, float far, out vec3 c0) {
    float r = t / far;
    float s = r < 1.0 ? 0.25 : r < 2.0 ? 0.5 : r < 4.0 ? 1.0 : r < 8.0 ? 2.0 : 4.0;
    // (the nearest distance at which the size changes)
    float turn = far * (r < 1.5 ? 1.0 : r < 3.0 ? 2.0 : r < 6.0 ? 4.0 : 8.0);
    c0 = floor(q / s) * s;
    if (abs(t - turn) < 2.0 * s + 0.5) {
        s = 0.25;
        c0 = floor(q * 4.0) * 0.25;
        float sk = 4.0, least = 8.0 * far;
        for (int k = GAS_CUBE_SIZES; k > 0; k--) {
            vec3 ck = floor(q / sk) * sk;
            vec3 mk = ck + 0.5 * sk - anchor;
            if (dot(mk, mk) >= least * least) {
                s = sk;
                c0 = ck;
                break;
            }
            sk *= 0.5;
            least *= 0.5;
        }
    }
    return s;
}

// The veil of the gases along `rd` from `origin` (m), over something
// `len` metres along it: as `cloudAffine`, and laid over what that has
// made of it. For a ray that is not the eye's own - what a mirror shows:
// a cell at a time, and no cubes. (The eye's own rays have none of the
// gas laid over them here: see above.)
void gasAffine(vec3 origin, vec3 rd, float len, inout float keep, inout vec3 add) {
    vec3 from = origin - pc.pos.xyz;
    vec3 inv = 1.0 / (rd + vec3(equal(rd, vec3(0.0))) * 1e-9);
    float through = 1.0;   // how much still shows through
    vec3 mine = vec3(0.0); // the gas's light gathered so far
    float first = -1.0;
    // (towards the sun its thin parts are bright)
    float sunVeil = 0.5 + 0.8 * pow(max(dot(rd, pc.sun.xyz), 0.0), 4.0);
    vec3 skyUp = skyAmbient(vec3(0.0, 1.0, 0.0)) * 0.8;
    int n = int(pc.gasN.x);
    for (int g = 0; g < n && through > GAS_LEFT; g++) {
        if (!gasHas(g)) continue;
        float cell = pc.gasLo[g].w;
        // the cells that hold any, as far as the grid reaches
        vec3 reach = GAS_REACH * cell;
        vec3 lo = max(pc.gasLo[g].xyz + pc.gasFrom[g].xyz * cell, -reach);
        vec3 hi = min(pc.gasLo[g].xyz + pc.gasUpto[g].xyz * cell, reach);
        vec3 ta = (lo - from) * inv, tb = (hi - from) * inv;
        vec3 tn = min(ta, tb), tf = max(ta, tb);
        float t0 = max(max(tn.x, tn.y), max(tn.z, 0.0));
        float t1 = min(min(tf.x, tf.y), min(tf.z, len));
        float t = t0 + 0.5 * cell;
        for (int k = 0; k < 72 && t < t1 && through > GAS_LEFT; k++, t += cell) {
            vec3 p = from + rd * t;
            vec3 uvw = gasUvw(g, p);
            vec2 e = gasNow(textureLod(gasSmooth, uvw, 0.0), g);
            float takes = 1.0 - exp(-e.x * gasShare(g, p) * cell);
            if (takes > 1e-4) {
                vec3 tint = textureLod(gasSmooth, uvw + GAS_TINTS, 0.0).rgb;
                mine += through * takes * tint * gasLight(e.y, sunVeil, skyUp);
                through *= 1.0 - takes;
                if (first < 0.0) first = t;
            }
        }
    }
    if (first >= 0.0) {
        float left = max(through - GAS_LEFT, 0.0) / (1.0 - GAS_LEFT);
        keep *= left;
        // (haze between the eye and the gas, as on anything)
        add = add * left + aerialPerspective(mine / max(1.0 - through, 1e-3), rd, first) * (1.0 - left);
    }
}

// Is there anything of this kind - a cloud, a puff of gas - to lay over
// what a ray shows?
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
//   `gases`: and with the veil of the gases laid over that - for a ray
// that is not the eye's own (see `gasAffine`).
void cloudAffine(vec3 origin, vec3 dir, float len, bool gases, out float keep, out vec3 add) {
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
    if (gases && pc.gasN.x > 0.0) gasAffine(origin, dir, len, keep, add);
}

// What is seen along `dir` from `origin`, once the clouds are in the way:
// `col` is the radiance of what lies `len` metres along it.
// (`gases`: see cloudAffine.)
vec3 cloudOverFrom(vec3 col, vec3 origin, vec3 dir, float len, bool gases) {
    float keep;
    vec3 add;
    cloudAffine(origin, dir, len, gases, keep, add);
    return col * keep + add;
}

vec3 cloudOver(vec3 col, vec3 dir, float len, bool gases) {
    return cloudOverFrom(col, pc.pos.xyz, dir, len, gases);
}
