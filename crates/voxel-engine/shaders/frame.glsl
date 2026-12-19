// Per-frame parameters shared by every pass (mirrors types.rs FrameParams).
//
// Near positions are relative to a camera-aligned grid origin. Moving the
// tree updates only the integer nearRoot used by traversal. Far positions
// are relative to the far root. The two origins carry the world-space
// phases and coordinates of light, noise, wind and water (corner.rs).

layout(std140, binding = 12) uniform Frame {
    vec4 pos;         // xyz = camera position (meters, from the near drawing origin), w = how high it is over the world's datum (m)
    vec4 right;       // w = sunlight grid phase across the sun
    vec4 up;          // xyz = camera up, w = tan(fovy/2)
    vec4 forward;     // w = sunlight grid phase on the other axis
    vec4 prevPos;     // previous camera xyz, w = previous sunlight blend weight
    vec4 prevRight;   // w = previous sunlight stereographic x
    vec4 prevUp;      // w = tan(previous fovy/2), even when only zoom changed
    vec4 prevForward; // w = previous sunlight stereographic z
    vec4 params;      // x = tan(fovy/2), y = aspect, z = width, w = height
    vec4 misc;        // x = frame index, y = near root size (voxels), z = lod bias, w = debug mode
    vec4 misc2;       // xy = beam workgroup dimensions (0 = off), z = frame index mod 16, w = trace mode (see traceMode)
    vec4 misc3;       // x = far root index (bits), y = frames at fixed view and rate, z = far/near scale, w = enabled
    vec4 sun;         // xyz = direction to the sun, w = angular radius (rad)
    vec4 sunColor;    // rgb = sun irradiance at the surface, w = exposure
    vec4 atmo;        // x = relative Rayleigh density at the eye, y = haze scale height (m), z = haze extinction at the eye (1/m), w = experiment knob
    vec4 ambUp;       // sky irradiance on an up-facing surface, w = environment response
    vec4 ambSide;     // vertical surface, w = star catalogue seed (bits)
    vec4 ambDown;     // ground bounce, w = isotropic multiple scattering phase
    vec4 light;       // x = frame counter for the cache's stamps, y = request queue capacity, z = samples to converge, w = temporal start enabled
    vec4 light2;      // x = refinement samples per frame (budget), y = camera exactly at rest, z = ... for this many jitter cycles, w = the eye is in transparent matter (under water)
    vec4 tops;        // x = top of near content (voxels), y = top of far content (far units), z = camera travel since last frame (voxels), w = distance from the camera to the nearest content (voxels)
    vec4 cloudN;      // x = how many clouds (see weather.glsl), y = how strong the wind is at the eye (voxels a gust moves what sways), z = how far the gusts travelled since last frame (radians of their wave), w = 1: what the rays up off water met last frame may start this frame's (mirrorlist.comp)
    vec4 cloudA[2];   // xyz = the middle of a cloud's base (m), w = its radius (m)
    vec4 cloudB[2];   // x = height (m), y = share of the sun let through beneath, z = veil beneath (1/m), w = cells high
    vec4 cloudC[2];   // rgb = colour, w = cell size (m)
    vec4 wind;        // xy = where the wind blows to (x, z; unit length), z = how far a gust moves what sways (voxels; 0: calm), w = how far the gusts have travelled past the near drawing origin (radians of their wave)
    vec4 wind2;       // x = how far from the eye sway is worked out (voxels), y = radians of a gust's wave per voxel along the wind, z = how many wind zones, w = the swell's phase at that corner (radians)
    vec4 windZone[2]; // where the wind blows harder: xy = centre (m from the corner: x, z), z = radius (m), w = how much harder (in multiples, added)
    vec4 hotLo[4];    // boxes of the world just changed: xyz = corner (voxels), w = 1 if in use
    vec4 hotHi[4];    // opposite corner, w=1 during the first visit
    vec4 gasN;        // the gases (see weather.glsl): x = how many grids of them (four - cells of a metre, three, nine, twenty-seven - or none), y = how far this frame is from their state of a step ago to their last (0..1)
    vec4 gasLo[8];    // of grid g (the first four; the rest of each of these are unused): xyz = its low corner from the eye (m), w = a cell's edge (m)
    vec4 gasColour[8];// unused (a cell's colour is in the image with it)
    vec4 gasFrom[8];  // xyz = the first cell to look at, w = which grid of the image
    vec4 gasUpto[8];  // xyz = one past the last (the same as the first: nothing in this grid), w = what a full byte stands for: how much a metre of a cell hides
    vec4 gasMore[8];  // [0].xyz = where the eye is in the lattice the gases' cubes are of (m, within 64 each way); [1].xyz = how far the lumps they are drawn in have drifted (m, within 64)
    vec4 gasInnerLo[8];// unused
    vec4 gasInnerHi[8];// unused
    vec4 sheetN;      // liquid lying in sheets (sheet.glsl): x = 1 if there is any - 2 if within a tile of the eye, y = a cell's edge (m), z = its material, w = a tile's edge (m)
    vec4 sheetMap;    // xy = the low corner of the map of its tiles from the eye (m: x, z), z = how high the eye is (m), w = tiles to the map's edge
    vec4 farAt;       // the far tree: xyz = where the near drawing origin stands in it (far units), w = its root's size (far units)
    ivec4 nearRoot;   // xyz = near root in drawing voxels, w = latest local edit age + 1
    ivec4 corner[2];  // drawing origins in world coordinates, in their own units, wrapped to 32 bits
    vec4 drift[2];    // the tint that drifts over metres, for a place said from each drawing origin: xy = what to add to it in the lattice of 9 m, zw = in that of 47 m (svo.glsl, valueNoise2)
    uvec4 driftK[2];  // ... and x, y = what to add to those lattices' hashes
    vec4 ripple[3];   // water.glsl: still lattice offsets in xy, moving in zw
    uvec4 rippleK;    // ... and x, y, z = what to add to the still hashes
    uvec4 chopK;      // ... and to the moving hashes
    vec4 phase;       // x = blade tremble (turns), y,z = swash at the corner (radians), w = ticks since gradual sun change plus one, or zero
    uvec4 localLights; // BVH node count, cache generation, indirect terms, flags (body bit 0, bins bit 1, split bit 2, fast sun bit 3, mixed depth/history bits 4,5, bounce age bits 8..15, last lamp age bits 16..31)
    uvec4 holeRect;    // xy = G-buffer origin, z = stride, w = first recovery ray
    vec4 lampMotion[2]; // low/high swept bounds in metres, w = time since change + 1 / retained ticks
    uvec4 lampSectors[8]; // 32x32 sectors, 8m each
    vec4 backdrop;    // xyz = clear colour, w = star brightness or -1 for atmosphere
    vec4 refined[2];  // recently refined bounds in drawing voxels; w = active, nearest possible distance
    uvec4 blockerAges[64]; // 32x32 horizontal sectors, packed bytes
    vec4 mist[2];     // eye from bank centre (m), extinction, then reciprocal radii
    vec4 skyTint;     // RGB gain for scattered light at the zenith
    vec2 addedScale;  // pixels to start-depth tiles, zero if unchanged
    uvec2 colorShift; // snorm2x16 location of each colour grid, now and last frame
    uvec4 addedDepth[60]; // 48 x 20 packed bytes, steps of 8 voxels
} pc;

