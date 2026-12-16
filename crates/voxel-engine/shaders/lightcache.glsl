// World-space lighting cache.
//
// Sun visibility and sky visibility are stored per lighting texel - one
// voxel face up close, a pixel-sized cell far away - in an open-addressed
// hash table that lives across frames. A texel is traced a few times when
// it first becomes visible and then simply read: lighting cost follows what
// newly comes into view, not the pixel count, and what the eye rests on is
// converged and noise-free.
//
// Four fingerprints per bucket (0 = empty). Splitting the keys and
// values into separate buffers took a fifth of the trace pass at rest.
#include "lightbucket.glsl"
layout(std430, binding = 40) buffer EmissionCache { uint lcEmission[]; };

const uint LC_SLOTS_LOG2 = 24u;
const uint LC_BUCKET_MASK = (1u << (LC_SLOTS_LOG2 - 2u)) - 1u;
// value was copied from the coarser texel this surface used a moment ago
const uint LC_SEEDED = 1u << 24;
// Bits 26..30 hold one plus the new sun sample count while the
// direction changes gradually. Keep sky and local lighting converged.
const uint LC_RELIGHT = 1u << 26;
const uint LC_SUN_COUNT = 31u << 26;
const uint LC_LAMP = 1u << 31;
// While accumulating a new sun estimate, there is no use for the
// settled-value outlier bit. Reuse it to mark an indirect-only update
// so a flickering lamp cannot cause a flickering shaft of sunlight.
const uint LC_DOUBT = 1u << 25;
const uint LC_BOUNCE_ONLY = LC_DOUBT;
// Stamps advance every eight frames. Age entries on a change of key space.
const uint LC_EPOCH_STRIDE = 96u;

// The stamp an entry used now would carry. Each slot's turns over on a
// frame of its own out of the eight: all at once, the first frame of
// every eight rewrote every entry on screen and cost a sixth of a
// millisecond more than the rest.
uint lcStamp(uint slot) {
    // A generation change makes every earlier key unreachable. Advance
    // the stamp past the eviction threshold too, or successive edits fill the cache
    // with inaccessible slots and the shaded surfaces go bright.
    return (((uint(pc.light.x) + (slot & 7u)) >> 3) + pc.localLights.y * LC_EPOCH_STRIDE) & 0xFFFFu;
}

// The normal of the voxel face the primary or reflected ray entered.
// Keep it separately from a smoothed normal so that a shadow ray starts
// on the empty side of a thin wall even in a coarse lighting texel.
uint lcFace(vec3 n) {
    uint axis = n.x != 0.0 ? 0u : (n.y != 0.0 ? 2u : 4u);
    return axis + uint(n.x + n.y + n.z > 0.0);
}
vec3 lcFaceNormal(uint face) {
    vec3 n = vec3(0);
    n[face >> 1u] = (face & 1u) == 0u ? -1.0 : 1.0;
    return n;
}

void lcHash(ivec3 q, uint tag, out uint bucket, out uint fp) {
    // Keep the 22 bucket bits independent of the fingerprint. If both
    // come from one 32-bit hash, equal row offsets make entire strips
    // of a floor share lighting (see the parallel_rows Vulkan test).
    uvec3 cell = uvec3(q);
    uint generation = pc.localLights.y;
    uint h = cell.x + pcgHash(cell.y + pcgHash(cell.z + pcgHash(tag ^ (generation * 0x9E3779B9u))));
    uint k = (cell.x * 0x85EBCA77u ^ cell.z) + cell.y * 0x165667B1u
           + tag * 0xD3A2646Du + generation * 0x9E3779B9u;
    bucket = pcgHash(h) & LC_BUCKET_MASK;
    fp = max(pcgHash(k), 1u);
}

uint lcAge(uint y, uint slot) {
    return (lcStamp(slot) - ((y >> 8) & 0xFFFFu)) & 0xFFFFu;
}

bool lcSplit() { return (pc.localLights.w & 4u) != 0u; }