const uint MAT_FINISH = 32u;
// Material::relief, independent of finish for transparent panes.
const uint MINERAL = 1u, RUNNING_BOND = 2u, BOARDS = 3u,
           GRAIN = 4u, OVERLAP = 5u, WEAVE = 6u, LATTICE = 7u, SETTS = 8u, AGGREGATE = 9u;
uint reliefPattern(uint flags) { return (flags >> 6u) & 15u; }
bool hasEmission() { return (pc.localLights.z & 1u) != 0u; }

bool usesLocalIrradiance() { return (pc.localLights.x | pc.localLights.z) != 0u; }

// The shared-exponent irradiance cache and reflected radiance can carry at
// most 65408. Saturate before the filmic curve squares a large finite input.
vec3 emittedRadiance(vec3 color, float emission) {
    return clamp(color * emission, vec3(0), vec3(65408.0));
}

const float VOXEL_M = 0.0625;

// The world's cell that the cell `q` of tree `tree` is, for cells of
// 2^level of that tree's units: what a hash of a cell is to be a hash
// of - a voxel's grain, the key of a lighting texel - so that it is the
// same cell's whichever corner the tree stands at. (A corner is a whole
// number of shift cells, and no cell that is hashed is larger than one.
// With every corner at the world's origin this is `q`.)
ivec3 worldCell(ivec3 q, uint tree, uint level) {
    return q + (pc.corner[tree].xyz >> int(level));
}