// LampClock adds one tick as the last lamp goes away. Count how many
// boundaries this particular slot has crossed since that frame. No
// old value can carry this frame's stamp, even across a clock wrap.
bool lcBeforeDark(uint state, uint slot) {
    uint elapsed = pc.localLights.w >> 16u;
    uint phase = (uint(pc.light.x) + slot) & 7u;
    return elapsed != 0u && lcAge(state, slot) > ((elapsed + 6u - phase) >> 3u);
}

void lcSeedLocal(uint slot, uint parent) {
    uint indirect = 0u;
    if (lcSplit()) {
        indirect = lcStoredIndirect(parent, lcEmission[parent]);
        lcEmission[slot] = indirect;
    }
    // The parent need not have been visited since the last lamp left.
    LC_LOCAL(slot) = !usesLocalIrradiance() || lcBeforeDark(LC_Y(parent), parent)
        ? indirect : LC_LOCAL(parent);
}

// An empty local contribution needs no second trip to this bucket
// during shading. Keep the full slot for a pending refresh, a nonzero
// local term, or the view that displays exact sample counts.
bool lcInline(uint slot) {
    return pc.misc.w != 5.0 && (!usesLocalIrradiance() || LC_LOCAL(slot) == 0u);
}

uint lcMatch(uint base, uvec4 keys, uint fp) {
    if (keys.x == fp) return base;
    if (keys.y == fp) return base + 1u;
    if (keys.z == fp) return base + 2u;
    if (keys.w == fp) return base + 3u;
    return LC_NONE;
}

// An overflow key has a second, independent address in the same
// allocation. The odd stride cannot send any fingerprint back to its
// home bucket. No additional read on a primary hit.
uint lcOther(uint bucket, uint fp) {
    return (bucket + (fp | 1u)) & LC_BUCKET_MASK;
}

uint lcFind(ivec3 q, uint tag) {
    uint bucket, fp;
    lcHash(q, tag, bucket, fp);
    uvec4 keys = lc[bucket].key;
    uint slot = lcMatch(bucket * 4u, keys, fp);
    // Slots fill in order. They change owners but do not go back to
    // zero between clears. Until all four have been used, none of
    // this bucket's keys can have spilled.
    if (slot != LC_NONE || keys.w == 0u) return slot;
    uint other = lcOther(bucket, fp);
    return lcMatch(other * 4u, lc[other].key, fp);
}

// Keep a surface used in the last few frames safe from replacement,
// even on a busy flight. A cold slot still holds its light until a miss
// actually needs it. Reserving every slot for 768 frames led to bright
// unshaded flecks after camera cuts between detailed scenes.
const uint LC_HOT = 4u;

uint lcReserve(uint base, uvec4 keys, uint fp, inout bool claimed) {
    // Claim against the same snapshot. A racing insertion of this
    // fingerprint is handled by the compare-and-swap below.
    for (uint i = 0u; i < 4u; i++) {
        uint k = keys[i];
        if (k != 0u && lcAge(LC_Y(base + i), base + i) < LC_HOT) continue;
        uint prev = atomicCompSwap(LC_KEY(base + i), k, fp);
        if (prev == k) {
            LC_X(base + i) = 0u;
            // A later frame may light this same surface with its first lamp.
            LC_LOCAL(base + i) = 0u;
            if (lcSplit()) lcEmission[base + i] = 0u;
            LC_Y(base + i) = lcStamp(base + i) << 8;
            claimed = true;
            return base + i;
        }
        if (prev == fp) return base + i; // another pixel of this texel won
    }
    return LC_NONE;
}

uint lcFindOrInsert(ivec3 q, uint tag, out bool claimed) {
    claimed = false;
    uint bucket, fp;
    lcHash(q, tag, bucket, fp);
    uint base = bucket * 4u;
    uvec4 keys = lc[bucket].key;
    uint found = lcMatch(base, keys, fp);
    if (found != LC_NONE) return found;
    uint other = lcOther(bucket, fp);
    uvec4 more;
    if (keys.w != 0u) {
        // An older spill may still be live even if a home slot is cold.
        more = lc[other].key;
        found = lcMatch(other * 4u, more, fp);
        if (found != LC_NONE) return found;
    }
    found = lcReserve(base, keys, fp, claimed);
    if (found != LC_NONE) return found;
    if (keys.w == 0u) {
        // Another invocation took the last free slot.
        more = lc[other].key;
        found = lcMatch(other * 4u, more, fp);
        if (found != LC_NONE) return found;
    }
    return lcReserve(other * 4u, more, fp, claimed);
}

// Incident light on a second surface can also reach a nearby receiver.
const float BOUNCE_M = 4.;
uint lcRefreshBounce(uint y) {
    bool sunCurrent = (y & LC_SUN_COUNT) == 0u || (y & LC_BOUNCE_ONLY) != 0u;
    return (y & 0x81FFFFFFu) | LC_RELIGHT | (sunCurrent ? LC_BOUNCE_ONLY : 0u);
}

// Blockers::params folds small receivers into 16 m sectors. Wider
// texels can straddle sectors, so they use the latest change anywhere.
uint lcBlockerAge(vec3 point, float width, bool farTree) {
    float scale = farTree ? pc.misc3.z : 1.;
    if (width * scale > 64.) return uint(pc.nearRoot.w);
    vec2 p = farTree ? (point.xz - pc.farAt.xz) * scale : point.xz;
    uvec2 cell = (uvec2(ivec2(floor(p))) + uvec2(pc.corner[0].xz)) >> 8u;
    uint i = ((cell.y & 31u) << 5) | (cell.x & 31u);
    uint word = pc.blockerAges[i >> 4u][(i >> 2u) & 3u];
    return (word >> (8u * (i & 3u))) & 255u;
}

// A clean frame only moves the usage stamp. Keep the same age test as
// an edited frame so an older entry cannot overwrite a concurrent claim.
uvec2 lcUpdated(uint slot, uvec2 v, uint y) {
    if (y != v.y) {
        if (lcAge(v.y, slot) >= LC_HOT) atomicCompSwap(LC_Y(slot), v.y, y);
        else LC_Y(slot) = y;
    }
    v.y = y;
    return v;
}

uvec2 lcTouch(uint slot, vec3 point, float width, bool farTree, bool scatter) {
    if ((pc.localLights.w & 0xFFFFFF00u) == 0u && pc.phase.w == 0.
            && pc.lampMotion[0].w == 0. && pc.nearRoot.w == 0) {
        uvec2 seen = lcValue(slot);
        return lcUpdated(slot, seen, (seen.y & 0xFF0000FFu) | (lcStamp(slot) << 8));
    }
    uvec2 v = lcValue(slot);
    uint stamp = lcStamp(slot);
    uint y = (v.y & 0xFF0000FFu) | (stamp << 8);
    if (lcBeforeDark(v.y, slot)) {
        // Retire only direct light. Preserve the separate indirect
        // estimate and let the swept bounds refresh any changed bounce.
        uint incoming = LC_LOCAL(slot);
        uint indirect = lcSplit() ? lcStoredIndirect(slot, lcEmission[slot]) : 0u;
        if (incoming != indirect) {
            atomicCompSwap(LC_LOCAL(slot), incoming, indirect);
            if (pc.localLights.x != 0u) y |= LC_LAMP;
        }
    }
    // If the previous visit could predate this sun, include the texel
    // in the refinement lottery. The comparison includes the whole
    // eight-frame tick containing the last change. The flag persists
    // even if this frame has no room in its queue for that texel.
    if (pc.phase.w > 0. && (v.y & 255u) != 0u && lcAge(v.y, slot) + 1u >= uint(pc.phase.w)) {
        y = (y & 0x81FFFFFFu) | LC_RELIGHT;
    }
    uint ambient = (pc.localLights.w >> 8u) & 255u;
    if (scatter && ambient != 0u && (v.y & 255u) != 0u && lcAge(v.y, slot) + 1u >= ambient)
        y = lcRefreshBounce(y);
    if (pc.lampMotion[0].w > 0. && (pc.localLights.x != 0u || lcSplit())
        && (v.y & (255u | LC_SEEDED)) != 0u) {
        uint age = lcAge(v.y, slot);
        if (age + 1u >= uint(pc.lampMotion[0].w)) {
            // A cached texel can be shared by several surface points.
            // Expand the box by its width and err on the side of
            // resampling, including a visit older than the swept bounds.
            float unitM = VOXEL_M * (farTree ? pc.misc3.z : 1.);
            vec3 at = (farTree ? point - pc.farAt.xyz : point) * unitM;
            float size = unitM * width;
            float pad = (scatter ? BOUNCE_M + size * 2.5 : size);
            bool dirty = true;
            if (size <= 1. && all(lessThan(abs(at.xz), vec2(1.e6)))) {
                uvec2 xy = (uvec2(ivec2(floor(at.xz / VOXEL_M))) + uvec2(pc.corner[0].xz)) >> 7u;
                uint bits = pc.lampSectors[(xy.y >> 2u) & 7u][xy.y & 3u];
                dirty = (bits & (1u << (xy.x & 31u))) != 0u;
            }
            if (age >= uint(pc.lampMotion[1].w) ||
                (dirty && all(greaterThanEqual(at, pc.lampMotion[0].xyz - pad)) &&
                 all(lessThanEqual(at, pc.lampMotion[1].xyz + pad)))) {
                y |= LC_LAMP;
                // A direct light is replaced in a single visit. On a
                // finished surface keep the sampler active for a cycle
                // to update the short-range indirect term as well.
                if (scatter) y = lcRefreshBounce(y);
            }
        }
    }
    // Edits used to discard the entire cache when any material could
    // emit, even if all radiance paths at this point missed the edit.
    // Test only texels last seen early enough. Keep a prior estimate
    // until a ray actually wins queue space, including on sparse frames.
    if (pc.nearRoot.w != 0 && (v.y & 255u) != 0u) {
        uint since = uint(pc.nearRoot.w);
        uint visited = lcAge(v.y, slot) + 1u;
        if (visited >= since) {
            since = lcBlockerAge(point, width, farTree);
            if (since != 0u && visited >= since)
                y = (stamp << 8) | LC_SEEDED | (y & LC_LAMP);
        }
    }
    return lcUpdated(slot, v, y);
}