// Does the ray from `ro` (voxels) along `dir`, as far as `tMost`, pass
// through a box of the world that has just been changed?
bool throughChange(vec3 ro, vec3 dir, float tMost, out bool fresh) {
    bool changed = false;
    fresh = false;
    for (int i = 0; i < 4; i++) {
        if (pc.hotLo[i].w < 0.5) break;
        vec3 inv = 1.0 / (dir + vec3(equal(dir, vec3(0.0))) * 1e-9);
        vec3 a = (pc.hotLo[i].xyz - ro) * inv, b = (pc.hotHi[i].xyz - ro) * inv;
        vec3 lo = min(a, b), hi = max(a, b);
        float t0 = max(max(lo.x, lo.y), max(lo.z, 0.0));
        float t1 = min(min(hi.x, hi.y), hi.z);
        if (t0 <= min(t1, tMost)) {
            changed = true;
            fresh = pc.hotHi[i].w > .5;
            if (fresh) break;
        }
    }
    return changed;
}

bool throughChange(vec3 ro, vec3 dir, float tMost) {
    bool fresh;
    return throughChange(ro, dir, tMost, fresh);
}

// Projecting a current ray into history must use the old lens for
// both the trace start and resolve. Aspect changes reset the history.
vec2 previousNdc(vec3 v, float depth) {
    return vec2(dot(v, pc.prevRight.xyz) / (depth * pc.prevUp.w * pc.params.y),
               -dot(v, pc.prevUp.xyz) / (depth * pc.prevUp.w));
}

vec3 cameraRay(vec2 uv) {
    return normalize(
        pc.forward.xyz
        + uv.x * pc.params.x * pc.params.y * pc.right.xyz
        + uv.y * pc.params.x * pc.up.xyz);
}

// How much of the image is traced each frame: 0 = every pixel, 1 = a
// checkerboard (each pixel every second frame), 2 = one pixel of every 2x2
// block (each pixel every fourth frame), 3 = one pixel of every other 2x2
// block, the blocks themselves in a checkerboard (each pixel every eighth
// frame), 4 = one pixel of one 2x2 block in four (each pixel every
// sixteenth frame). The rest is carried over from history by the resolve
// pass, which validates it by geometry.
//
// (Tried, 2026-12-09: the rate by the tile - a tile of 64x64 pixels whose
// nearest content moves less than a third of a pixel a frame sits every
// second cycle of mode 2's pattern out, less than a tenth three in four;
// the scheduler gives it no rays, and shade, resolve, the mirror list
// and the holes leave its cells alone. The benchmark flight, headless:
// 2.93 ms a frame to 2.71, the trace pass 1.91 to 1.72 - and the far
// forest in those tiles visibly soft, in stripes a tile wide beside the
// tiles whose turn it was: what history carries is resampled every
// frame, and a tile with no ray for four frames is resampled four times
// over with nothing fresh among it. 6.8% of the picture more than 8/255
// from the same flight traced as ever. With the limits at a twentieth
// and a fiftieth of a pixel only sky sits out: nothing lost, and
// nothing gained - 1.84 ms for 1.84. What it would take is carrying a
// tile over from the frame it was last traced in, once, not frame by
// frame. The prototype is in the stash of that date.)
#ifdef RESOLVE_PASS
// A fixed mode allows the compiler to drop the other reconstruction
// patterns, including their neighbour lookups. A negative value shares
// the ordinary uniform path for full and checkerboard resolution.
layout(constant_id = 9) const int RESOLVE_MODE = -1;
#endif
int traceMode() {
#ifdef RESOLVE_PASS
    if (RESOLVE_MODE >= 0) return RESOLVE_MODE;
#endif
    return int(pc.misc2.w + 0.5);
}

// Modes 2 and 3: which pixel of a 2x2 block is traced, when the block is.
// Over four turns: (0,0), (1,1), (1,0), (0,1) - diagonal first, so two
// turns already make a checkerboard. (Mode 3 takes two frames a turn,
// mode 4 four.)
uvec2 quadOffset() {
    uint f = uint(pc.misc2.z);
    uint ph = (traceMode() == 3 ? f >> 1 : traceMode() == 4 ? f >> 2 : f) & 3u;
    return uvec2(((ph + 1u) >> 1) & 1u, ph & 1u);
}