// Spread a small change of sun direction over several frames. lcTouch
// keeps the pending sample count until light.comp actually updates it.
// Cold surfaces and regular verification keep their normal request rate.
bool lcRefreshDue(uint state, uint slot) {
    if (state < LC_RELIGHT) return false;
    if ((state & (LC_LAMP | LC_BOUNCE_ONLY)) != 0u || (pc.localLights.w & 8u) != 0u) return true;
    // Thirteen is coprime to every checkerboard and jitter cycle. Even
    // a face visible in only one phase will be eligible once in 13 visits.
    return pcgHash(slot) % 13u == uint(pc.light.x) % 13u;
}

// An edit can invalidate many sectors at once, most of which still
// have a good estimate. Share each slot's turn across all passes, with
// an odd period so checkerboard and jitter phases all get a chance.
// Keep new surfaces and lamp updates on their ordinary request path.
bool lcEditDue(uint state, uint slot, vec3 point, float width, bool farTree) {
    if (pc.nearRoot.w == 0 || pc.nearRoot.w > 96 ||
        (state & (LC_SEEDED | LC_LAMP | LC_SUN_COUNT)) != LC_SEEDED) return true;
    uint h = pcgHash(slot);
    if (h % 7u == uint(pc.light.x) % 7u) return true;
    uint since = lcBlockerAge(point, width, farTree);
    // Restore normal odds to sparse receivers gradually before the
    // last visible age tick. Do not release a whole sector at once.
    if (since == 0u || since > 32u + (h >> 26u)) return true;
    if ((state & 255u) < 3u && pc.hotLo[0].w > .5) {
        // First samples at the edit, its contacts, and the shadow it
        // casts have priority over the rest of the marked sector.
        vec3 at = farTree ? (point - pc.farAt.xyz) * pc.misc3.z : point;
        if (throughChange(at, pc.sun.xyz, 1.e29)) return true;
        float pad = 1. / VOXEL_M + width * (farTree ? pc.misc3.z : 1.);
        for (int i = 0; i < 4; ++i) {
            if (pc.hotLo[i].w < .5) break;
            if (all(greaterThanEqual(at, pc.hotLo[i].xyz - pad)) &&
                all(lessThanEqual(at, pc.hotHi[i].xyz + pad))) return true;
        }
    }
    return false;
}