// Mode 4: which 2x2 block of each four (2x2 of them) is traced this
// frame - in the same order, a turn a frame.
uvec2 blockOffset() {
    uint ph = uint(pc.misc2.z) & 3u;
    return uvec2(((ph + 1u) >> 1) & 1u, ph & 1u);
}

// Mode 3: which 2x2 blocks are traced this frame ((x + y) & 1 of the block).
uint quadParity() {
    return uint(pc.misc2.z) & 1u;
}

// What a pass keeps at a pixel from frame to frame (the image a mirrored
// ray found, how far one has got) is as old as that pixel's own last
// ray: a pixel has one in four, eight or sixteen frames, in modes 2 to 4.
// `tracedAgo` - how many frames ago `c` had its ray, counting from the
// frame before this one (1: last frame). `tracedLast` - the pixel of
// `c`'s block that had one last frame: what is kept there is of last
// frame, and of what was seen within a few pixels of `c` then. (As the
// pattern above; for a few frames after the share traced changes, wrong,
// and harmlessly.) `restFrames` - how many frames the camera has now
// been exactly at rest (renderer.rs, `rest_cycles`).
uint tracedAgo(ivec2 c) {
    int mode = traceMode();
    if (mode < 2) return 1u;
    uint f = uint(pc.misc2.z);
    uvec2 o = uvec2(c) & 1u;
    uint a = (o.x ^ o.y) != 0u ? 3u - o.x : o.x;
    if (mode == 2) return ((f + 15u - a) & 3u) + 1u;
    if (mode == 3) return ((f + 15u - (2u * a + (uint((c.x >> 1) + (c.y >> 1)) & 1u))) & 7u) + 1u;
    uvec2 b = (uvec2(c) >> 1) & 1u;
    return ((f + 15u - (4u * a + ((b.x ^ b.y) != 0u ? 3u - b.x : b.x))) & 15u) + 1u;
}

ivec2 tracedLast(ivec2 c) {
    int mode = traceMode();
    if (mode < 2) return c;
    uint f = (uint(pc.misc2.z) + 15u) & 15u;
    uint ph = (mode == 3 ? f >> 1 : mode == 4 ? f >> 2 : f) & 3u;
    ivec2 q = ivec2(((ph + 1u) >> 1) & 1u, ph & 1u);
    if (mode == 2) return (c & ~1) + q;
    if (mode == 3) {
        int by = c.y >> 1;
        return ivec2(((c.x >> 2) * 2 + int((f + uint(by)) & 1u)) * 2, by * 2) + q;
    }
    uint bp = f & 3u;
    return ((c >> 2) * 2 + ivec2(((bp + 1u) >> 1) & 1u, bp & 1u)) * 2 + q;
}

float restFrames() {
    int mode = traceMode();
    return floor(pc.light2.z * (mode == 4 ? 130.0 : mode == 3 ? 66.0 : mode == 2 ? 34.0 : 18.0) + 0.5);
}

// Sub-pixel jitter used by the temporal accumulation.
vec2 frameJitter() {
    // a pixel is traced every 2^mode frames: advance the phase at that
    // rate so each pixel still sees all eight offsets
    uint fi = (uint(pc.misc.x) >> uint(traceMode())) & 7u;
    // Equal area strata along both axes. Keep opposite samples paired
    // so the average ray of a complete cycle passes through the pixel
    // centre. A small reconstruction fringe covers near-horizontal trim.
    const ivec2 samples[8] = ivec2[8](
        ivec2(-7,1), ivec2(7,-1), ivec2(-1,-7), ivec2(1,7),
        ivec2(-5,-5), ivec2(5,5), ivec2(-3,3), ivec2(3,-3));
    if (traceMode() == 2 && pc.misc3.y == 0.) {
        // A moving quad gets one fresh ray. With a single jitter for
        // all four frames, a thin edge can flash across the entire quad
        // in turn. Stagger the phases and keep the moving footprint
        // tighter. The stationary cycle still covers the full pixel.
        // Each column is one phase of a 2x2 quad. Each visits all
        // eight positions. Vary the order across phases to avoid
        // periodic beats when moving by half a pixel per frame.
        const uvec4 order = uvec4(0x16324546u, 0x71736467u, 0x37542300u, 0x52150021u);
        uint frame = uint(pc.misc.x);
        fi = (order[(frame >> 3u) & 3u] >> (4u * (frame & 7u))) & 7u;
        float spread = pc.colorShift.x != 0u ? .558 : .740;
        return vec2(samples[fi]) * (spread / 16.);
    }
    return vec2(samples[fi]) * (1.26 / 16.);
}

// View ray through a pixel, including this frame's jitter.
vec3 pixelRay(uvec2 pix) {
    vec2 res = pc.params.zw;
    vec2 uv = (vec2(pix) + 0.5 + frameJitter()) / res * 2.0 - 1.0;
    uv.y = -uv.y;
    return cameraRay(uv);
}

// Cell of the traced grid -> the pixel this frame traces there.
uvec2 tracedPixel(uvec2 gid) {
    int mode = traceMode();
    if (mode == 1) {
        uint parity = uint(pc.misc2.z) & 1u;
        gid.x = gid.x * 2u + ((parity + gid.y) & 1u);
    } else if (mode == 2) {
        gid = gid * 2u + quadOffset();
    } else if (mode == 3) {
        gid = uvec2(gid.x * 2u + ((quadParity() + gid.y) & 1u), gid.y) * 2u + quadOffset();
    } else if (mode == 4) {
        gid = (gid * 2u + blockOffset()) * 2u + quadOffset();
    }
    return gid;
}

// The G-buffer holds an entry for every ray of a frame and is read only by
// that frame's shading, so the entries are kept together and not at their
// pixels - where three texels in four would lie idle and every write land
// in a cache line of its own (a tenth of a millisecond of the trace pass,
// twice that on a frame of sky). The pattern's rays go by their cell of
// the traced grid; rays traced out of turn (the holes: none when every
// pixel is traced) in the part of the image the grid leaves free - to its
// right in a checkerboard, below it otherwise.
ivec2 gbufCell(uvec2 pix) {
    int mode = traceMode();
    if (mode == 1) return ivec2(pix.x >> 1, pix.y);
    if (mode == 2) return ivec2(pix >> 1);
    if (mode == 3) return ivec2(pix.x >> 2, pix.y >> 1);
    if (mode == 4) return ivec2(pix >> 2);
    return ivec2(pix);
}
ivec2 gbufHole(uint i) {
    // The list index can exceed half the pixel count on small targets,
    // especially just after a camera cut or a change of sampling rate.
    return ivec2(pc.holeRect.xy + uvec2(i % pc.holeRect.z, i / pc.holeRect.z));
}

// The integer stamp identifies a hole actually written to the full-size shaded
// image in this trace phase. Pattern rays write to the packed rayColour grid.
// The fraction carries mirrorCode for either kind of ray.
float tracedStamp() {
    return pc.misc2.z + 1.0;
}

// A pixel that shows mostly a mirror image says how far away that image
// is, in 64ths beside its stamp: what it mirrors moves across the screen
// as things at that distance do, not as the mirror's own surface does,
// and its history has to be looked for accordingly (resolve.comp).
// 0: no mirror. 63: too far to matter. Else 8 m * 1.16^code.
float mirrorCode(float metres) {
    return metres > 9e4 ? 63.0 : clamp(floor(log(max(metres, 8.0) / 8.0) / log(1.16) + 0.5), 1.0, 62.0);
}
// A pixel that looks through a pane says how far off what it sees is
// in the same six bits, to a finer and nearer scale (a window looks on
// a street, not a mountain), and says that it is one by its stamp's
// sign: 1 m * 1.12^code, 63 for too far to matter.
float paneCode(float metres) {
    return metres > 1100. ? 63.0 : clamp(floor(log(max(metres, 1.0)) / log(1.12) + 0.5), 1.0, 62.0);
}
float paneDepth(float alpha) {
    float c = floor(fract(alpha) * 64.0 + 0.5);
    if (c < 0.5) return 0.0;
    return c > 62.5 ? 5e8 : pow(1.12, c) / VOXEL_M;
}
// The distance (voxels) such a pixel's image lies at, or 0.
float mirrorDepth(float alpha) {
    float c = floor(fract(alpha) * 64.0 + 0.5);
    if (c < 0.5) return 0.0;
    return c > 62.5 ? 5e8 : 8.0 * pow(1.16, c) / VOXEL_M;
}