// How many samples a coarse texel - a pixel-sized cell of what is far
// off - is given before it is left alone (a near one, a voxel's face,
// gets pc.light.z of them).
//
// While the camera travels, an eighth as many, three at the least: far
// texels come into view all the time then, and are gone again. But three
// samples of a sky half hidden by trees say 0, 1/3, 2/3 or 1, and that is
// what a far forest's light was made of: at rest, 5.9% of the image's
// pixels more than 8/255 from what many samples give them - noise in the
// far trees, new noise at every change of detail. So once the camera
// stands or walks (less than half a voxel a frame: 9 m/s at 300 frames
// a second), far texels go on to as many samples as near ones: 0.25% of
// pixels off, a second or so after stopping, and nothing more to pay
// once they have them. (Twelve for every far texel all the time: 1.3%
// off, and 0.08 ms more of the lighting pass in flight, which a smaller
// budget of samples a frame does not take back. And the three spread
// evenly - the k-th sample to the k-th point of a low-discrepancy
// sequence, turned per texel - instead of at random: no better, 5.97%
// against 5.89%; and with 24, worse, 0.55% against 0.25%.)
float lcCoarseWant() {
    return pc.tops.z < 0.5 ? pc.light.z : max(pc.light.z * 0.125, 3.0);
}

// One queued lighting sample (48 bytes).
// Low three bits identify the geometric receiver for shadow rays.
// Bit 3 selects the hard geometric face. A plane, even an inclined
// one, already carries its full shading normal in LightReq.nrmC.
// Bit 4 keeps smooth risers in the same hemisphere as their treads.
uint lcReceiver(uint face, bool hard, bool planar, bool finished) {
    return (finished && !hard ? 16u : 0u) | (hard && !planar ? 8u : 0u) | (face + 1u);
}

struct LightReq {
    vec4 posS;  // xyz = surface point (voxels, tree space), w = texel size
    vec4 nrmC;  // xyz = normal to leave the surface along, w = hit cell size
    uint slot;
    // Bit 0 selects the far tree. Bits 1..3 are mutually exclusive
    // near samples, respectively cube face, foliage centre, wall plane.
    // Bit 4 requests diffuse reflection on an opaque finish.
    uint flags;
    uint seed;
    uint pad;
};
layout(std430, binding = 13) buffer LightReqs {
    uint reqCount;     // requests queued this frame (may exceed capacity)
    uint reqRefine;    // of those, refinement samples (drives the odds below)
    uint reqScaleBits; // float: odds multiplier for refinement requests, 0 = unset
    uint reqLastTotal; // last frame's reqCount
    uint reqClaims[1u << (LC_SLOTS_LOG2 - 5u)];
    LightReq reqs[];
};

// Close walls and pavers frequently cover many traced pixels. Multiple
// request writers for a single cache texel would race to replace the
// same running average with one sample each. Reserve just one entry
// before launching the more expensive diffuse path. Count the original
// refinement attempts to leave the lottery unchanged.
uint lcEnqueue(uint slot, bool blank) {
    if (!blank) atomicAdd(reqRefine, 1u);
    if ((pc.localLights.z & 2u) != 0u) {
        uint mask = 1u << (slot & 31u);
        if ((atomicOr(reqClaims[slot >> 5u], mask) & mask) != 0u) return LC_NONE;
    }
    return atomicAdd(reqCount, 1u);
}

// Odds multiplier that keeps refinement demand near the per-frame budget.
float lcRefineScale() {
    return reqScaleBits == 0u ? 1.0 : uintBitsToFloat(reqScaleBits);
}

// Projected coverage estimates a whole face. A moving edge can expose
// just one pixel of it. Let the invocation that claimed the texel ask
// for its first sample now, before the shade pass puts provisional sun
// and sky in the colour history. Keep the usual odds for other rays,
// retries and refinements, and keep sharing an overloaded queue.
float lcRequestChance(float cover, bool blank, bool claimed) {
    if (!blank) return min(1.0, 3.0 / cover) * lcRefineScale();
    float p = claimed ? 1.0 : min(1.0, 6.0 / cover);
    if (reqLastTotal > uint(pc.light.y)) p *= pc.light.y / float(reqLastTotal);
    return p;
}