// Pixels history could not supply are queued and traced the next frame,
// whatever the pattern says. Their rays live after the tile list.
const uint HOLE_CAP = 1u << 18;
// Capacity of each tile metadata array (renderer/resize.rs). A device
// shares one stride across viewport sizes.
layout(constant_id = 8) const uint FRAME_TILES = 3839u;
const uint TILE_MET = FRAME_TILES;
// Every Vulkan device supports at least 65535 workgroups per axis.
// A large image can require more than that even for the mirror list.
const bool SPLIT_RAYS = FRAME_TILES * 16u + HOLE_CAP / 64u > 65535u;

// A pixel coordinate uses at most 14 bits per axis. The top bit routes
// both pattern and recovery rays through the appropriate trace pass.
// The all-ones sentinel still marks padding, including partial tiles.
const uint SWAY_RAY = 1u << 31;
uvec2 rayPixel(uint packed) {
    return uvec2(packed & 0xFFFFu, (packed & ~SWAY_RAY) >> 16);
}

// The first of them are walked in the same dispatch as the pattern's
// rays, ahead of those (trace.comp): this many places of their list,
// empty ones among them. A walk of their own, after the pattern's, took
// as long as its slowest ray - a ray that history could tell nothing
// about, a silhouette's, some hundreds of steps one after another - with
// most of the GPU idle beside it: 0.12-0.15 ms of every frame, for four
// to eight thousand rays. (Sorted by where they are on the screen they
// cost the same: it was never how they were grouped.) Holes past these
// keep a walk of their own.
const uint HOLES_WITH = 16384u;
uint holeBase() {
    return pc.holeRect.w;
}

// Is this pixel traced this frame by the pattern?
bool isTraced(uvec2 pix) {
    int mode = traceMode();
    if (mode == 1) return ((pix.x + pix.y) & 1u) == (uint(pc.misc2.z) & 1u);
    if (mode == 2) return (pix & 1u) == quadOffset();
    if (mode == 3) {
        return (pix & 1u) == quadOffset()
            && (((pix.x >> 1) + (pix.y >> 1)) & 1u) == quadParity();
    }
    if (mode == 4) return (pix & 1u) == quadOffset() && ((pix >> 1) & 1u) == blockOffset();
    return true;
}

// G-buffer, fourth word:
//   [0]     what the pixel shows stands among voxels the wind moves, near
//           the eye (only the sway pass says): GBUF_SWAYS
//   [3:1]   liquid lies on it in a sheet too thin to draw as a surface:
//           how wet it is, in sevenths (sheet.comp): GBUF_WET
//   [4]     the transparent matter in front of it is a sheet of liquid
//           that is changing (sheet.comp): GBUF_RUNS
//   [5]     ... is liquid lying in a sheet, changing or not: GBUF_SHEET
//   [11:6]  ... and its surface mirrors that much less, in sixty-thirds
//           (sheet.comp, of a surface met by a step of it at a look
//           nearly level; 0 of all water in the tree): GBUF_DIM
//   [21:12] transparent matter in front of the surface: 0 for none, else
//           1 + 64 * log2(1 + how far the ray went through it, voxels)
//   [30:22] on opaque terrain, face, log4(cell size), tree and lighting normal mode for body-to-lamp rays
//   [29:22] on transparent matter, its material
//   [30]    ... entered through a face that looks up (it mirrors the sky)
//   [31]    the third word is the pixel's lighting itself (sun visibility
//           | sky visibility << 16) rather than its lighting-cache slot
const uint GBUF_LIGHT_INLINE = 1u << 31;
const uint GBUF_SWAYS = 1u;
const uint GBUF_WET = 14u;
const uint GBUF_RUNS = 16u;
const uint GBUF_SHEET = 32u;
const uint GBUF_DIM = 63u << 6;

// A thin upright solid can use the bits reserved for sheets. Its
// horizontal normal is an unoriented bearing, one half turn in 8 bits.
// A horizontal top, liquid or moving sheet never has this encoding.
uint packPane(vec3 n) {
    uint b = uint(round((atan(n.z, n.x) + 3.14159265) * (256. / 3.14159265))) & 255u;
    return 2u | ((b & 3u) << 2) | ((b >> 2) << 6);
}
bool hasPane(uint word) {
    return (word & (2u | GBUF_SHEET | (1u << 30))) == 2u && ((word >> 12) & 1023u) != 0u;
}
vec3 paneNormal(uint word, vec3 dir) {
    float a = float(((word >> 2) & 3u) | ((word >> 4) & 252u)) * (3.14159265 / 256.);
    vec3 n = vec3(cos(a), 0., sin(a));
    return dot(n, dir) > 0. ? -n : n;
}

uint packClear(float clearT, float lenVox, uint mat, bool top) {
    if (clearT < 0.0) return 0u;
    uint code = 1u + min(uint(log2(1.0 + max(lenVox, 0.0)) * 64.0), 1022u);
    return (code << 12) | ((mat & 0xFFu) << 22) | (top ? 1u << 30 : 0u);
}

// Metres of transparent matter the word records (0: none).
float clearMetres(uint word, float voxelM) {
    uint code = (word >> 12) & 1023u;
    return code == 0u ? 0.0 : (exp2(float(code - 1u) / 64.0) - 1.0) * voxelM;
}

uint pcgHash(uint v) {
    v = v * 747796405u + 2891336453u;
    v = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (v >> 22u) ^ v;
}

float rand01(inout uint state) {
    state = pcgHash(state);
    return float(state >> 8) * (1.0 / 16777216.0);
}

// Octahedral unit-vector packing, 16+16 bits.
uint packNormal(vec3 n) {
    n /= (abs(n.x) + abs(n.y) + abs(n.z));
    vec2 e = n.z >= 0.0 ? n.xy : (1.0 - abs(n.yx)) * vec2(n.x >= 0.0 ? 1.0 : -1.0,
                                                           n.y >= 0.0 ? 1.0 : -1.0);
    uvec2 q = uvec2(clamp(e * 0.5 + 0.5, 0.0, 1.0) * 65535.0 + 0.5);
    return q.x | (q.y << 16);
}

vec3 unpackNormal(uint p) {
    vec2 e = vec2(float(p & 0xFFFFu), float(p >> 16)) * (2.0 / 65535.0) - 1.0;
    vec3 n = vec3(e, 1.0 - abs(e.x) - abs(e.y));
    float t = max(-n.z, 0.0);
    n.x += n.x >= 0.0 ? -t : t;
    n.y += n.y >= 0.0 ? -t : t;
    return normalize(n);
}

// An emitting surface also carries its palette byte. Twelve bits per octahedral
// coordinate keep the existing four-word G-buffer and full precision on other hits.
uint emittingNormal(vec3 n, uint material) {
    uint p = packNormal(n);
    return ((p >> 4) & 4095u) | ((p >> 20) << 12) | (material << 24);
}

vec3 readEmittingNormal(uint word) {
    uint x = word & 4095u, y = (word >> 12) & 4095u;
    return unpackNormal(((x << 4) | (x >> 8)) | (((y << 4) | (y >> 8)) << 16));
}

// Sticky near-depth history: a depth with its age in the low six bits.
// Age counts the rays that went through the pixel since and did not reach
// that depth: frames in which nothing looked do not count against it.
const uint NEAR_AGE_MASK = 63u;
// Misses a held depth survives. At rest: two full jitter cycles - the
// ray that found it comes round again within one, and until then every
// other ray of the pixel must still start in front of it. In motion a
// held depth is only a caution (a thin thing is hit now and then, and
// should not be forgotten between hits), and every one of them makes the
// rays around it start early: a few misses are enough.
const uint NEAR_HOLD_REST = 16u;
const uint NEAR_HOLD_MOVING = 6u;
#define NEAR_HOLD (pc.light2.y > 0.5 || pc.misc3.y > 0. ? NEAR_HOLD_REST : NEAR_HOLD_MOVING)
// The age of what is not held at all (a guess, or nothing).
const uint NEAR_EXPIRED = NEAR_AGE_MASK;

float nearDepth(float stored) {
    return uintBitsToFloat(floatBitsToUint(stored) & ~NEAR_AGE_MASK);
}

// Nearest newly occupied cell in this tile, rounded towards the eye.
// Four byte-sized depth keys in each word, 48 tiles per row.
float addedStart(uvec2 pix) {
    uvec2 tile = uvec2((vec2(pix) + 0.5) * pc.addedScale.xy);
    uint word = pc.addedDepth[3u * tile.y + (tile.x >> 4u)][(tile.x >> 2u) & 3u];
    uint code = bitfieldExtract(word, int((tile.x & 3u) * 8u), 8);
    return code == 255u ? 1e30 : 8. * float(code);
}
