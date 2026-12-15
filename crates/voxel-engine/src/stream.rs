//! Streaming LOD: keeps every tree's refinement centred on the camera.
//!
//! A tree built for one anchor is right only near it: its cells are sized
//! to be at most a pixel wide *from there*. The streamer runs beside the
//! renderer and keeps that true as the camera moves. Each pass it
//!
//! 1. **plans** - walks the parts of the tree near an LOD boundary (the
//!    shells where the build rule flips; everything else is skipped
//!    outright) and collects blocks that are now too coarse (refine) or
//!    interior nodes that are now finer than a pixel (coarsen);
//! 2. **generates** the replacements in parallel from the content source,
//!    worst offenders first, a level at a time so coarse detail lands
//!    before fine;
//! 3. **applies** them to its copy of the node array and queues the byte
//!    writes that make the GPU copy match.
//!
//! The decision rule is the builder's own ([`lod_cut`]), so a streamed tree
//! converges to exactly what a fresh build at the camera would produce.
//!
//! GPU consistency needs no locks or deferred frees: writes are consumed
//! strictly in order, a patch writes its new blocks before the single node
//! that links them in, and a patch never reuses the blocks it is replacing.
//! The renderer copies queued writes at the top of a frame, so every frame
//! sees a complete tree.
//!
//! A tree is a *window* on a world that has no edge
//! (docs/design/scene-and-entities.md, "The world has no edge"): it has a
//! corner, a whole number of shift cells - a sixteenth of the root a side -
//! and the streamer can move it (`Worker::shift`). Everything in here goes
//! on thinking in the tree's own coordinates, the root's corner at zero;
//! the corner is added where a source is asked ([`Windowed`]) and taken off
//! where a caller says a place of the world (`Streamer::rebuild`,
//! `clearance_vox`, `submerged`).

mod materials;
pub use materials::SharedMaterials;

mod probe;
use probe::{uniform_cut, ProbeCut, SlotCache, Slots};

use crate::material::MaterialRegistry;
use crate::source::VoxelSource;
use crate::window::Windowed;
use crate::world::{
    aabb_dist, build_node, class_of, clearance, homog_res, interface_bit, meta_avg, meta_of, oct_decode, packed_class,
    oct_encode, sample_cut, subdivide, submerged, top_mean, BNode, BuildParams, GpuNode, PrefabTable,
    META_HOMOG, META_LEAF, META_SWAY, RES_EXACT,
};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Coarsen only once a node's cells are this much smaller than a pixel, so
/// a camera hovering at a boundary does not make blocks flip back and forth.
const COARSEN_HYSTERESIS: f64 = 0.88;
/// Tasks generated per pass. Small enough that a pass takes tens of
/// milliseconds and the next one sees the camera's new position.
const BATCH: usize = 3072;
/// Stop generating while this many bytes wait for the renderer.
const QUEUE_HIGH_WATER: usize = 48 << 20;

/// One tree inside the shared buffers.
pub struct TreeDesc {
    /// Node index of the root.
    pub root: u32,
    /// The root covers `4^depth` tree units per axis.
    pub depth: u32,
    /// What is in the tree: its content, asked in the content's own
    /// coordinates, in which the tree is a window with its corner at
    /// `corner`. (The streamer keeps it behind a [`Windowed`] at that
    /// corner, and at each corner it moves the tree to.)
    pub source: Arc<dyn VoxelSource + Send + Sync>,
    /// Where the tree's window stands as it is handed over: its corner
    /// in `source`'s coordinates (the tree's units), a whole number of
    /// shift cells. The tree's own place `p` is the content's
    /// `p + corner`. (Zero for a tree built where its content begins,
    /// as every tree was before windows moved.)
    pub corner: [i64; 3],
    /// Tree units per meter (16 for 6.25 cm voxels).
    pub units_per_m: f64,
    /// Tree coordinates of the world origin, as the tree is handed over
    /// - at `corner`. (A tree the streamer has moved has it less how far
    /// its corner has gone.)
    pub offset: [f64; 3],
    /// Shared subtrees this tree links to (see `PrefabTable`).
    pub prefabs: Option<Arc<PrefabTable>>,
}

impl TreeDesc {
    /// The tree's content as the tree itself asks it: in the tree's own
    /// coordinates, through the window it is handed over as (`corner`).
    /// What a fresh build of the same tree is to be made from.
    pub fn window(&self) -> Arc<dyn VoxelSource + Send + Sync> {
        if self.corner == [0; 3] { self.source.clone() } else { Arc::new(Windowed::new(self.source.clone(), self.corner)) }
    }

    fn anchor(&self, cam_m: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|a| cam_m[a] * self.units_per_m + self.offset[a])
    }
    fn size(&self) -> i64 {
        4i64.pow(self.depth)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Nodes,
    Mats,
    Normals,
}

/// A batch of GPU writes ready to record: one blob for the staging buffer
/// and, per target (nodes, materials, normals), copy regions that do not
/// overlap one another - so a frame records it with one copy command per
/// target and no bookkeeping. Packets must be applied in order.
#[derive(Default)]
pub struct Packet {
    pub blob: Vec<u8>,
    /// (offset in `blob`, destination byte offset, length)
    pub regions: [Vec<(u32, u64, u32)>; 3],
    /// Some: this packet is a shift, all of it and nothing else
    /// (`Streamer::shift`) - the top of one tree written again for a
    /// window that has moved. With it, the corner of every tree as it
    /// is once the packet has been applied, each in its own tree's
    /// units, in the order of `StreamInit::trees`. Whoever applies the
    /// packet takes the corners with it: a tree drawn from these bytes
    /// with the corner it had before is the world a shift cell out of
    /// place.
    pub corners: Option<Vec<[i64; 3]>>,
    /// Some: the streamer has built something that stands higher than
    /// anything it had built before - among this packet's bytes, or
    /// those of the packets that follow it from the same pass. Each
    /// tree's highest such, as a height of the world in the tree's own
    /// units (its corner's with it), in the order of `StreamInit::trees`
    /// (`i64::MIN`: nothing yet). Whoever draws the trees cuts its rays
    /// off above their content, and has to know when that is higher than
    /// it was (`TraceRenderer::take_window`).
    pub tops: Option<Vec<i64>>,
    /// How near the camera the nearest thing is that this packet's pass
    /// changed in the detailed tree (that tree's units, from where the
    /// camera was when the pass was taken in) - or 0, for a pass that
    /// changed anything of another tree, and for whatever is not known
    /// to be far. What draws the trees looks into the detailed one only
    /// as far as the far one takes over, and a change beyond that is no
    /// change to its picture: it need not take a frame at rest for one
    /// in which the world was edited (`TraceRenderer::take_window`).
    pub nearest: f32,
    /// Detailed-world content rebuilt in this pass, inclusive absolute
    /// voxels. A rebuild can be queued many frames before the GPU sees it.
    pub rebuilt: Option<crate::place::VoxelBox>,
    /// Finer geometry arriving close to the eye, for colour history.
    pub refined: Option<crate::place::VoxelBox>,
    /// An open ball containing none of this pass's refinements. Centre
    /// in world metres, radius in detailed voxels. A large union of
    /// distant changes can otherwise cover everything in the foreground.
    pub refinement_clearance: Option<([f64; 3], f32)>,
    /// New occupancy in formerly empty near cells, in absolute voxels.
    /// Only these additions can invalidate a previous ray's empty span.
    pub added_cells: Arc<[crate::place::VoxelBox]>,
}

/// Ordinary packet budget before resolving overlaps. A single write
/// larger than this and a window shift must each stay in one piece.
const PACKET_BYTES: usize = 512 << 10;

/// Packs the streamer's writes into packets. Later writes do overwrite
/// earlier ones (a block, then one node of it; a freed block's address
/// reused): inside one packet the later bytes simply replace the earlier
/// ones, so the order of a packet's regions never matters.
#[derive(Default)]
struct Packer {
    done: Vec<Packet>,
    /// A shift publishes new root pointers and corners in one packet.
    whole: bool,
}

impl Packer {
    /// Each new silhouette travels with the node write making it
    /// reachable. The links are supplied in write order.
    fn batch(&mut self, writes: &[Write], additions: Vec<(usize, crate::place::VoxelBox)>) {
        debug_assert!(additions.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        debug_assert!(additions.iter().all(|&(i, _)| writes[i].target == Target::Nodes && !writes[i].data.is_empty()));
        // Split in write order, before sorting any destinations. A child
        // block and its materials must arrive no later than the node
        // linking them into the live tree.
        let mut ids: [Vec<(u64, usize)>; 3] = Default::default();
        let mut next = 0;
        let mut links = additions.into_iter().peekable();
        while next < writes.len() {
            let mut bytes = 0;
            while next < writes.len() {
                let w = &writes[next];
                if !self.whole && bytes != 0 && bytes + w.data.len() > PACKET_BYTES {
                    break;
                }
                if !w.data.is_empty() {
                    let t = match w.target {
                        Target::Nodes => 0,
                        Target::Mats => 1,
                        Target::Normals => 2,
                    };
                    ids[t].push((w.offset, next));
                    bytes += w.data.len();
                }
                next += 1;
            }
            if bytes == 0 {
                break;
            }
            // The packed blob cannot exceed the sum of the raw writes.
            // Staging offsets and lengths are u32, destinations are u64.
            assert!(u32::try_from(bytes).is_ok(), "packet exceeds 32-bit staging offsets");
            let mut added = Vec::new();
            while let Some((_, area)) = links.next_if(|(at, _)| *at < next) {
                added.push(area);
            }
            let mut packet = Packet {
                blob: Vec::with_capacity(bytes),
                added_cells: added.into(),
                ..Default::default()
            };
            for (spans, regions) in ids.iter_mut().zip(&mut packet.regions) {
                Self::pack_target(spans, writes, &mut packet.blob, regions);
                spans.clear();
            }
            self.done.push(packet);
        }
    }

    /// Sort offsets once. Disjoint writes take one copy into staging.
    /// Replay each group of intersecting intervals in the original
    /// order, including writes starting at exactly the same byte.
    fn pack_target(
        spans: &mut [(u64, usize)],
        writes: &[Write],
        blob: &mut Vec<u8>,
        regions: &mut Vec<(u32, u64, u32)>,
    ) {
        spans.sort_unstable_by_key(|&(offset, _)| offset);
        let mut at = 0;
        while at < spans.len() {
            let (lo, first) = spans[at];
            let mut hi = lo + writes[first].data.len() as u64;
            let mut stop = at + 1;
            // Only an overlapping group needs replay. Adjacent
            // writes can be appended directly in address order.
            while stop < spans.len() && spans[stop].0 < hi {
                let (off, index) = spans[stop];
                hi = hi.max(off + writes[index].data.len() as u64);
                stop += 1;
            }
            let dst = blob.len();
            let len = (hi - lo) as usize;
            if at + 1 == stop {
                blob.extend_from_slice(&writes[first].data);
            } else {
                blob.resize(dst + len, 0);
                let group = &mut spans[at..stop];
                group.sort_unstable_by_key(|&(_, index)| index);
                for &(offset, index) in group.iter() {
                    let payload = &writes[index].data;
                    let start = dst + (offset - lo) as usize;
                    blob[start..start + payload.len()].copy_from_slice(payload);
                }
            }
            at = stop;
            if let Some((_, last_dst, last_len)) = regions.last_mut() {
                if *last_dst + u64::from(*last_len) == lo {
                    *last_len += len as u32;
                    continue;
                }
            }
            regions.push((dst as u32, lo, len as u32));
        }
    }
}

/// Bytes to copy into one of the world's GPU buffers.
pub struct Write {
    pub target: Target,
    pub offset: u64,
    pub data: Vec<u8>,
}

/// A set of page numbers that can say which of its members is nearest a
/// given page: a bit a page, and a bit for each word of those that has
/// any.
#[derive(Clone, Default)]
struct PageSet {
    bits: Vec<u64>,
    words: Vec<u64>,
}

impl PageSet {
    fn new(pages: usize) -> Self {
        let n = pages.div_ceil(64);
        Self { bits: vec![0; n], words: vec![0; n.div_ceil(64)] }
    }

    fn insert(&mut self, i: u32) {
        let w = i as usize / 64;
        self.bits[w] |= 1u64 << (i % 64);
        self.words[w / 64] |= 1u64 << (w % 64);
    }

    fn remove(&mut self, i: u32) {
        let w = i as usize / 64;
        self.bits[w] &= !(1u64 << (i % 64));
        if self.bits[w] == 0 {
            self.words[w / 64] &= !(1u64 << (w % 64));
        }
    }

    /// The first member at or after bit `from` of level `level`.
    fn up(level: &[u64], from: usize) -> Option<usize> {
        let mut w = from / 64;
        let mut word = *level.get(w)? & (u64::MAX << (from % 64));
        loop {
            if word != 0 {
                return Some(w * 64 + word.trailing_zeros() as usize);
            }
            w += 1;
            word = *level.get(w)?;
        }
    }

    /// The last member before bit `before` of level `level`.
    fn down(level: &[u64], before: usize) -> Option<usize> {
        if before == 0 {
            return None;
        }
        let last = before - 1;
        let mut w = last / 64;
        let mut word = level[w.min(level.len() - 1)];
        if w >= level.len() {
            w = level.len() - 1;
        } else {
            word &= u64::MAX >> (63 - last % 64);
        }
        loop {
            if word != 0 {
                return Some(w * 64 + 63 - word.leading_zeros() as usize);
            }
            if w == 0 {
                return None;
            }
            w -= 1;
            word = level[w];
        }
    }

    /// The member nearest page `p`.
    fn nearest(&self, p: u32) -> Option<u32> {
        let p = p as usize;
        let w = p / 64;
        // in p's own word, else in the nearest word that has any
        let up = match Self::up(&self.bits[w..=w], p % 64) {
            Some(b) => Some(w * 64 + b),
            None => Self::up(&self.words, w + 1)
                .map(|x| x * 64 + self.bits[x].trailing_zeros() as usize),
        };
        let down = match Self::down(&self.bits[w..=w], p % 64) {
            Some(b) => Some(w * 64 + b),
            None => Self::down(&self.words, w)
                .map(|x| x * 64 + 63 - self.bits[x].leading_zeros() as usize),
        };
        match (up, down) {
            (Some(u), Some(d)) => Some(if u - p <= p - d { u } else { d } as u32),
            (u, d) => u.or(d).map(|x| x as u32),
        }
    }
}

/// Space for the tree's nodes, in blocks of 1..=64: a bitmap, in pages.
///
/// A block is put as near its `hint` as there is room - the address of
/// the node it will hang from. Rays walk parent to child and neighbour to
/// neighbour, and what that costs them is how far apart in memory those
/// are. Lists of freed blocks by size, the last freed taken first (as
/// the nodes were kept at first), scatter every
/// refinement over the whole buffer: after a flight of 1700 m the same
/// view from the same place took 2.59 ms to trace where a tree laid out
/// afresh takes 1.50.
///
/// Here what is freed is free for any size again and joins what is free
/// beside it, so that where detail has been given up there is room for
/// the detail that comes next, all of it together. (Keeping freed blocks
/// by size and page instead, and taking the nearest of the size wanted,
/// spreads a parent's children over as many pages as they have sizes:
/// 1.91 ms. Preferring unused room to those holes: 1.54 ms, and out of
/// room within the flight, 380,000 refinements turned away.)
struct NodeAlloc {
    /// One bit a unit, set when in use.
    bits: Vec<u64>,
    /// For each page, the longest run of free units in it.
    run: Vec<u16>,
    /// The pages whose longest run is 2^k units or more but under
    /// 2^(k+1). The last class also contains all larger runs.
    by_run: [PageSet; RUN_CLASSES],
    /// log2 of a page's units.
    shift: u32,
    /// The end of the highest block ever given out.
    top: u32,
    /// Units in use now: what the tree was built with and what has been
    /// given out since, less what has come back.
    used: usize,
    cap: usize,
    reserve: usize,
}

impl NodeAlloc {
    fn new(used: u32, cap: u32, shift: u32) -> Self {
        let pages = (cap as usize + (1usize << shift) - 1) >> shift;
        let mut a = Self {
            bits: vec![0u64; (pages << shift) / 64],
            run: vec![0; pages],
            by_run: std::array::from_fn(|_| PageSet::new(pages)),
            shift,
            top: used,
            used: used as usize,
            cap: cap as usize,
            // Let coarsening and edits construct replacements before
            // releasing the old nodes. Less than one per cent of the
            // pool, and never more than an eighth of the startup slack.
            reserve: (cap as usize / 128).min(cap.saturating_sub(used) as usize / 8),
        };
        // what the tree was built with, and what lies beyond the buffer
        a.set(0, used as usize, true);
        a.set(cap as usize, (pages << shift) - cap as usize, true);
        for page in 0..pages {
            a.rescan(page);
        }
        a
    }

    fn low(&self, margin: usize) -> bool {
        // Even if startup left almost no slack, protect one complete
        // child block (64 nodes, or 64 material units). Trying to split
        // with a handful of slots left repeatedly fails at the same cut.
        self.cap.saturating_sub(self.used) <= (self.reserve * margin).max(64)
    }

    fn set(&mut self, from: usize, n: usize, used: bool) {
        let (mut i, end) = (from, from + n);
        while i < end {
            let (w, b) = (i / 64, i % 64);
            let len = (64 - b).min(end - i);
            let mask = if len == 64 { u64::MAX } else { ((1u64 << len) - 1) << b };
            if used {
                self.bits[w] |= mask;
            } else {
                self.bits[w] &= !mask;
            }
            i += len;
        }
    }

    fn class(run: u16) -> Option<usize> {
        (run > 0).then(|| (15 - run.leading_zeros() as usize).min(RUN_CLASSES - 1))
    }

    /// The shortest run of at least `n` free units in `page` (where it
    /// starts and how long it is; n = 0: none is looked for), and the
    /// two longest free runs in the page.
    fn scan(&self, page: usize, n: usize) -> (Option<(usize, usize)>, usize, usize) {
        let words = 1usize << (self.shift - 6);
        let base = page * words;
        let (mut found, mut run) = (None::<(usize, usize)>, 0usize);
        let (mut longest, mut second) = (0usize, 0usize);
        // a run has ended at `end` (exclusive, in units from the buffer's start)
        let mut ended = |run: usize, end: usize, found: &mut Option<(usize, usize)>| {
            if n > 0 && run >= n && found.is_none_or(|(_, len)| run < len) {
                *found = Some((end - run, run));
            }
            if run > longest {
                second = longest;
                longest = run;
            } else if run > second {
                second = run;
            }
        };
        for w in 0..words {
            let mut free = !self.bits[base + w];
            if free == u64::MAX {
                run += 64;
            } else {
                let mut at = 0usize;
                while at < 64 {
                    if free & 1 == 1 {
                        let len = (free.trailing_ones() as usize).min(64 - at);
                        run += len;
                        at += len;
                        free = if len == 64 { 0 } else { free >> len };
                    } else {
                        ended(run, base * 64 + w * 64 + at, &mut found);
                        run = 0;
                        let len = (free.trailing_zeros() as usize).min(64 - at);
                        at += len;
                        free = if len == 64 { 0 } else { free >> len };
                    }
                }
            }
        }
        ended(run, (base + words) * 64, &mut found);
        (found, longest, second)
    }

    /// Free units directly before unit `at`, as far as its page's start.
    fn free_before(&self, at: usize) -> usize {
        let start = (at >> self.shift) << self.shift;
        let (mut i, mut n) = (at, 0);
        while i > start {
            let (w, b) = ((i - 1) / 64, (i - 1) % 64);
            // (unit i - 1 at the top bit)
            let run = ((!self.bits[w] << (63 - b)).leading_ones() as usize).min(b + 1);
            n += run;
            i -= run;
            if run < b + 1 {
                break;
            }
        }
        n
    }

    /// Free units from unit `at` on, as far as `end`.
    fn free_from(&self, at: usize, end: usize) -> usize {
        let (mut i, mut n) = (at, 0);
        while i < end {
            let b = i % 64;
            let run = ((!self.bits[i / 64] >> b).trailing_ones() as usize).min(64 - b);
            n += run;
            i += run;
            if run < 64 - b {
                break;
            }
        }
        n
    }

    /// Bring a page's record up to date with its bits.
    fn rescan(&mut self, page: usize) {
        let run = self.scan(page, 0).1;
        self.note(page, run);
    }

    /// Record that the longest free run of `page` is `run`.
    fn note(&mut self, page: usize, run: usize) {
        let run = run.min(u16::MAX as usize) as u16;
        let (was, is) = (Self::class(self.run[page]), Self::class(run));
        if was != is {
            if let Some(c) = was {
                self.by_run[c].remove(page as u32);
            }
            if let Some(c) = is {
                self.by_run[c].insert(page as u32);
            }
        }
        self.run[page] = run;
    }

    fn take(&mut self, page: usize, n: usize) -> Option<u32> {
        if (self.run[page] as usize) < n {
            return None;
        }
        let (found, longest, second) = self.scan(page, n);
        let (at, len) = found?;
        self.set(at, n, true);
        // (what is left of the page's runs: the one taken from is shorter)
        self.note(page, if len == longest { second.max(len - n) } else { longest });
        self.top = self.top.max((at + n) as u32);
        self.used += n;
        Some(at as u32)
    }

    fn alloc(&mut self, n: usize, hint: u32) -> Option<u32> {
        debug_assert!((1..=MAX_UNITS).contains(&n));
        // A small material buffer can have no complete units. Also
        // avoid searching every page on each miss in a full pool.
        if n > self.cap.saturating_sub(self.used) {
            return None;
        }
        let last = self.run.len() - 1;
        let p = ((hint >> self.shift) as usize).min(last);
        for page in [p, p.saturating_sub(1), (p + 1).min(last)] {
            if let Some(at) = self.take(page, n) {
                return Some(at);
            }
        }
        // else the nearest page with room: of the classes whose pages are
        // sure to hold n units, or of the one below them, if its run does
        let sure = (usize::BITS - (n - 1).leading_zeros()) as usize; // ceil(log2 n)
        let mut best: Option<usize> = None;
        let mut nearer = |page: usize| {
            if best.is_none_or(|b| page.abs_diff(p) < b.abs_diff(p)) {
                best = Some(page);
            }
        };
        for set in &self.by_run[sure..] {
            if let Some(page) = set.nearest(p as u32) {
                nearer(page as usize);
            }
        }
        let below = if (1usize << sure) > n { sure - 1 } else { sure };
        if let Some(page) = self.by_run[below].nearest(p as u32) {
            if self.run[page as usize] as usize >= n {
                nearer(page as usize);
            }
        }
        if best.is_none() {
            // (nothing a class vouches for: any page that will do)
            best = self.run.iter().position(|&r| r as usize >= n);
        }
        self.take(best?, n)
    }

    fn free(&mut self, off: u32, n: usize) {
        if n == 0 {
            return;
        }
        self.set(off as usize, n, false);
        self.used = self.used.saturating_sub(n);
        let (mut at, end) = (off as usize, off as usize + n);
        while at < end {
            // (a block of the tree as it was built may lie across pages)
            let page = at >> self.shift;
            let page_end = (page + 1) << self.shift;
            let stop = end.min(page_end);
            // what was freed joins what is free on either side of it
            let joined = self.free_before(at) + (stop - at) + self.free_from(stop, page_end);
            if joined > self.run[page] as usize {
                self.note(page, joined);
            }
            at = stop;
        }
    }
}

/// Bytes in a unit of the material buffer's space.
const MAT_UNIT: usize = 64;

// Each of the 64 raw leaves in a child block can have a full set
// of 64 material bytes and its own 64-bit wind mask. Include an
// upper run class so requests beyond 64 units do not mistake a
// nearby 64-unit hole for a sufficiently large free run.
const MAX_MAT_BYTES: usize = 64 * (64 + std::mem::size_of::<u64>());
const MAX_UNITS: usize = MAX_MAT_BYTES.div_ceil(MAT_UNIT);
const RUN_CLASSES: usize = MAX_UNITS.next_power_of_two().ilog2() as usize + 1;

/// Space for leaves' materials, in runs of up to MAX_MAT_BYTES bytes:
/// the leaves of one block get one run, in the order they hang in
/// it, as near as there is room to where their parent's materials were.
///
/// A ray that hits reads one byte here, and the rays beside it read the
/// leaves beside its own. Lists of freed blocks by size, the last freed
/// taken first (as this was kept at first), put every leaf of a block
/// wherever a leaf of its size was last given up: with the nodes already
/// kept together, after a flight of 1700 m the same view took 1.47 ms to
/// trace where a tree laid out afresh takes 1.30.
///
/// Space is kept in units of 64 bytes, in a `NodeAlloc`, with a count of
/// the bytes in use in each: a leaf's bytes are given back one leaf at a
/// time, and a unit is free again when none of its bytes is in use. So a
/// run costs one search however many leaves share it (a search a leaf, as
/// the nodes have it, cost the streamer four times its apply time: there
/// are nine leaves to a block of nodes), and giving a leaf back costs a
/// subtraction.
struct MatAlloc {
    units: NodeAlloc,
    /// Bytes in use in each unit.
    live: Vec<u8>,
    /// Bytes in use in all: leaves' materials, to the byte.
    bytes: usize,
    /// A final short unit is available only for runs that actually fit.
    tail: usize,
    tail_touched: bool,
}

impl MatAlloc {
    fn new(used: u32, cap: u32) -> Self {
        assert!(used <= cap, "built materials exceed the streaming buffer");
        // The initial tree is byte-packed and can extend past the last
        // complete unit. Account for its leaves in live[], while keeping
        // the short unit outside the allocator of full 64-byte runs.
        let n_units = cap as usize / MAT_UNIT;
        let used = used as usize;
        let mut live = vec![0u8; (cap as usize).div_ceil(MAT_UNIT)];
        // (the tree as it was built: every byte below `used` is some leaf's)
        live[..used / MAT_UNIT].fill(MAT_UNIT as u8);
        if used % MAT_UNIT != 0 {
            live[used / MAT_UNIT] = (used % MAT_UNIT) as u8;
        }
        Self {
            // (pages of 1024 units: 64 kB)
            units: NodeAlloc::new(used.div_ceil(MAT_UNIT).min(n_units) as u32, n_units as u32, 10),
            live,
            bytes: used,
            tail: cap as usize % MAT_UNIT,
            tail_touched: used > n_units * MAT_UNIT,
        }
    }

    /// The end of the highest run ever given out, in bytes.
    fn top(&self) -> usize {
        if self.tail_touched {
            self.units.cap * MAT_UNIT + self.tail
        } else {
            self.units.top as usize * MAT_UNIT
        }
    }

    fn occupied(&self) -> usize {
        let short = self.tail != 0 && self.live[self.units.cap] != 0;
        self.units.used * MAT_UNIT + if short { self.tail } else { 0 }
    }

    /// `n` bytes (1..=MAX_MAT_BYTES) near byte `hint`.
    fn alloc(&mut self, n: usize, hint: u32) -> Option<u32> {
        debug_assert!((1..=MAX_MAT_BYTES).contains(&n));
        let k = n.div_ceil(MAT_UNIT);
        let at = match self.units.alloc(k, hint / MAT_UNIT as u32) {
            Some(at) => at as usize,
            None if n <= self.tail && self.live[self.units.cap] == 0 => {
                self.tail_touched = true;
                self.units.cap
            }
            None => return None,
        };
        self.live[at..at + k].fill(MAT_UNIT as u8);
        self.live[at + k - 1] = (n - (k - 1) * MAT_UNIT) as u8;
        self.bytes += n;
        Some((at * MAT_UNIT) as u32)
    }

    /// Give back `n` bytes at `off`: a leaf's, or a whole run's.
    fn free(&mut self, off: u32, n: usize) {
        self.bytes = self.bytes.saturating_sub(n);
        let (mut at, end) = (off as usize, off as usize + n);
        // units emptied, in a row: (the first, how many)
        let mut emptied = (0usize, 0usize);
        while at < end {
            let u = at / MAT_UNIT;
            let stop = end.min((u + 1) * MAT_UNIT);
            debug_assert!(self.live[u] as usize >= stop - at);
            self.live[u] = self.live[u].saturating_sub((stop - at) as u8);
            if self.live[u] == 0 && u < self.units.cap {
                if emptied.1 > 0 && emptied.0 + emptied.1 == u {
                    emptied.1 += 1;
                } else {
                    if emptied.1 > 0 {
                        self.units.free(emptied.0 as u32, emptied.1);
                    }
                    emptied = (u, 1);
                }
            }
            at = stop;
        }
        if emptied.1 > 0 {
            self.units.free(emptied.0 as u32, emptied.1);
        }
    }
}

/// The camera's velocity, as the worker is to use it.
#[derive(Default)]
struct Motion {
    /// Where the camera last moved to, and when.
    last: Option<([f64; 3], std::time::Instant)>,
    /// Smoothed velocity (m/s).
    vel: [f64; 3],
    /// The velocity the worker last heard of (it is told of changes, not
    /// of every wobble).
    reported: [f64; 3],
    /// When the camera was last said at all, moved or not.
    heard: Option<std::time::Instant>,
}

/// A camera that has not been said for this long is taken to be standing
/// where it was last said: nothing is prepared for where its last
/// velocity would have carried it.
///
/// (The streamer learned that a camera had stopped only by being told the
/// same place twice. A viewer says the camera every frame; a caller that
/// said it twice in half a second and then no more - a test, a game that
/// has paused - was prepared for, tens of metres ahead, for good, and the
/// tree that settled was that camera's. Sixty frames a second is a
/// sixtieth between reports, and a frame that takes a quarter of a second
/// has other troubles.)
const HEARD_WITHIN: std::time::Duration = std::time::Duration::from_millis(250);

impl Motion {
    /// The velocity to go by now.
    fn felt(&self) -> [f64; 3] {
        if self.heard.is_some_and(|t| t.elapsed() > HEARD_WITHIN) { [0.0; 3] } else { self.reported }
    }
}

/// Detail is prepared for where the camera will be this many seconds from
/// now, at its present velocity: about what it takes a block to get from
/// being planned to being on screen. A block the camera is flying towards
/// is then refined as it comes due, not that much later. (What is left
/// behind coarsens that much sooner - a few percent in size, at the
/// nearest LOD boundary, and behind the direction of travel.)
/// (With blocks ranked by how long they stay in view - PASSING_S - twice
/// as far ahead leaves 0.7% of a 180 m/s flight's picture behind for 1.0%
/// and changes nothing at 300 m/s; four times as far, 12% there for 7.5%.)
const LOOKAHEAD_S: f64 = 0.2;
/// ... but never for further ahead than this (metres).
const LOOKAHEAD_MAX_M: f64 = 64.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Key {
    tree: u8,
    origin: [i64; 3],
    size: i64,
}

impl Key {
    /// The node containing this non-root block, and its slot there.
    fn parent_slot(self) -> (Self, u64) {
        let size = self.size * 4;
        let origin = self.origin.map(|o| o & !(size - 1));
        let bit = 1u64 << slot_index(self.origin, self.size);
        (Self { tree: self.tree, origin, size }, bit)
    }

    fn child(self, bit: u32) -> Self {
        let size = self.size / 4;
        let origin = [0, 1, 2].map(|i| self.origin[i] + ((bit >> (2 * i)) & 3) as i64 * size);
        Self { tree: self.tree, origin, size }
    }
}

/// At each level two bits of each coordinate select the child. All
/// block sizes are powers of four and every parent is grid-aligned.
fn slot_index(origin: [i64; 3], size: i64) -> u32 {
    let [x, y, z] = origin.map(|o| (o >> size.trailing_zeros()) as u32 & 3);
    x | (y << 2) | (z << 4)
}

impl std::hash::Hash for Key {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        h.write_u64(self.origin[0] as u64 ^ ((self.tree as u64) << 56));
        h.write_u64(self.origin[1] as u64);
        h.write_u64(self.origin[2] as u64);
        h.write_u64(self.size as u64);
    }
}

/// Keys are looked up millions of times a second and nobody chooses them
/// to collide: a multiply and a rotate per word, mixed once at the end.
#[derive(Default, Clone, Copy)]
struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        h ^ (h >> 33)
    }
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            self.write_u64(u64::from_le_bytes(w));
        }
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

type KeyMap = HashMap<Key, Task, std::hash::BuildHasherDefault<KeyHasher>>;
/// Slots of nodes (the node's key; a bit a slot, x + 4y + 16z).
type SlotMap = HashMap<Key, u64, std::hash::BuildHasherDefault<KeyHasher>>;
/// Slots, each with the size of cell (tree units) it was last looked into
/// with.
type LookMap = HashMap<Key, i64, std::hash::BuildHasherDefault<KeyHasher>>;

/// Coarsening a million blocks behind the camera should not tie up
/// the planner inserting a million separate tasks. Siblings share a
/// single mask until chosen. Only the blocks in a batch need tasks.
#[derive(Default)]
struct Coarsening {
    slots: SlotMap,
    count: usize,
}

impl Coarsening {
    fn add(&mut self, parent: Key, bits: u64) {
        let waiting = self.slots.entry(parent).or_default();
        self.count += (bits & !*waiting).count_ones() as usize;
        *waiting |= bits;
    }

    fn remove(&mut self, key: Key) {
        let (parent, bit) = key.parent_slot();
        if let Some(waiting) = self.slots.get_mut(&parent) {
            if *waiting & bit != 0 {
                self.count -= 1;
                *waiting &= !bit;
                if *waiting == 0 {
                    self.slots.remove(&parent);
                }
            }
        }
    }

    fn forget(&mut self, tree: u8) {
        self.slots.retain(|key, bits| {
            if key.tree == tree {
                self.count -= bits.count_ones() as usize;
                return false;
            }
            true
        });
    }

    fn first(&self, n: usize) -> Vec<Task> {
        let mut tasks = Vec::with_capacity(n.min(self.count));
        for (&parent, &bits) in &self.slots {
            let mut mask = bits;
            while mask != 0 {
                if tasks.len() == n {
                    return tasks;
                }
                let key = parent.child(mask.trailing_zeros());
                mask &= mask - 1;
                tasks.push(Task { key, kind: Kind::Coarsen, prio: 0., levels: 0, cell: 0., kids: 0, probes: 0 });
            }
        }
        tasks
    }
}

/// A block the camera flies past counts for less the faster it turns
/// about the eye: its pixels over one plus the radians it turns in this
/// many seconds. When more wants building than can be built - 300 m/s
/// over a forest - the blocks that were built first were the ones most
/// wrong, which are the nearest, which are gone in a quarter of a
/// second; what lay ahead waited its turn until it, too, was near. So:
/// the share of the moving picture that differs from the same flight
/// with no lag (tools/measure/lod_lag_moving.sh) at 180 m/s, 5.9%
/// without this, 5.4% at 0.3 s, 1.6% at 1 s, 0.95% at 2 s, 1.1% at 4;
/// at 300 m/s, 32.8%, 24%, 7.4%, 7.2%, 7.3%. At 48 and 100 m/s it
/// changes nothing (0.10%, 0.05%).
const PASSING_S: f64 = 2.0;

/// How much sooner a block goes that rays have met too coarse, than one
/// as wrong that none has: it counts as this many times its pixels.
/// (tools/measure/lod_lag.sh, the share of the screen that differs from
/// the settled picture at the end of a low flight - at 104 m/s 0.54%
/// without, 0.002% with, which is what a flight at 49 m/s leaves; at
/// 185 m/s, where what is on screen alone is more than can be built,
/// 5.6% and 4.6%. Seen blocks before all
/// others whatever their size does no better on screen and leaves
/// blocks in view but hidden waiting at 21 px, for 7 px so: those are
/// what comes out from behind a ridge next.)
const SEEN_FIRST: f32 = 4.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Refine,
    /// The planner reports child masks. Selection expands only one
    /// batch at a time to the individual blocks that will be sampled.
    Coarsen,
    /// Build an empty slot at a finer level. Content sources promise that
    /// a region empty at a coarse resolution is empty at finer ones, but a
    /// surface that crosses a block boundary by a few centimetres slips
    /// through any affordable version of that promise. So when a refined
    /// block's new content touches a face whose neighbouring slot is empty,
    /// that neighbour is examined at the same level: surfaces are
    /// continuous, and whatever hides in an "empty" slot is reached through
    /// a face of something that is there.
    Probe,
    /// Refine children of the interior node `key`, those in `kids`, each
    /// as a `Refine` of its own would. Blocks come up for refining a
    /// parent's worth at a time - a camera at speed crosses a block's
    /// threshold and its siblings' within one plan - and every task costs
    /// the coordinator an entry to keep, rank and check against the tree:
    /// one for the lot instead of one each. They are built and applied one
    /// by one as before.
    RefineKids,
    /// Build the region again from its source by the full LOD rule,
    /// whatever the tree has there now - a block, a subtree, a link to a
    /// prefab, or nothing: its content has changed (`Streamer::rebuild`).
    /// Ahead of everything else.
    Rebuild,
}

#[derive(Clone, Copy, Debug)]
struct Task {
    key: Key,
    kind: Kind,
    /// Which children (bit = x + 4y + 16z) for `RefineKids` and
    /// grouped `Coarsen` plans. Zero on all individual tasks.
    kids: u64,
    /// Missing siblings to build at the full target resolution.
    probes: u64,
    /// How wrong the block is: sampled cell size over the pixel footprint.
    prio: f32,
    /// Levels to build below the node (refine).
    levels: u32,
    /// Refine: the cell size (tree units) the block is known at - with
    /// the block's distance, how wrong it is now.
    cell: f32,
}

impl Task {
    /// Work a fresh plan can rediscover at the current sampling angle.
    /// Continuity probes and repairs are owed independently of the cut.
    fn detail(&self) -> bool {
        matches!(self.kind, Kind::Refine | Kind::RefineKids)
            || (self.kind == Kind::Probe && self.cell > 0.)
    }

    fn blocks(&self) -> usize {
        ((self.kids | self.probes).count_ones() as usize).max(1)
    }

    /// Expand a grouped task directly into its final output slots.
    /// Visit four heights at each X/Z before moving to the next column.
    fn expand(self, out: &mut Vec<(Task, Option<BNode>)>) {
        if self.kind != Kind::RefineKids {
            out.push((self, None));
            return;
        }
        for i in 0..64u32 {
            let bit = (i & 48) | ((i & 3) << 2) | ((i >> 2) & 3);
            if (self.kids | self.probes) & (1 << bit) == 0 {
                continue;
            }
            let missing = self.probes & (1 << bit) != 0;
            let child = Task {
                key: self.key.child(bit),
                kind: if missing { Kind::Probe } else { Kind::Refine },
                levels: if missing { u32::MAX } else { self.levels },
                kids: 0,
                probes: 0,
                ..self
            };
            out.push((child, None));
        }
    }

    /// Neighbours can reuse one horizontal survey. Limit the run to
    /// sixteen aligned heights so a single tower cannot pin a worker.
    fn same_column(&self, other: &Self) -> bool {
        let (a, b) = (self.key, other.key);
        a.tree == b.tree && a.size == b.size && a.origin[0] == b.origin[0] && a.origin[2] == b.origin[2]
            && (((a.origin[1] ^ b.origin[1]) as u64) >> a.size.trailing_zeros()) < 16
    }

    /// Keep the children actually met by rays plus their face neighbours
    /// in this batch. A neighbouring probe may be the continuation of
    /// the same surface. The remaining siblings keep their place in
    /// the queue with the same cut and full set of probes.
    fn defer_siblings(&mut self, seen: u64) -> Option<Task> {
        let visible = self.kids & seen;
        if visible == 0 {
            return None;
        }
        let mut keep = visible;
        for (axis, faces) in crate::world::FACE_CELLS.chunks_exact(2).enumerate() {
            let shift = 1 << (2 * axis);
            keep |= ((visible & !faces[0]) >> shift) | ((visible & !faces[1]) << shift);
        }
        let later = Task { kids: self.kids & !keep, probes: self.probes & !keep, ..*self };
        self.kids &= keep;
        self.probes &= keep;
        (later.kids | later.probes != 0).then_some(later)
    }
}

/// Collect enough candidates for several passes. While an overdue
/// surface is visible the worker builds at most two base batches per
/// pass. A shortlist sized for the uncapped batch would trigger a walk
/// of the whole backlog just when the next correction matters most.
struct RefinementWindow {
    full: bool,
    keep: bool,
    limit: usize,
}

impl RefinementWindow {
    fn new(batch: usize, overdue: bool, pending: usize, listed: usize, fresh: usize, skipped: u32) -> Self {
        let horizon = if overdue { batch.min(2 * BATCH) } else { batch };
        let limit = 4 * horizon;
        // Reading by key pays only for a small fraction of the map.
        // Even under sustained demand, refresh the whole ranking at
        // least once every five passes and after exhausting the list.
        let keep = pending > 3 * limit;
        let full = !keep || skipped >= 4 || listed < 2 * horizon || listed + fresh > pending / 3;
        Self { full, keep, limit }
    }

    fn candidates<'a>(
        &self,
        pending: &'a KeyMap,
        listed: &[Key],
        fresh: &[Key],
        seen: &SlotMap,
    ) -> Vec<(&'a Task, Option<f32>)> {
        if self.full {
            return pending.values().map(|t| (t, None)).collect();
        }
        // A camera turn can expose a block that missed the last cut.
        // Reconsider ray hits and their parents immediately. Skip their
        // old list entries so persistent hits cannot grow duplicates.
        let mut candidates = Vec::with_capacity(listed.len() + fresh.len() + seen.len());
        let unseen = listed.iter().chain(fresh).filter(|k| !seen.contains_key(k));
        for key in unseen.chain(seen.keys()) {
            if let Some(task) = pending.get(key) {
                candidates.push((task, None));
            }
        }
        candidates
    }
}

/// Score in place without copying entire tasks or mutating the pending
/// map. Preserve iteration order through the parallel step. A missing
/// score means the camera has moved past that task.
fn score_refinements(
    candidates: &mut [(&Task, Option<f32>)],
    pool: &rayon::ThreadPool,
    score: impl Fn(&Task) -> Option<(f32, f32, bool)> + Sync,
) -> (bool, f32) {
    use rayon::prelude::*;
    let chunk = |tasks: &mut [(&Task, Option<f32>)]| {
        let mut behind = false;
        let mut worst = 1.0f32;
        for (task, value) in tasks {
            if let Some((priority, pixels, urgent)) = score(task) {
                *value = Some(priority);
                behind |= urgent;
                worst = worst.max(pixels);
            } else {
                *value = None;
            }
        }
        (behind, worst)
    };
    if candidates.len() < 16 * 1024 {
        return chunk(candidates);
    }
    pool.install(|| {
        candidates.par_chunks_mut(2048).map(chunk).reduce(
            || (false, 1.0f32),
            |a, b| (a.0 || b.0, a.1.max(b.1)),
        )
    })
}

/// Counters the application can show.
#[derive(Default)]
pub struct StreamStats {
    pub refined: AtomicU64,
    pub coarsened: AtomicU64,
    /// Probes that found content in a slot thought empty.
    pub probed: AtomicU64,
    /// Regions built again because their content changed.
    pub rebuilt: AtomicU64,
    pub pending: AtomicUsize,
    pub queued_bytes: AtomicUsize,
    pub nodes_top: AtomicUsize,
    pub mats_top: AtomicUsize,
    /// Nodes and material bytes in use: what the trees were built with
    /// and what has been taken since, less what has been given back.
    /// (As of the last batch taken in or window moved.)
    pub nodes_used: AtomicUsize,
    pub mats_used: AtomicUsize,
    /// Bytes inside material allocation units held by one or more leaves.
    pub mats_occupied: AtomicUsize,
    /// The last slots are held for content changes. Some refinements
    /// may wait until the camera moves and a coarser cut returns space.
    pub constrained: AtomicBool,
    pub out_of_space: AtomicU64,
    pub passes: AtomicU64,
    /// How far behind the tree is where it is worst: the largest sampled
    /// cell among blocks still waiting to be refined, in pixels (x1000).
    /// 1000 or less means every block is at or below a pixel.
    pub worst_px_milli: AtomicU64,
    /// Tasks found by planning the whole tree from scratch that the
    /// incremental planning should already have had: zero, if it is right.
    pub replanned: AtomicU64,
    /// Time spent per stage, microseconds (planning, choosing a batch,
    /// generating content, patching the tree).
    pub plan_us: AtomicU64,
    pub select_us: AtomicU64,
    pub gen_us: AtomicU64,
    pub apply_us: AtomicU64,
    pub pack_us: AtomicU64,
    /// Windows moved (`Streamer::shift`, or a tree following the camera).
    pub shifts: AtomicU64,
    /// What those took of the streamer's thread, microseconds: in all,
    /// and the longest of them.
    pub shift_us: AtomicU64,
    pub shift_worst_us: AtomicU64,
    /// Regions they queued to be built again from the source: the slab
    /// that entered, and what could not be carried.
    pub shift_queued: AtomicU64,
    /// Bytes of their packets.
    pub shift_bytes: AtomicU64,
}

// A draw frame hands coarse cells to the planner every fourth frame.
// Swap the backing storage back on the next handoff. Dropping it in
// the planner and growing it from scratch on the drawing thread meant
// regular multi-megabyte allocations during fast changes of view.
const SEEN_BACKLOG: usize = 1 << 19;
type SeenCells = (Vec<[u32; 2]>, Vec<(usize, [[i64; 3]; 2])>);

fn empty_seen() -> SeenCells {
    // Commit the pages during world setup. A reserve alone leaves their
    // first write (and any wait for the process memory map) to the draw.
    let mut cells = vec![[1; 2]; SEEN_BACKLOG + crate::renderer::SEEN_SLOTS];
    std::hint::black_box(cells.as_slice());
    cells.clear();
    (cells, Vec::with_capacity(64))
}

struct CameraDemand {
    position: Option<[f64; 3]>,
    gen_angle: f64,
}

struct Shared {
    nodes: RwLock<Vec<GpuNode>>,
    camera: Mutex<CameraDemand>,
    /// How the camera is moving (see `set_camera`).
    motion: Mutex<Motion>,
    /// The last answer of `Streamer::submerged`.
    submerged: AtomicBool,
    /// Unit view direction, if the application gives one.
    view: Mutex<Option<[f64; 3]>>,
    /// Cells rays have met too coarse since the worker last looked (see
    /// `Streamer::set_seen`), as the renderer packs them - and, for
    /// each lot of them, from which cell on it is and the corners the
    /// trees were drawn at when rays met them.
    seen: Mutex<SeenCells>,
    /// Boxes of a tree's voxels whose content has changed since the
    /// worker last looked (`Streamer::rebuild`): the tree, both corners
    /// - as they were said, in the world's coordinates: the worker turns
    /// them into the tree's with the corner the tree has when it takes
    /// them, which the caller cannot know.
    edits: Mutex<Vec<(u8, [i64; 3], [i64; 3])>>,
    /// Each tree's corner (its own units, in its content's coordinates):
    /// where its window stands - where it was handed over
    /// (`TreeDesc::corner`), and as far on as it has been moved since.
    /// Changed only while `nodes` is held for writing, so whoever holds
    /// `nodes` reads the corner of the tree it sees.
    corners: Vec<[AtomicI64; 3]>,
    /// Shifts asked for and not yet made (`Streamer::shift`): the tree,
    /// and how many shift cells on each axis.
    shifts: Mutex<VecDeque<(u8, [i32; 3])>>,
    /// The trees whose windows follow the camera (`Streamer::follow`).
    follow: Vec<AtomicBool>,
    /// Bumped by every camera update / stamped by every plan: the tree is
    /// only settled for the camera position the worker has actually seen.
    cam_gen: AtomicU64,
    planned_gen: AtomicU64,
    queue: Mutex<VecDeque<Packet>>,
    stop: AtomicBool,
    /// Sets of writes handed to the packing thread and not yet in `queue`.
    packing: AtomicUsize,
    /// The worker does nothing while this is set (see `Streamer::pause`).
    paused: AtomicBool,
    idle: AtomicBool,
    stats: StreamStats,
    near_root_size: u64,
}

impl Shared {
    fn corner(&self, tree: usize) -> [i64; 3] {
        [0, 1, 2].map(|a| self.corners[tree][a].load(Ordering::Relaxed))
    }
}

pub struct Streamer {
    /// Source coordinates for rebuilding the other trees from a detailed-world edit.
    edit_grids: Vec<crate::edit::EditGrid>,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Position and result of the last clearance query.
    last_clearance: Mutex<([f64; 3], f32)>,
}

/// Everything the streamer needs to take over a built world.
pub struct StreamInit {
    /// Node array as uploaded (near tree rooted at 0).
    pub nodes: Vec<GpuNode>,
    /// Node normals, 16 bits each, indexed like `nodes`.
    pub normals: Vec<u16>,
    /// Bytes of the material buffer in use.
    pub mats_used: u32,
    /// Capacity of the GPU node buffer in nodes / material buffer in bytes.
    pub node_cap: u32,
    pub mat_cap: u32,
    pub trees: Vec<TreeDesc>,
    pub registry: MaterialRegistry,
    pub gen_angle: f64,
    /// Camera position (meters) the world was built for.
    pub built_for: [f64; 3],
    /// Coarsen hysteresis; 1.0 reproduces a fresh build exactly (tests).
    pub hysteresis: Option<f64>,
}

impl Streamer {
    pub fn new(init: StreamInit) -> Self {
        Self::from_generated(init, Vec::new())
    }

    /// Take over freshly sampled roots, in tree order. Each angle is
    /// the actual build cut at `built_for`, including any coarser quick
    /// start. Unknown or partially edited snapshots should use `new`.
    pub fn from_generated(init: StreamInit, angles: Vec<f64>) -> Self {
        Self::from_shared(init, angles, SharedMaterials::default())
    }

    /// Start with the immutable material prefix produced by
    /// [SharedMaterials::compact] on this same joined world.
    pub fn from_shared(init: StreamInit, angles: Vec<f64>, shared_materials: SharedMaterials) -> Self {
        let near_root_size = init.trees[0].size() as u64;
        // Each tree's content goes behind a window with its corner where
        // the tree was built. From here on the trees' sources are these.
        let content: Vec<Arc<dyn VoxelSource + Send + Sync>> = init.trees.iter().map(|t| t.source.clone()).collect();
        // (where the world's origin would be in each tree with its
        // corner at its content's origin: a tree at any corner has it
        // that much less)
        let offsets: Vec<[f64; 3]> = init.trees.iter().map(|t| [0, 1, 2].map(|a| t.offset[a] + t.corner[a] as f64)).collect();
        let built_at: Vec<[i64; 3]> = init.trees.iter().map(|t| t.corner).collect();
        let fine_units = init.trees[0].units_per_m;
        let edit_grids = init.trees.iter().zip(&offsets).skip(1).map(|(t, &offset)| {
            crate::edit::EditGrid { fine_per_cell: fine_units / t.units_per_m, offset }
        }).collect();
        let trees: Vec<TreeDesc> = init
            .trees
            .into_iter()
            .map(|t| TreeDesc { source: Arc::new(Windowed::new(t.source.clone(), t.corner)), ..t })
            .collect();
        let mut nodes = init.nodes;
        let used = nodes.len() as u32;
        nodes.resize(init.node_cap as usize, bytemuck::Zeroable::zeroed());
        let mut normals = init.normals;
        normals.resize(init.node_cap as usize, 0);
        let shared = Arc::new(Shared {
            nodes: RwLock::new(nodes),
            camera: Mutex::new(CameraDemand { position: None, gen_angle: init.gen_angle }),
            motion: Mutex::new(Motion::default()),
            submerged: AtomicBool::new(false),
            view: Mutex::new(None),
            seen: Mutex::new(empty_seen()),
            edits: Mutex::new(Vec::new()),
            corners: built_at.iter().map(|c| c.map(AtomicI64::new)).collect(),
            shifts: Mutex::new(VecDeque::new()),
            follow: trees.iter().map(|_| AtomicBool::new(false)).collect(),
            cam_gen: AtomicU64::new(0),
            planned_gen: AtomicU64::new(u64::MAX),
            queue: Mutex::new(VecDeque::new()),
            stop: AtomicBool::new(false),
            packing: AtomicUsize::new(0),
            paused: AtomicBool::new(false),
            idle: AtomicBool::new(false),
            stats: StreamStats::default(),
            near_root_size,
        });
        let links = trees
            .iter()
            .find_map(|t| t.prefabs.as_ref().map(|p| p.nodes.clone()))
            .unwrap_or(0..0);
        let mut worker = Worker {
            links,
            shared: shared.clone(),
            normals,
            // (pages of 4096 nodes: 64 kB)
            node_alloc: NodeAlloc::new(used, init.node_cap, 12),
            mat_alloc: MatAlloc::new(init.mats_used, init.mat_cap),
            shared_materials,
            lists: Default::default(),
            mats_per_node: init.mat_cap as f64 / init.node_cap as f64,
            tops: vec![i64::MIN; trees.len()],
            corners: built_at,
            content,
            offsets,
            trees: Arc::new(trees),
            palette: Palette::new(&init.registry),
            registry: Arc::new(init.registry),
            flying: Default::default(),
            sends: 0,
            edit_boxes: Vec::new(),
            gen_angle: init.gen_angle,
            hysteresis: init.hysteresis.unwrap_or(COARSEN_HYSTERESIS),
            normal_hysteresis: init.hysteresis.unwrap_or(COARSEN_HYSTERESIS),
            reserving: false,
            stalled_at: None,
            pending: KeyMap::default(),
            pending_coarsen: Coarsening::default(),
            emptied: SlotMap::default(),
            looked: LookMap::default(),
            slots: SlotCache::new(),
            initial: angles,
            recheck: Vec::new(),
            recheck_moved: Vec::new(),
            last_cam: init.built_for,
            seen_out_of_space: 0,
            seen_spare: empty_seen(),
            seen: [SlotMap::default(), SlotMap::default()],
            rebuild: Vec::new(),
            shortlist: Vec::new(),
            fresh: Vec::new(),
            since_scan: 0,
            was_behind: false,
            plan_all: false,
            checked_all: false,
            reconfigured: false,
            shift_refused: None,
            last_walk: std::time::Instant::now(),
            pack_tx: None,
        };
        let thread = std::thread::Builder::new()
            .name("lod-stream".into())
            .spawn(move || worker.run())
            .expect("spawn stream thread");
        Self {
            edit_grids,
            shared,
            thread: Some(thread),
            last_clearance: Mutex::new(([0.0; 3], 0.0)),
        }
    }

    /// Tell the streamer where the camera is (meters, in the world:
    /// wherever the trees' windows have been moved to), every frame. Never
    /// blocks. Its velocity is taken from successive calls: detail is
    /// prepared for where the camera is about to be (see `LOOKAHEAD_S`).
    pub fn set_camera(&self, pos_m: [f64; 3]) {
        let now = std::time::Instant::now();
        let mut changed = false;
        {
            let mut m = self.shared.motion.lock().unwrap();
            let vel = match m.last {
                Some((p, t)) => {
                    let dt = (now - t).as_secs_f64();
                    if p == pos_m {
                        // standing still: forget the velocity after a moment
                        if dt > 0.05 { [0.0; 3] } else { m.vel }
                    } else if dt > 1e-4 && dt < 0.5 {
                        [0, 1, 2].map(|i| {
                            let v = ((pos_m[i] - p[i]) / dt).clamp(-2000.0, 2000.0);
                            m.vel[i] + (v - m.vel[i]) * 0.25
                        })
                    } else {
                        [0.0; 3] // a jump, or the first move after a pause
                    }
                }
                None => [0.0; 3],
            };
            if m.last.map(|(p, _)| p) != Some(pos_m) {
                m.last = Some((pos_m, now));
            }
            m.heard = Some(now);
            let still = vel == [0.0; 3];
            if (0..3).any(|i| (vel[i] - m.reported[i]).abs() > 0.5) || (still && m.reported != vel) {
                m.reported = vel;
                changed = true;
            }
            m.vel = vel;
        }
        let mut cam = self.shared.camera.lock().unwrap();
        if cam.position != Some(pos_m) {
            cam.position = Some(pos_m);
            changed = true;
        }
        if changed {
            self.shared.cam_gen.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Update the generation footprint after a change in render height.
    /// Use the same pixel angle and generation bias as [`StreamInit`].
    /// Even a stationary camera will replan. Only the latest request is
    /// retained. The worker needs a position from [`set_camera`](Self::set_camera).
    /// Invalid or nonpositive angles are ignored.
    pub fn set_generation_angle(&self, angle: f64) {
        if !angle.is_finite() || angle <= 0. {
            return;
        }
        let mut cam = self.shared.camera.lock().unwrap();
        if cam.gen_angle != angle {
            cam.gen_angle = angle;
            self.shared.cam_gen.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Tell the streamer what the renderer's rays met that was too coarse
    /// for where it is seen (`TraceRenderer::take_seen`). When there is
    /// more to refine than can be done at once - a fast, low flight -
    /// those blocks go first: what is on screen and wrong, before what
    /// is behind a hill, or would be on screen if the trees in front of
    /// it were not.
    ///
    /// `drawn_at`: the corner each tree had in the frame whose rays met
    /// them (what `take_seen` returns: the detailed tree's, the far
    /// one's). They are cells of the trees as that frame drew them, two
    /// frames ago and as many packets behind what the streamer's own
    /// trees are by now: a window moved since has every one of them a
    /// shift cell from where it says, and the streamer puts them where
    /// they are.
    pub fn set_seen(&self, cells: &[[u32; 2]], drawn_at: [[i64; 3]; 2]) {
        if cells.is_empty() {
            return;
        }
        // (This is the thread that draws: it only hands them over. Made
        // into the streamer's keys here, sixty-five thousand of them
        // every fourth frame, they were 0.4 ms of the slowest frames.)
        let mut seen = self.shared.seen.lock().unwrap();
        // (a pass of the worker takes them; if it is long in coming, the
        // oldest are of no more use)
        if seen.0.len() > SEEN_BACKLOG {
            seen.0.clear();
            seen.1.clear();
        }
        let from = seen.0.len();
        seen.1.push((from, drawn_at));
        seen.0.extend_from_slice(cells);
    }

    /// Tell the streamer which way the camera looks (a unit vector).
    /// Everything around the camera is kept at pixel detail either way;
    /// when there is more to do than can be done at once, what is in view
    /// goes first.
    pub fn set_view(&self, forward: [f64; 3]) {
        *self.shared.view.lock().unwrap() = Some(forward);
    }

    /// Hold the tree as it is (once the pass in hand is done) or let it
    /// follow the camera again. For looking at what the streamer has and
    /// has not got to: nothing an application needs.
    pub fn pause(&self, on: bool) {
        self.shared.paused.store(on, Ordering::Relaxed);
    }

    /// Take queued GPU updates, oldest first, up to about `max_bytes`
    /// (always at least one packet if any are waiting). They must be
    /// applied in the order returned, before the next frame traces.
    pub fn drain(&self, max_bytes: usize) -> Vec<Packet> {
        let mut q = self.shared.queue.lock().unwrap();
        let mut out = Vec::new();
        let mut bytes = 0usize;
        while let Some(p) = q.front() {
            if !out.is_empty() && bytes + p.blob.len() > max_bytes {
                break;
            }
            bytes += p.blob.len();
            out.push(q.pop_front().unwrap());
        }
        self.shared.stats.queued_bytes.fetch_sub(bytes, Ordering::Relaxed);
        out
    }

    /// What to copy to the GPU this frame: a share of what is waiting,
    /// not all of it. The streamer lands a pass's changes at once, every
    /// few frames, and a frame that takes megabytes of them is the slow
    /// one - the copies, and then every ray that meets what changed. A
    /// twelfth of the queue a frame keeps up with any rate the streamer
    /// can produce (the queue settles at twelve frames' worth, 40 ms)
    /// and takes the peaks off: flying at 160 m/s the slowest 1% of
    /// frames went from 6.9 to 6.0 ms. At 40 m/s it changes nothing.
    pub fn drain_some(&self, most: usize) -> Vec<Packet> {
        let waiting = self.shared.stats.queued_bytes.load(Ordering::Relaxed);
        self.drain((waiting / 12).clamp(192 << 10, most))
    }

    /// The source of tree `tree` now gives other content than it did for
    /// the voxels `lo..=hi`: what the tree holds of them is built again,
    /// ahead of all other work, at whatever detail each part of it is at.
    /// To be called after the source has changed - anything built in
    /// between may be of either world, and is put right by this.
    ///
    /// The voxels are said as the tree's source is asked about them: in
    /// its content's coordinates, which for the detailed tree are the
    /// world's. Where the tree's window is now is the streamer's to
    /// know (a box outside it is no part of the tree, and nothing is
    /// done for it: it is built from the source as it then is when the
    /// window comes to hold it).
    pub fn rebuild(&self, tree: usize, lo: [i64; 3], hi: [i64; 3]) {
        self.shared.edits.lock().unwrap().push((tree as u8, lo, hi));
        // (not settled until a plan has seen it)
        self.shared.cam_gen.fetch_add(1, Ordering::Relaxed);
        self.shared.idle.store(false, Ordering::Relaxed);
    }

    /// Rebuild an inclusive box expressed in absolute detailed-world voxels
    /// in every representation. The worker subtracts each moving window's
    /// current corner when it consumes this single batch.
    pub fn rebuild_world(&self, lo: [i64; 3], hi: [i64; 3]) {
        let mut pending = self.shared.edits.lock().unwrap();
        pending.push((0, lo, hi));
        for (i, grid) in self.edit_grids.iter().enumerate() {
            let (lo, hi) = grid.tree_box(lo, hi);
            // FarEdits exposes the skin of buried terrain one far voxel
            // around the write, independently of the current LOD.
            pending.push(((i + 1) as u8, lo.map(|v| v - 1), hi.map(|v| v + 1)));
        }
        self.shared.cam_gen.fetch_add(1, Ordering::Relaxed);
        self.shared.idle.store(false, Ordering::Relaxed);
    }

    /// All schedulable work has reached the camera. Check
    /// [StreamStats::constrained] for device-limited detail.
    pub fn settled(&self) -> bool {
        self.shared.idle.load(Ordering::Relaxed)
            && self.shared.planned_gen.load(Ordering::Relaxed)
                == self.shared.cam_gen.load(Ordering::Relaxed)
            && self.shared.packing.load(Ordering::Relaxed) == 0
            && self.shared.stats.queued_bytes.load(Ordering::Relaxed) == 0
    }

    pub fn stats(&self) -> &StreamStats {
        &self.shared.stats
    }

    /// Move tree `tree`'s window `by` whole shift cells on each axis (a
    /// shift cell: a sixteenth of the root a side) - see `Worker::shift`
    /// for what that does to the tree. Done by the streamer's thread
    /// between two batches, like everything else it does once it has
    /// been told the camera; the streamer is not `settled` again until
    /// it has been done and what it asked to be built is in the tree.
    ///
    /// For tests, and for whoever places a window by its own rule: a
    /// tree that is to go where the camera goes is told so once
    /// (`follow`).
    pub fn shift(&self, tree: usize, by: [i32; 3]) {
        assert!(tree < self.shared.follow.len(), "the streamer has no tree {tree}");
        self.shared.shifts.lock().unwrap().push_back((tree as u8, by));
        // (not settled until it has been made: as for `rebuild`)
        self.shared.cam_gen.fetch_add(1, Ordering::Relaxed);
        self.shared.idle.store(false, Ordering::Relaxed);
    }

    /// Let tree `tree`'s window follow the camera, or hold it where it
    /// is: the streamer moves the window when the camera has gone as
    /// far from its middle, or come as near its top or bottom, as
    /// [`follow_by`] says.
    ///
    /// Off until asked for, for every tree. Whoever draws a tree must
    /// take its corner with the bytes (`Packet::corners`); a renderer
    /// that does not, and is given a window that moves, draws the world
    /// a shift cell out of place. And a tree whose content is bounded
    /// smaller than its window has nothing to follow the camera for:
    /// that is its scene's to know, and to leave this off.
    pub fn follow(&self, tree: usize, on: bool) {
        self.shared.follow[tree].store(on, Ordering::Relaxed);
        self.shared.cam_gen.fetch_add(1, Ordering::Relaxed);
        self.shared.idle.store(false, Ordering::Relaxed);
    }

    /// Where tree `tree`'s window is: its corner, in the tree's units
    /// and its content's coordinates (`TreeDesc::corner`, and as far on
    /// as the window has been moved) - as the streamer's own copy of
    /// the tree has it now. (What has been drained and drawn has the
    /// corner of the last shift among the packets applied.)
    pub fn corner(&self, tree: usize) -> [i64; 3] {
        self.shared.corner(tree)
    }

    /// Empty distance around `p` (voxels of the world, as the detailed
    /// tree's content is asked about them); see [`clearance`]. Zero
    /// outside the tree's window.
    /// Never waits for the streamer: if it is in the middle of changing
    /// the tree, the last answer is reused, shrunk by how far `p` moved.
    pub fn clearance_vox(&self, p: [f64; 3]) -> f32 {
        let mut last = self.last_clearance.lock().unwrap();
        let value = match self.shared.nodes.try_read() {
            Ok(nodes) => clearance(&nodes, 0, self.shared.near_root_size, self.in_window(p)),
            Err(_) => {
                let moved = (0..3).map(|a| (p[a] - last.0[a]).powi(2)).sum::<f64>().sqrt();
                (last.1 - moved as f32).max(0.0)
            }
        };
        *last = (p, value);
        value
    }

    /// Is `p` (voxels of the world, as for `clearance_vox`) under water -
    /// inside transparent matter?
    /// Like [`clearance_vox`](Self::clearance_vox), never waits: with the
    /// tree busy, the last answer stands.
    pub fn submerged(&self, p: [f64; 3]) -> bool {
        if let Ok(nodes) = self.shared.nodes.try_read() {
            let v = submerged(&nodes, 0, self.shared.near_root_size, self.in_window(p));
            self.shared.submerged.store(v, Ordering::Relaxed);
        }
        self.shared.submerged.load(Ordering::Relaxed)
    }

    /// A place of the world (voxels of the detailed tree) in that tree's
    /// own coordinates. To be asked while `nodes` is held: the corner
    /// changes only with the tree it is the corner of.
    fn in_window(&self, p: [f64; 3]) -> [f64; 3] {
        let c = self.shared.corner(0);
        [0, 1, 2].map(|a| p[a] - c[a] as f64)
    }

    /// Run `f` over the current node array (tests, diagnostics).
    pub fn with_nodes<R>(&self, f: impl FnOnce(&[GpuNode]) -> R) -> R {
        f(&self.shared.nodes.read().unwrap())
    }
}

impl Drop for Streamer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn mask_of(n: &GpuNode) -> u64 {
    n.mask[0] as u64 | ((n.mask[1] as u64) << 32)
}

fn is_inner(n: &GpuNode) -> bool {
    n.meta & (META_LEAF | META_HOMOG) == 0
}

/// Is this a solid block known at a finer resolution than the one a block
/// of its size is sampled at? (It was refined and its children merged back
/// into one.) Geometrically that is the same block, but its colour and
/// material are the fine ones; once it is out of refining range it is
/// re-sampled like any interior node, so a streamed tree and a fresh one
/// agree exactly.
fn over_resolved(n: &GpuNode, size: i64) -> bool {
    n.meta & META_HOMOG != 0 && {
        let r = homog_res(n.meta);
        r != RES_EXACT && size > 4 && 4i64.pow(r as u32) < size / 4
    }
}

/// Is this node a link to a shared prefab subtree?
fn is_link(n: &GpuNode, links: &std::ops::Range<u32>) -> bool {
    is_inner(n) && links.contains(&n.base)
}

/// Cell size (tree units) a cut block of `size` is known at, or None when
/// it cannot be refined further.
fn sampled_cell(n: &GpuNode, size: i64) -> Option<i64> {
    if n.meta & META_LEAF != 0 {
        (size > 4).then_some(size / 4)
    } else if n.meta & META_HOMOG != 0 {
        let r = homog_res(n.meta);
        (r != RES_EXACT && r > 0).then(|| 4i64.pow(r as u32))
    } else {
        None
    }
}

/// What an interior node's record says of all it holds - colour, class,
/// normal - made of its children's records as the builder makes it of the
/// children themselves (`world::assemble`): the mean of what its columns
/// show from above, the transparent material if most of it is that, the
/// sum of the normals. For a node whose children have been set under it
/// by something other than a build (`Worker::shift`). `kids` and
/// `normals`: the children there are, in the order of `mask`'s bits.
///
/// (From the records, the colours are as their 24 bits kept them, where
/// the builder had them whole: the last bit of each may differ from what
/// a build writes. No ray takes a node of the top two levels whole, and
/// `compare_trees` holds an interior node to its kind alone.)
fn summed(kids: &[GpuNode], normals: &[u16], mask: u64) -> (u32, u16) {
    summed_with(kids, normals, mask, |n| meta_avg(n.meta))
}

/// Only the uppermost opaque cell in each column contributes to its colour.
fn visible_colour(kids: &[GpuNode], mask: u64, colour: impl Fn(&GpuNode) -> [f32; 3]) -> Option<[f32; 3]> {
    top_mean(mask, |bit| {
        let rank = (mask & ((1u64 << bit) - 1)).count_ones() as usize;
        let k = &kids[rank];
        (k.meta & (2 << 24) == 0).then(|| colour(k))
    })
}

fn summed_with(kids: &[GpuNode], normals: &[u16], mask: u64, colour: impl Fn(&GpuNode) -> [f32; 3]) -> (u32, u16) {
    let mut nsum = [0f32; 3];
    let (mut foliage, mut clear, mut clear_mat) = (0u32, 0u32, 0u8);
    let mut classes = 0;
    for (k, n) in kids.iter().zip(normals) {
        // (bit 24: mostly foliage; bit 25: mostly transparent, and then
        // the colour's low byte, or a solid block's `base`, is the
        // material that is - see world.rs)
        let class = packed_class(k.meta);
        classes |= class;
        if class & 2 != 0 {
            clear += 1;
            let m = k.medium();
            if m != 0 || clear_mat == 0 {
                clear_mat = m;
            }
        }
        let d = oct_decode(*n);
        for c in 0..3 {
            nsum[c] += d[c];
        }
        foliage += u32::from(class & 1);
    }
    let n = kids.len() as f32;
    let mostly_clear = clear as f32 * 2.0 > n;
    let avg = if mostly_clear {
        let v = clear_mat as f32 / 255.0;
        [v * v, 0.0, 0.0]
    } else {
        visible_colour(kids, mask, colour).unwrap_or([0.0; 3])
    };
    let class = (foliage as f32 * 2.0 > n) as u8 | (mostly_clear as u8) << 1 | interface_bit(clear, kids.len(), classes);
    let len = (nsum[0] * nsum[0] + nsum[1] * nsum[1] + nsum[2] * nsum[2]).sqrt().max(1e-6);
    (meta_of(avg, 0, class, 0), oct_encode(nsum.map(|v| v / len)))
}

/// Recover a material's original linear albedo from a packed colour where
/// the registry defines one unambiguous answer. Mixed colours can fall
/// between the encoded values of their children, particularly a sparse
/// model over a flat ground material.
struct Palette(HashMap<u32, [f32; 3]>);

impl Palette {
    fn new(registry: &MaterialRegistry) -> Self {
        let mut colours = HashMap::new();
        for id in 1..registry.len() {
            let id = id as u8;
            if registry.name(id).is_empty() || registry.is_transparent(id) {
                continue;
            }
            let a = registry.albedo(id);
            let key = meta_of(a, 0, 0, 0);
            colours.entry(key).and_modify(|old| {
                if *old != a { *old = meta_avg(key); }
            }).or_insert(a);
        }
        Self(colours)
    }

    fn stored(&self, node: &GpuNode) -> [f32; 3] {
        self.0.get(&(node.meta & 0x00ff_ffff)).copied().unwrap_or_else(|| meta_avg(node.meta))
    }

    fn child_colour(&self, nodes: &[GpuNode], node: &GpuNode, links: &std::ops::Range<u32>) -> [f32; 3] {
        // The builder uses the packed value of a link to a prefab as-is.
        if is_link(node, links) { return meta_avg(node.meta); }
        if let Some(&colour) = self.0.get(&(node.meta & 0x00ff_ffff)) {
            return colour;
        }
        if is_inner(node) {
            // Look through the child's packed mean to the surface that
            // made it. This uses at most sixteen grandchildren, even if
            // the subtree covers kilometres.
            let mask = mask_of(node);
            let base = node.base as usize;
            let kids = &nodes[base..base + mask.count_ones() as usize];
            if let Some(colour) = visible_colour(kids, mask, |k| {
                if is_link(k, links) { meta_avg(k.meta) } else { self.stored(k) }
            }) {
                // A child's own mean limits the linear values it could
                // represent. Prefer it if its grandchildren disagree.
                if meta_of(colour, 0, 0, 0) == node.meta & 0x00ff_ffff {
                    return colour;
                }
            }
        }
        meta_avg(node.meta)
    }
}

/// Visit the ancestors of an aligned block and the block itself,
/// ending at its index. Selection needs only the index. Patching
/// sometimes also needs the path back up to the root.
fn descend(
    nodes: &[GpuNode],
    root: u32,
    root_size: i64,
    origin: [i64; 3],
    size: i64,
    mut visit: impl FnMut(u32),
) -> Option<u32> {
    if origin.iter().any(|&o| o < 0 || o >= root_size || o & (size - 1) != 0) {
        return None;
    }
    let (mut idx, mut s) = (root, root_size);
    visit(root);
    while s > size {
        let n = &nodes[idx as usize];
        if !is_inner(n) {
            return None;
        }
        s /= 4;
        let bit = slot_index(origin, s);
        let mask = mask_of(n);
        if mask & (1 << bit) == 0 {
            return None;
        }
        idx = n.base + (mask & ((1u64 << bit) - 1)).count_ones();
        visit(idx);
    }
    (s == size).then_some(idx)
}

fn locate(nodes: &[GpuNode], root: u32, root_size: i64, origin: [i64; 3], size: i64) -> Option<u32> {
    descend(nodes, root, root_size, origin, size, |_| {})
}

/// At most 32 levels fit in an i64 edge. Keep this scratch on the
/// stack rather than allocating and growing a vector for each patch.
fn path_to<'a>(
    nodes: &[GpuNode],
    root: u32,
    root_size: i64,
    origin: [i64; 3],
    size: i64,
    path: &'a mut [u32; 32],
) -> Option<&'a [u32]> {
    let mut len = 0;
    descend(nodes, root, root_size, origin, size, |idx| {
        path[len] = idx;
        len += 1;
    })?;
    Some(&path[..len])
}

/// What a tree holds of the voxels `lo..=hi`, as the regions to build
/// again for them: every block, solid region and prefab link that
/// reaches into the box, and every empty slot that does (something may
/// have been put where there was nothing).
fn touched_by(
    nodes: &[GpuNode],
    links: &std::ops::Range<u32>,
    root: u32,
    root_size: i64,
    lo: [i64; 3],
    hi: [i64; 3],
    out: &mut Vec<([i64; 3], i64)>,
) {
    let meets = |o: [i64; 3], s: i64| (0..3).all(|a| o[a] <= hi[a] && o[a] + s > lo[a]);
    if !meets([0; 3], root_size) {
        return;
    }
    // A subtree a good deal smaller than the box is built again whole,
    // not block by block: the same blocks are made either way, and a pit
    // two metres wide at the camera's feet is two hundred regions to take
    // in, not five thousand.
    let extent = (0..3).map(|a| hi[a] - lo[a] + 1).max().unwrap_or(1);
    let mut whole = 4i64;
    while whole * 8 <= extent {
        whole *= 4;
    }
    let mut stack = vec![(root, [0i64; 3], root_size)];
    while let Some((idx, o, s)) = stack.pop() {
        let n = &nodes[idx as usize];
        if !is_inner(n) || is_link(n, links) || s <= whole {
            out.push((o, s));
            continue;
        }
        let cell = s / 4;
        let mask = mask_of(n);
        for bit in 0..64u32 {
            let co = [
                o[0] + (bit & 3) as i64 * cell,
                o[1] + ((bit >> 2) & 3) as i64 * cell,
                o[2] + (bit >> 4) as i64 * cell,
            ];
            if !meets(co, cell) {
                continue;
            }
            if mask & (1u64 << bit) != 0 {
                stack.push((n.base + (mask & ((1u64 << bit) - 1)).count_ones(), co, cell));
            } else {
                out.push((co, cell));
            }
        }
    }
}

/// The deepest existing interior node on the way to region `(origin,
/// size)` and the child slot of it that leads there: (parent index, bit,
/// slot origin, slot size, occupied). The slot is the region itself when
/// its parent exists, otherwise a larger empty region that contains it.
fn locate_slot(
    nodes: &[GpuNode],
    links: &std::ops::Range<u32>,
    root: u32,
    root_size: i64,
    origin: [i64; 3],
    size: i64,
) -> Option<(u32, u32, [i64; 3], i64, bool)> {
    if size >= root_size || origin.iter().any(|&o| o < 0 || o + size > root_size) {
        return None;
    }
    let (mut idx, mut s) = (root, root_size);
    loop {
        let n = &nodes[idx as usize];
        if !is_inner(n) || is_link(n, links) {
            // inside a block (its own refinement covers this) or inside a
            // prefab (complete, and not ours to edit)
            return None;
        }
        let cell = s / 4;
        let bit = slot_index(origin, cell);
        let mask = mask_of(n);
        let occupied = mask & (1u64 << bit) != 0;
        if cell == size || !occupied {
            let co = origin.map(|o| o & !(cell - 1));
            return Some((idx, bit, co, cell, occupied));
        }
        idx = n.base + (mask & ((1u64 << bit) - 1)).count_ones();
        s = cell;
    }
}

/// Diagnostic: LV_TRACE_KEY="tree,x,y,z,size" logs every change the
/// streamer makes to that region, the regions inside it and around it.
fn trace_key() -> Option<Key> {
    static KEY: std::sync::OnceLock<Option<Key>> = std::sync::OnceLock::new();
    *KEY.get_or_init(|| {
        let v = std::env::var("LV_TRACE_KEY").ok()?;
        let n: Vec<i64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (n.len() == 5).then(|| Key {
            tree: n[0] as u8,
            origin: [n[1], n[2], n[3]],
            size: n[4],
        })
    })
}

/// What the planner's walk needs to know, apart from the tree: shareable
/// between threads.
#[derive(Clone)]
struct PlanCtx<'a> {
    ga: f64,
    hyst: f64,
    links: std::ops::Range<u32>,
    /// What is already waiting: found again, it is not reported again.
    pending: &'a KeyMap,
    /// ... nor what is being built this moment. (The tree still shows it
    /// as it was, so every walk found it again; the duplicates sat among
    /// what is waiting until they came up to be checked, and counted as
    /// blocks still too coarse on screen.)
    flying: &'a KeyMap,
    pending_coarsen: &'a Coarsening,
    /// Slots a coarsening emptied (`Worker::emptied`).
    emptied: &'a SlotMap,
    /// ... and what the rest of them were looked into with (`Worker::looked`).
    looked: &'a LookMap,
    /// The trees' sources: asked what an empty slot may hold after all.
    trees: &'a [TreeDesc],
    slots: &'a SlotCache,
    initial: &'a [f64],
    /// (the smallest cells each tree's source keeps anything out of
    /// the tree for: `VoxelSource::keeps_from`)
    keeps: Vec<i64>,
    /// ... and the largest (`VoxelSource::keeps_to`)
    keeps_to: Vec<i64>,
    /// Every distance at which a decision changes, with the cell size it
    /// is about: s/ga (refine) and s/(ga*hyst) (coarsen), s a power of
    /// four.
    thresholds: Vec<(f64, f64)>,
}

fn lod_thresholds(ga: f64, hyst: f64) -> Vec<(f64, f64)> {
    // A true voxel never divides. The innermost boundary is where
    // a four-voxel cell splits into individual voxels.
    (1..16)
        .flat_map(|k| {
            let s = 4f64.powi(k);
            [(s / ga, s), (s / (ga * hyst), s)]
        })
        .collect()
}

/// The most nodes whose emptied slots are remembered (`Worker::emptied`):
/// past that they are all forgotten, and found again as they were before
/// there was any memory of them - by what comes up against their faces.
const EMPTIED_MOST: usize = 1 << 18;

/// (diagnostic) The block LV_WATCH names, if it names one.
fn watched() -> Option<(u8, [i64; 3])> {
    static W: std::sync::OnceLock<Option<(u8, [i64; 3])>> = std::sync::OnceLock::new();
    *W.get_or_init(|| {
        let v: Vec<i64> = std::env::var("LV_WATCH").ok()?.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        (v.len() == 4).then(|| (v[0] as u8, [v[1], v[2], v[3]]))
    })
}

/// Subtrees this size (tree units) or smaller are walked by one thread
/// each. (Smaller ones - 1024, 256 - make the plan a tenth quicker and
/// the flight no different.)
const PLAN_FRONTIER: i64 = 4096;

impl PlanCtx<'_> {
    /// Examine the children of interior node `idx`. `delta` is how far the
    /// anchor moved since this subtree was last consistent, and `near` the
    /// thresholds (of `self.thresholds`) that may lie within `delta` of
    /// it: a subtree with no LOD boundary that close cannot have changed
    /// and is skipped whole.
    ///
    /// Every decision about a block and anything inside it compares a
    /// distance with a threshold: s/ga to refine, s/(ga*hyst) to coarsen,
    /// s a power of four no larger than the block. Those distances lie
    /// between the block's nearest and farthest points and have changed
    /// by at most delta, so nothing is decided differently unless a
    /// threshold lies within delta of that range - which is settled
    /// before the block is so much as read, in squared distances. (The
    /// two families of thresholds are tested apart: the band between a
    /// refine threshold and its coarsen threshold, where nothing happens,
    /// is kilometres wide far out.)
    #[allow(clippy::too_many_arguments)]
    fn visit(
        &self,
        nodes: &[GpuNode],
        tree: usize,
        idx: u32,
        origin: [i64; 3],
        size: i64,
        anchor: &[f64; 3],
        delta: f64,
        previous: Option<&[f64; 3]>,
        near: &[(f64, f64)],
        out: &mut Vec<Task>,
        frontier: &mut Option<&mut Vec<(u32, [i64; 3], i64)>>,
    ) {
        // Size-four children are exact. They can neither divide nor
        // coarsen, and missing siblings at this size are never probed
        // by the planner. The parent already checked the size-16 node
        // itself. A large move can put millions of these in range.
        if size <= 16 {
            return;
        }
        let n = &nodes[idx as usize];
        let cell = size / 4;
        let ccell = (cell / 4) as f64;
        let mask = mask_of(n);
        let ga = self.ga;
        let incremental = delta.is_finite();
        // squared distance to the nearest and farthest point of each
        // child, an axis at a time
        let mut near2 = [[0f64; 4]; 3];
        let mut far2 = [[0f64; 4]; 3];
        let (mut node_near2, mut node_far2) = (0.0, 0.0);
        for a in 0..3 {
            let (mut lo_min, mut hi_max) = (f64::INFINITY, 0f64);
            for i in 0..4 {
                let lo = (origin[a] + i as i64 * cell) as f64;
                let hi = lo + cell as f64;
                let dn = (lo - anchor[a]).max(anchor[a] - hi).max(0.0);
                let df = (anchor[a] - lo).max(hi - anchor[a]);
                near2[a][i] = dn * dn;
                far2[a][i] = df * df;
                lo_min = lo_min.min(dn * dn);
                hi_max = hi_max.max(df * df);
            }
            node_near2 += lo_min;
            node_far2 += hi_max;
        }
        // the thresholds within delta of this node: (lowest, highest
        // squared distance of a block that one can have crossed, its cell)
        let mut mine = [(0f64, 0f64, 0f64); 32];
        let mut sub = [(0f64, 0f64); 32];
        let mut nm = 0;
        if incremental {
            for &(t, s) in near {
                if s > ccell {
                    continue;
                }
                let lo = (t - delta).max(0.0);
                let hi = t + delta;
                let (lo2, hi2) = (lo * lo * (1.0 - 1e-9), hi * hi * (1.0 + 1e-9));
                if node_near2 <= hi2 && node_far2 >= lo2 {
                    mine[nm] = (lo2, hi2, s);
                    sub[nm] = (t, s);
                    nm += 1;
                }
            }
            if nm == 0 {
                return;
            }
        }
        // children to refine alike go out as one task (`Kind::RefineKids`)
        let own = Key {
            tree: tree as u8,
            origin,
            size,
        };
        // Keep any outstanding group's depth. New refinements at
        // other depths can then go out individually without replacing
        // outstanding probes for missing siblings.
        let mut group = self.pending.get(&own)
            .filter(|w| w.kind == Kind::RefineKids)
            .map(|w| Task { kids: 0, probes: 0, ..*w });
        let mut coarsen = 0u64;
        let mut left = mask;
        while left != 0 {
            // Only what is there: empty stays empty. A block that refining
            // removed (a conservative coarse cell with nothing in it, the
            // buried part of the thicker coarse shell) is not brought back
            // when the camera retreats: what is empty at a finer
            // resolution has every neighbouring surface above it, so it
            // is never an exposed face at a coarser one.
            let bit = left.trailing_zeros() as usize;
            left &= left - 1;
            let (i, j, k) = (bit & 3, (bit >> 2) & 3, (bit >> 4) & 3);
            // can anything about this block, or (deep) inside it, have
            // been decided differently?
            let (mut any, mut deep) = (!incremental, !incremental);
            if incremental {
                let d2 = near2[0][i] + near2[1][j] + near2[2][k];
                let f2 = far2[0][i] + far2[1][j] + far2[2][k];
                for &(lo2, hi2, s) in &mine[..nm] {
                    if d2 <= hi2 && f2 >= lo2 {
                        any = true;
                        deep |= s <= ccell / 4.;
                    }
                }
            }
            if !any {
                continue;
            }
            let cidx = n.base + (mask & ((1u64 << bit) - 1)).count_ones();
            let c = &nodes[cidx as usize];
            if is_link(c, &self.links) {
                continue; // a prefab block: complete at every distance
            }
            let co = [
                origin[0] + i as i64 * cell,
                origin[1] + j as i64 * cell,
                origin[2] + k as i64 * cell,
            ];
            let d = (near2[0][i] + near2[1][j] + near2[2][k]).sqrt();
            let key = Key {
                tree: tree as u8,
                origin: co,
                size: cell,
            };
            if is_inner(c) {
                if ccell < d * ga * self.hyst {
                    coarsen |= 1 << bit;
                } else if deep && cell > 16 {
                    match frontier {
                        // small enough to hand to another thread whole
                        Some(f) if cell <= PLAN_FRONTIER => f.push((cidx, co, cell)),
                        _ => self.visit(
                            nodes, tree, cidx, co, cell, anchor, delta, previous, &sub[..nm], out, frontier,
                        ),
                    }
                }
            } else if over_resolved(c, cell) && ((cell / 4) as f64) < d * ga * self.hyst {
                coarsen |= 1 << bit;
            } else if let Some(sc) = sampled_cell(c, cell) {
                if sc as f64 >= d * ga {
                    // Rebuild down to one level finer than it is known at.
                    // (For a leaf that is one level. A large block of one
                    // material - a body of water - can be known finely for
                    // its size and needs as many levels as lie between:
                    // fewer would only sample it again as it is, for ever.
                    // Most of such a block its source calls solid outright,
                    // so the cost is in what lies along its edges.)
                    let have = (sc.trailing_zeros() / 2) as i64;
                    let node_lvl = (cell.trailing_zeros() / 2) as i64;
                    let levels = (node_lvl - have).clamp(1, 6) as u32;
                    let prio = (sc as f64 / (d * ga).max(1e-9)) as f32;
                    let alike = match &group {
                        Some(g) => g.levels == levels && g.cell == sc as f32,
                        None => true,
                    };
                    if alike {
                        let g = group.get_or_insert(Task {
                            key: own,
                            kind: Kind::RefineKids,
                            kids: 0,
                            probes: 0,
                            prio: 0.0,
                            levels,
                            cell: sc as f32,
                        });
                        g.kids |= 1u64 << bit;
                        g.prio = g.prio.max(prio);
                        continue;
                    }
                    let same = |w: &Task| {
                        w.kind == Kind::Refine && w.levels == levels && w.cell == sc as f32
                    };
                    let waiting = self.pending.get(&key).is_some_and(same)
                        || self.flying.get(&key).is_some_and(same);
                    if !waiting {
                        out.push(Task {
                            key,
                            kind: Kind::Refine,
                            kids: 0,
                            probes: 0,
                            prio,
                            levels,
                            cell: sc as f32,
                        });
                    }
                }
            }
        }
        if coarsen != 0 {
            coarsen &= !self.pending_coarsen.slots.get(&own).copied().unwrap_or(0);
            if coarsen != 0 {
                out.push(Task {
                    key: own,
                    kind: Kind::Coarsen,
                    prio: 0.,
                    levels: 0,
                    cell: 0.,
                    kids: coarsen,
                    probes: 0,
                });
            }
        }
        // The slots with nothing in them: empty stays empty - but for
        // what the source says is too slight for the cells the slot was
        // last drawn in (`VoxelSource::kept_empty`: the tip of a bough in
        // a block of cells a metre wide, each filled as often as a ray
        // would meet it, and none was). Such a block is not in the tree
        // at all, and costs no ray anything; when the camera is near
        // enough that its cells would be too coarse, it is built as a
        // fresh tree would have it - a probe - and is there if that
        // finds anything. (A block of voxels is what it is: nothing
        // slighter than a voxel.)
        // ... and for the slots a coarsening emptied, whatever their size
        // (`Worker::emptied`).
        let keeps = cell >= 16 && ccell >= self.keeps[tree] as f64 && ccell <= self.keeps_to[tree] as f64;
        let gone = if self.emptied.is_empty() { 0 } else { self.emptied.get(&own).copied().unwrap_or(0) & !mask };
        if keeps || gone != 0 {
            // (which of them are near enough to matter, first: that is
            // arithmetic; then the source is asked once, of them all)
            let mut near_enough = 0u64;
            let mut absent = if keeps { !mask } else { gone };
            while absent != 0 {
                let bit = absent.trailing_zeros() as usize;
                absent &= absent - 1;
                let (i, j, k) = (bit & 3, (bit >> 2) & 3, (bit >> 4) & 3);
                let d2 = near2[0][i] + near2[1][j] + near2[2][k];
                if incremental {
                    // Only if something in it has been decided
                    // differently since the last look - its own cells
                    // too: cells filled by chance are not empty at one
                    // size because they are at the next, either way, and
                    // a slot found empty when it was last built finer
                    // may have a cell to show now that it is drawn
                    // coarser. (Without this a streamed tree lacked
                    // blocks a fresh one had, where the camera had
                    // drawn away from them.)
                    let f2 = far2[0][i] + far2[1][j] + far2[2][k];
                    if !mine[..nm].iter().any(|&(lo2, hi2, s)| s <= ccell && d2 <= hi2 && f2 >= lo2) {
                        continue;
                    }
                    // For a big step the distance bound includes the
                    // entire sphere behind the player. Only revisit an
                    // empty slot if its actual cut can have changed.
                    // A recheck after a delayed build has a different
                    // starting point, so it never takes this shortcut.
                    if let Some(prev) = previous.filter(|_| delta > cell as f64) {
                        let co = [origin[0] + i as i64 * cell, origin[1] + j as i64 * cell, origin[2] + k as i64 * cell];
                        let before = aabb_dist(prev, co, cell) * ga;
                        let now = d2.sqrt() * ga;
                        if before > ccell && now > ccell {
                            continue;
                        }
                        if let Some(level) = uniform_cut(now, f2.sqrt() * ga, ccell) {
                            let far = before + 3f64.sqrt() * cell as f64 * ga;
                            if uniform_cut(before, far, ccell) == Some(level) {
                                continue;
                            }
                        }
                    }
                } else if ccell * ccell < d2 * ga * ga {
                    // (a look through the whole tree: those whose cells
                    // are too coarse for where they are)
                    continue;
                }
                near_enough |= 1u64 << bit;
            }
            let slots = if near_enough != 0 && keeps {
                self.slots.get(own, || {
                    let kept = self.trees[tree].source.kept_slots(origin, size);
                    let mut slots = Slots { kept, ..Default::default() };
                    if let Some(&cut) = self.initial.get(tree) {
                        // This node was subdivided in the incoming tree.
                        // Its missing children were sampled too. A uniform
                        // cut needs just a bit, a mixed one its anchor.
                        let mut absent = kept & !mask;
                        while absent != 0 {
                            let bit = absent.trailing_zeros() as usize;
                            absent &= absent - 1;
                            let (i, j, k) = (bit & 3, (bit >> 2) & 3, bit >> 4);
                            let d = (near2[0][i] + near2[1][j] + near2[2][k]).sqrt();
                            let f = (far2[0][i] + far2[1][j] + far2[2][k]).sqrt();
                            if let Some(level) = uniform_cut(d * cut, f * cut, ccell) {
                                slots.empty[level] |= 1 << bit;
                            } else if cell >= 64 && d * cut <= ccell {
                                self.slots.mixed(own.child(bit as u32), *anchor, cut);
                            }
                        }
                    }
                    slots
                })
            } else {
                Slots::default()
            };
            // Even a split cut is already correct for this very first
            // plan when the tree was generated at the target angle.
            let kept = if self.initial.get(tree) == Some(&ga) {
                0
            } else {
                slots.kept & near_enough
            };
            let mut slight = kept | (gone & near_enough);
            while slight != 0 {
                let bit = slight.trailing_zeros() as usize;
                slight &= slight - 1;
                let (i, j, k) = (bit & 3, (bit >> 2) & 3, (bit >> 4) & 3);
                let co = [
                    origin[0] + i as i64 * cell,
                    origin[1] + j as i64 * cell,
                    origin[2] + k as i64 * cell,
                ];
                let key = Key {
                    tree: tree as u8,
                    origin: co,
                    size: cell,
                };
                // (not twice - but a probe that waits or is being built
                // for another reason, to a few levels only, is not this
                // one: a slot looked into only so far and found empty
                // was left empty for good)
                let whole = |w: &Task| w.kind == Kind::Probe && w.levels == u32::MAX;
                // A queued probe uses the latest camera. A probe in
                // flight is already cut for the previous one. Keep a
                // crossing found while it runs, even when it comes
                // back empty (no changed node to schedule a recheck).
                if self.pending.get(&key).is_some_and(whole)
                    || (!incremental && self.flying.get(&key).is_some_and(whole))
                {
                    continue;
                }
                let d = (near2[0][i] + near2[1][j] + near2[2][k]).sqrt();
                let known_cell = if kept >> bit & 1 != 0 {
                    let far = (far2[0][i] + far2[1][j] + far2[2][k]).sqrt();
                    let cut = ProbeCut::At { anchor: *anchor, angle: ga };
                    let Some(known) = self.slots.needed(key, &slots, 1 << bit, cut, d * ga, far * ga) else {
                        continue;
                    };
                    known
                } else {
                    // A slot known only for having been found empty:
                    // not unless it is near enough for finer cells than
                    // it was last looked into with (`Worker::looked`).
                    let with = self.looked.get(&key).map_or(ccell, |&c| c as f64);
                    if with < d * ga {
                        continue;
                    }
                    with
                };
                // (Tried, 2026-12-09: built as it would be kept - at the
                // coarsening's angle, which coming nearer is that margin
                // early - and three times as urgent as a refinement, so
                // that a block that shows nothing is there before it is
                // wanted. More of the moving picture was behind for it,
                // not less: see `KEEP_EMPTY_TO` in place.rs.)
                let prio = (known_cell / (d * ga).max(1e-9)) as f32;
                // Batch missing siblings at the last two resolutions.
                // Each still gets a full probe, independent of the depth
                // of the refinements. Keep potentially large subtrees
                // separate so the pool can spread their work.
                if cell == 16 || (cell == 64 && d * ga > 4.) {
                    let g = group.get_or_insert(Task {
                        key: own,
                        kind: Kind::RefineKids,
                        kids: 0,
                        probes: 0,
                        levels: 1,
                        cell: known_cell as f32,
                        prio,
                    });
                    g.probes |= 1u64 << bit;
                    g.prio = g.prio.max(prio);
                    continue;
                }
                out.push(Task {
                    key,
                    kind: Kind::Probe,
                    prio,
                    levels: u32::MAX,
                    cell: known_cell as f32,
                    kids: 0,
                    probes: 0,
                });
            }
        }
        if let Some(mut g) = group {
            // (what is already waiting is not reported again)
            for (tasks, in_flight) in [(self.pending, false), (self.flying, true)] {
                let Some(w) = tasks.get(&own) else { continue };
                if w.kind == Kind::RefineKids && w.levels == g.levels && w.cell == g.cell {
                    g.kids &= !w.kids;
                    if !incremental || !in_flight {
                        g.probes &= !w.probes;
                    }
                }
            }
            if g.kids | g.probes != 0 {
                out.push(g);
            }
        }
    }
}

struct Worker {
    shared: Arc<Shared>,
    normals: Vec<u16>,
    node_alloc: NodeAlloc,
    mat_alloc: MatAlloc,
    shared_materials: SharedMaterials,
    /// Scratch for `apply`: what a task took and what it replaces.
    lists: [Vec<(u32, usize)>; 4],
    /// The material buffer's size against the node buffer's: where to
    /// look for room for the materials of a node that had none near it.
    mats_per_node: f64,
    /// The trees as they stand: each one's source its content behind a
    /// window at its corner, its offset that of the world's origin from
    /// where the window is now. Made anew by a shift, whole - the
    /// generation threads hold the one they were sent off with.
    trees: Arc<Vec<TreeDesc>>,
    /// Each tree's corner (its own units, in its content's
    /// coordinates), ...
    corners: Vec<[i64; 3]>,
    /// ... its content, asked in its own coordinates, ...
    content: Vec<Arc<dyn VoxelSource + Send + Sync>>,
    /// ... and where the world's origin would be in the tree with its
    /// corner at its content's origin: a tree's offset is this less its
    /// corner.
    offsets: Vec<[f64; 3]>,
    registry: Arc<MaterialRegistry>,
    palette: Palette,
    gen_angle: f64,
    hysteresis: f64,
    normal_hysteresis: f64,
    reserving: bool,
    /// A whole subtree can exceed even a healthy edit reserve. When a
    /// pass fails without advancing the tree, hold detail at this usage
    /// until a coarsening, edit or shift frees space, or the cut changes.
    stalled_at: Option<[usize; 2]>,
    /// What is being generated right now (see `run`): not handed out
    /// again until it has arrived.
    flying: KeyMap,
    /// How many batches have been sent off.
    sends: u64,
    /// Boxes whose content changed, each with how many batches had been
    /// sent off when it was heard of: a batch sent before that may have
    /// been made from the world as it was, and nothing of it that touches
    /// the box is taken in (the box is being built again anyway). Kept
    /// until every such batch has arrived.
    edit_boxes: Vec<(u64, u8, [i64; 3], [i64; 3])>,
    pending: KeyMap,
    /// Coarsening waits apart from everything else: there is usually a lot
    /// of it, none of it urgent, and the urgent work must not have to wade
    /// through it every pass.
    pending_coarsen: Coarsening,
    /// The slots that came back empty from being made coarse, and not
    /// because the source keeps what is in them out of cells that size
    /// (`VoxelSource::kept_empty`, which is asked each time): a block
    /// that had something in cells of four metres and has nothing in
    /// cells of sixteen - a peak's last rock, a surface that crosses a
    /// block by a hand's breadth. No source can promise there are none.
    /// Such a slot is looked into again when the camera is near enough
    /// for finer cells than emptied it, as the slots a source keeps are.
    ///
    /// (It was not. The planner looks at what is there, and an empty slot
    /// was probed only when a neighbour's new content came up against its
    /// face. A camera that drew off 300 m and came back found the block
    /// gone - made coarse to nothing out there - and its neighbours, which
    /// had stayed as fine as they were, had nothing new to show: the peak
    /// stood without its top, 20 km off, until something else changed.
    /// `--stream-test 6000,0,0 --edit-test`.)
    ///
    /// Kept with the node until the streamer has no more room for them
    /// than it likes (`EMPTIED_MOST`); one that outlives its node is of
    /// no account - it is asked of again only if the node is there again,
    /// and then says what is still true of the place.
    emptied: SlotMap,
    /// ... and a slot that was looked into and found empty by a look cut
    /// short: the cells it was looked into with, for each of `emptied`'s
    /// slots that has more to say than "the cells a block of its size is
    /// drawn in" (which is what a coarsening looked with).
    ///
    /// When a block's new detail comes up against the face of an empty
    /// slot, the slot is looked into to the level of that detail
    /// (`Kind::Probe`) - but any look is cut by the LOD rule at the
    /// slot's own distance, and a slot a little further off than its
    /// neighbour, beyond a line the neighbour is within, is sampled in
    /// cells four times the size: a voxel of a slope that pokes into it
    /// is in none of them. Nothing looked again when the camera had come
    /// nearer - the neighbour had its detail already - and a tree built
    /// from there had a block the streamed tree never found
    /// (`--shift-test`: the far tree after 200 km, one block of 16, with
    /// windows moving or without). Such a slot is remembered with the
    /// cells it was looked into with, and looked into again when it is
    /// near enough for finer ones - once for each size of cell, and so a
    /// plan from scratch finds nothing more to ask of it than the plan
    /// before. (Remembered without the cells, every plan from scratch
    /// asked for all of them again: twenty thousand looks into air.)
    looked: LookMap,
    slots: SlotCache,
    initial: Vec<f64>,
    /// Regions whose content was just replaced: their new blocks may need
    /// refining again (a camera that jumped is several levels behind).
    recheck: Vec<Key>,
    /// Regions to plan again for the distance the camera travelled while
    /// what is in them was being built: the region, and where the camera
    /// was when it was built for (see `land`).
    recheck_moved: Vec<(Key, [f64; 3])>,
    /// Where the camera was (about to be) when the batch now being
    /// generated was sent off: what its content is cut for.
    last_cam: [f64; 3],
    seen_out_of_space: u64,
    /// What rays met too coarse, as of the last two times the renderer
    /// said (`Streamer::set_seen`). Each block is also marked in its
    /// parent's mask so a grouped task can prioritise just those slots.
    seen: [SlotMap; 2],
    seen_spare: SeenCells,
    /// Node indices of the shared prefab subtrees: an interior node whose
    /// children lie in here is a link, and neither it nor anything below
    /// it is ever refined, coarsened, edited or freed.
    links: std::ops::Range<u32>,
    /// Slots left empty because the last thing known about them vanished
    /// (see `apply`): to be derived from the source again.
    rebuild: Vec<Key>,
    /// The most urgent of what is pending as of the last scan of all of it
    /// (a backlog of millions is not read through every pass), ...
    shortlist: Vec<Key>,
    /// ... and what has been added since.
    fresh: Vec<Key>,
    since_scan: u32,
    /// An oversized block on screen was due on the previous pass.
    was_behind: bool,
    /// The whole tree is to be planned from scratch: nothing is assumed
    /// about what earlier plans found. Set when work was lost (no memory
    /// for it), and once whenever the streamer runs out of things to do,
    /// as a check on the incremental planning.
    plan_all: bool,
    checked_all: bool,
    /// A window or a sampling threshold changed. A full plan must find
    /// work dropped with the old coordinates or thresholds. Such work
    /// is excluded from `StreamStats::replanned`.
    reconfigured: bool,
    /// When a window that follows the camera could last not be moved
    /// (no room for the top of its tree written again): not tried again
    /// at once.
    shift_refused: Option<std::time::Instant>,
    /// When the trees were last walked for a camera that had moved.
    last_walk: std::time::Instant,
    /// To the thread that packs writes into GPU packets (see `run`):
    /// writes in the order they were applied, and - for a shift's, which
    /// are to be one packet - the trees' corners once they are; or, for
    /// a pass that built something higher than anything before it, the
    /// trees' tops (`Packet::tops`).
    pack_tx: Option<std::sync::mpsc::Sender<Packing>>,
    /// The highest anything built into each tree since it was handed
    /// over has reached: a height of the world, in the tree's units
    /// (`i64::MIN`: nothing built yet). See `Packet::tops`.
    tops: Vec<i64>,
}

/// What the packing thread is sent: a pass's writes, a shift's corners
/// with them, a pass's new tops, and how near the camera the pass came
/// (`Packet::nearest`).
type Packing = (Vec<Write>, Option<Vec<[i64; 3]>>, Option<Vec<i64>>, f32,
    Option<crate::place::VoxelBox>, Option<(crate::place::VoxelBox, [f64; 3], f32)>,
    Vec<(usize, crate::place::VoxelBox)>);

// The 4x4x4 cells which became occupied in one near block. A probe can
// install a whole new silhouette. A refined leaf can also grow beyond
// its old mask, even though most of its old surface remains valid.
fn added_bounds(mut mask: u64, origin: [i64; 3], size: i64) -> crate::place::VoxelBox {
    debug_assert_ne!(mask, 0);
    let cell = size / 4;
    let (mut low, mut high) = ([3; 3], [0; 3]);
    while mask != 0 {
        let bit = i64::from(mask.trailing_zeros());
        mask &= mask - 1;
        for i in 0..3 {
            let n = (bit >> (2 * i)) & 3;
            low[i] = low[i].min(n);
            high[i] = high[i].max(n);
        }
    }
    crate::place::VoxelBox {
        lo: [0, 1, 2].map(|i| origin[i] + low[i] * cell),
        hi: [0, 1, 2].map(|i| origin[i] + (high[i] + 1) * cell - 1),
    }
}

/// How high the content of a built region reaches, from the region's
/// floor, in its own units: `size` is the region's edge.
fn top_of(node: &BNode, size: i64) -> i64 {
    // highest y layer with any cell (bit = x + 4y + 16z)
    const LAYER0: u64 = 0x000F_000F_000F_000F;
    let cell = size / 4;
    let layer = |mask: u64| (0..4i64).rev().find(|cy| mask & (LAYER0 << (cy * 4)) != 0);
    match node {
        BNode::Homog { .. } | BNode::Shared { .. } => size,
        BNode::Leaf { mask, .. } => layer(*mask).map_or(0, |cy| (cy + 1) * cell),
        BNode::Inner { mask, children, .. } => {
            let Some(cy) = layer(*mask) else { return 0 };
            let mut best = 0;
            let mut rank = 0;
            for bit in 0..64 {
                if mask & (1u64 << bit) == 0 {
                    continue;
                }
                if (bit >> 2) & 3 == cy {
                    best = best.max(top_of(&children[rank], cell));
                }
                rank += 1;
            }
            cy * cell + best
        }
    }
}

/// How far from the middle of its window, in shift cells, the camera goes
/// on x or z before a window that follows it is moved: three quarters
/// of a cell.
///
/// (Half a cell is the design's first rule, and by itself has a camera
/// that stands at the line move the window with every step it takes
/// across it: moved one cell at half a cell out, the camera is half a
/// cell out on the other side. Each move is a slab of the tree given up,
/// one built and a plan of everything from scratch. Part A added a
/// sixteenth. At nine sixteenths the test scene, whose spawn is 2,640 m
/// from the middle of a window at the world's origin - 0.64 of a cell -
/// was moved at every start, and the worlds built and cached there were
/// never the ones it began with. At three quarters the camera has to
/// come back half a cell, 2 km for the detailed tree, before the window
/// comes back with it, and is never nearer the window's edge than
/// 29.7 km: the far tree takes over at 18.)
pub const FOLLOW_PAST: f64 = 0.75;

/// On y a large window is kept close to its original corner. It is as tall as
/// it is wide - 65 km of it for the detailed tree - and nothing is seen
/// through kilometres of ground, or looked for kilometres overhead: it
/// is moved only when the camera has come this near (metres) its top or
/// its bottom, or a quarter of a shift cell if that is less, and then
/// far enough to leave a whole cell between them.
///
/// (Kept in the middle on y as on x and z, a camera 1.35 km up in worlds
/// built at the origin - whose content lies in the bottom sixteenth of
/// windows 65 km and 4,194 km high - had both windows moved eight cells
/// down at every start; and its height in the window, good to 0.12 mm
/// at 1,354 m, was then 2 to 4 mm coarse for good.)
pub const FOLLOW_NEAR_Y_M: f64 = 1024.0;

/// How far a window that follows the camera is to be moved, in whole
/// shift cells on each axis (all zero: it stands well): for a camera at
/// `at` in the tree - the tree's own units, from the window's corner as
/// it stands - a root `size` units wide and `units_per_m` of them to a
/// metre. By as many cells as it takes, at once: one for a camera that
/// flies, all of them for one that has jumped.
///
/// It is the streamer's rule for a tree it has been told to let follow
/// (`Streamer::follow`), and the rule by which a scene that starts far
/// from its world's origin says where its trees are to be built: the
/// corner a window that had followed the camera there from the origin
/// would stand at, so that nothing is moved when the scene begins.
pub fn follow_by(at: [f64; 3], size: i64, units_per_m: f64) -> [i32; 3] {
    let (root, cell) = (size as f64, (size / 16) as f64);
    let whole = |cells: f64| cells.clamp(-1e9, 1e9) as i32;
    let level = |a: usize| {
        let off = (at[a] - root * 0.5) / cell;
        if off.abs() > FOLLOW_PAST { whole(off.round()) } else { 0 }
    };
    // A compact scene can see both its floor and ceiling. The old
    // quarter-cell Y margin could be as little as a metre. A flat floor
    // at Y=0 then had its top voxel just outside the rendered tree, even
    // though the picker saw it. For windows too small for both margins
    // keep the same centred, hysteretic window as on the horizontal axes.
    if root <= 2.0 * FOLLOW_NEAR_Y_M * units_per_m {
        return [level(0), level(1), level(2)];
    }
    let near = (FOLLOW_NEAR_Y_M * units_per_m).min(cell * 0.25);
    let up = if at[1] < near {
        -whole(((cell - at[1]) / cell).ceil())
    } else if at[1] > root - near {
        whole(((at[1] - (root - cell)) / cell).ceil())
    } else {
        0
    };
    [level(0), up, level(2)]
}

/// The camera moves this far (metres) before the trees are walked again
/// for it, or keeps still this long: a walk costs the same however little
/// has changed, and a block that waits half a metre is, at the distance
/// of the nearest LOD boundary, a thousandth of a pixel late.
const PLAN_STEP_M: f64 = 0.5;
const PLAN_STEP_WAIT: std::time::Duration = std::time::Duration::from_millis(50);
/// How long the camera has been still before the whole tree is planned
/// from scratch as a check.
const PLAN_CHECK_REST: std::time::Duration = std::time::Duration::from_millis(250);

/// Called on each of the streamer's worker threads as it starts: they
/// take what the machine has left, never a core the thread drawing frames
/// is waiting for.
/// For a thread of work that can wait: it runs only when nothing else
/// wants the processor (as the streamer's own workers do).
pub fn background_priority() {
    yield_to_rendering()
}

fn yield_to_rendering() {
    #[cfg(target_os = "linux")]
    {
        // (a thread may always lower its own priority)
        unsafe {
            let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
            libc::setpriority(libc::PRIO_PROCESS, tid, 10);
            // ... and ask to run only when nothing else wants the
            // processor. Merely lower in priority, a worker in the
            // middle of its turn kept the drawing thread waiting when
            // that woke from its wait for the GPU: the slowest frame in
            // a hundred of a flight with no window was 4.8 ms, and is
            // 4.5 so. (LV_NO_SCHED_IDLE: as it was.)
            if std::env::var_os("LV_NO_SCHED_IDLE").is_none() {
                let param = libc::sched_param { sched_priority: 0 };
                libc::sched_setscheduler(0, libc::SCHED_IDLE, &param);
            }
        }
    }
}

impl Worker {
    fn run(&mut self) {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().saturating_sub(2).max(1))
            .unwrap_or(4);
        // Generation runs beside planning and selection (below), each on
        // threads of its own: work handed to a busy pool from outside
        // waits until the pool has nothing else to do.
        // (Of 14: six to plan. With three planning, the plan becomes what
        // everything waits for.)
        let plan_threads = (threads * 3 / 7).max(1);
        // ... and generation, which is what the streamer waits for at
        // speed, on all but four of the machine's threads: planning is
        // busy a tenth of the time, and its threads are otherwise idle.
        // (Of 16: twelve. Eight, one to a core, leave the second thread
        // of each unused: 9% slower over a fast flight, and a fifth more
        // of the screen still waiting for its detail when it ends.)
        let gen_threads = std::env::var("LV_GEN_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or((threads + 2).saturating_sub(4).max(1));
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(plan_threads)
            .thread_name(|i| format!("lod-plan-{i}"))
            .start_handler(|_| yield_to_rendering())
            .build()
            .expect("stream pool");
        let gen_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(gen_threads)
            .thread_name(|i| format!("lod-gen-{i}"))
            .start_handler(|_| yield_to_rendering())
            .build()
            .expect("stream pool");
        // What a pass changed is packed for the render thread on a thread
        // of its own, in the order it was applied: a tenth of this
        // thread's time at speed, and nothing here waits for it.
        let (pack_tx, pack_rx) = std::sync::mpsc::channel::<Packing>();
        self.pack_tx = Some(pack_tx);
        let packer_shared = self.shared.clone();
        let packer = std::thread::Builder::new()
            .name("lod-pack".into())
            .spawn(move || {
                for (writes, corners, tops, nearest, rebuilt, refined, additions) in pack_rx {
                    let t0 = std::time::Instant::now();
                    let mut packer = Packer { whole: corners.is_some(), ..Default::default() };
                    packer.batch(&writes, additions);
                    // (what stands higher than anything before it is
                    // somewhere among these packets: said with the first,
                    // so that it is known no later than it is drawn)
                    if let (Some(first), Some(tops)) = (packer.done.first_mut(), tops) {
                        first.tops = Some(tops);
                    }
                    for p in &mut packer.done {
                        p.nearest = nearest;
                        // Split uploads can span several frames. Keep the
                        // bounds active through the final node write.
                        p.rebuilt = rebuilt;
                        if let Some((bounds, eye, radius)) = refined {
                            p.refined = Some(bounds);
                            p.refinement_clearance = Some((eye, radius));
                        }
                    }
                    if let Some(corners) = corners {
                        // A shift's writes and new window corners take effect together.
                        if packer.done.len() != 1 {
                            log::error!("a shift's writes came to {} packets, not one", packer.done.len());
                        }
                        if let Some(last) = packer.done.last_mut() {
                            last.corners = Some(corners);
                        }
                    }
                    let bytes: usize = packer.done.iter().map(|p| p.blob.len()).sum();
                    let st = &packer_shared.stats;
                    st.queued_bytes.fetch_add(bytes, Ordering::Relaxed);
                    packer_shared.queue.lock().unwrap().extend(packer.done);
                    packer_shared.packing.fetch_sub(1, Ordering::Relaxed);
                    st.pack_us.fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
                }
            })
            .expect("spawn pack thread");
        self.say_room();
        if !self.initial.is_empty() && self.trees.iter().any(|t| t.source.keeps_from() != i64::MAX) {
            // Do this on the background worker at the original camera,
            // before accepting any changes or window shifts.
            self.plan_all = true;
            self.plan(self.last_cam, &pool);
            self.checked_all = self.pending.is_empty() && self.pending_coarsen.count == 0;
        } else {
            self.initial.clear();
        }
        // the batch being generated, if any
        // (with it: what it was cut for - where the camera was - and its
        // tasks' keys, which leave `flying` when it has been taken in)
        type Flight = (std::sync::mpsc::Receiver<Vec<(Task, Option<BNode>)>>, [f64; 3], Vec<Key>, u64);
        let mut landing: Option<Flight> = None;
        let nap = std::time::Duration::from_millis(2);
        let check_plans = std::env::var_os("LV_PLAN_CHECK").is_some();
        let lookahead = std::env::var("LV_LOOKAHEAD")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(LOOKAHEAD_S);
        while !self.shared.stop.load(Ordering::Relaxed) {
            if self.shared.paused.load(Ordering::Relaxed) {
                if let Some((rx, built_for, keys, id)) = landing.take() {
                    if let Ok(results) = rx.recv() {
                        self.land(results, self.last_cam, built_for, id);
                    }
                    for k in &keys {
                        self.flying.remove(k);
                    }
                    self.edit_boxes.retain(|b| b.0 > id + 1);
                }
                std::thread::sleep(nap);
                continue;
            }
            let (eye, angle, cam_gen) = {
                let c = self.shared.camera.lock().unwrap();
                (c.position, c.gen_angle, self.shared.cam_gen.load(Ordering::Relaxed))
            };
            let Some(eye) = eye else {
                std::thread::sleep(nap);
                continue;
            };
            // everything below works for where the camera is about to be
            let v = self.shared.motion.lock().unwrap().felt();
            let travelling = v.iter().map(|a| a * a).sum::<f64>() > 4.0; // (2 m/s)
            let cam = {
                let ahead = [0, 1, 2].map(|i| v[i] * lookahead);
                let len = ahead.iter().map(|a| a * a).sum::<f64>().sqrt();
                let k = if len > LOOKAHEAD_MAX_M { LOOKAHEAD_MAX_M / len } else { 1.0 };
                [0, 1, 2].map(|i| eye[i] + ahead[i] * k)
            };
            // what has changed in the world since the last pass
            let edits = std::mem::take(&mut *self.shared.edits.lock().unwrap());
            if !edits.is_empty() {
                self.changed(&edits, eye);
            }
            if self.shared.stats.queued_bytes.load(Ordering::Relaxed) > QUEUE_HIGH_WATER {
                std::thread::sleep(nap);
                continue;
            }
            // A window to move? Then nothing may be in flight: a batch is
            // made of regions by their place in a tree, and its results
            // would land a shift cell from where they were cut. The one
            // being generated is waited for and taken in first - into the
            // tree as it was sent off for - and the window is moved
            // between that and the next.
            // A batch's empty probes and new nodes also describe the
            // angle it was built at. Land it under that same angle.
            let shift = self.shift_wanted(eye);
            if shift.is_some() || angle.to_bits() != self.gen_angle.to_bits() {
                if let Some((rx, built_for, keys, id)) = landing.take() {
                    if let Ok(results) = rx.recv() {
                        self.land(results, cam, built_for, id);
                    }
                    for k in &keys {
                        self.flying.remove(k);
                    }
                }
                // (no batch is out that was made of the world as it was
                // before a change to it)
                self.edit_boxes.clear();
                // A drag can have supplied a later size as we waited.
                let latest = self.shared.camera.lock().unwrap().gen_angle;
                if latest.to_bits() != self.gen_angle.to_bits() {
                    self.change_angle(latest);
                }
                if let Some((tree, by)) = shift {
                    self.shift(tree, by, cam);
                }
                self.shared.idle.store(false, Ordering::Relaxed);
                continue;
            }
            let t0 = std::time::Instant::now();
            self.plan(cam, &pool);
            if check_plans && self.stalled_at.is_none() {
                // (diagnostic) whatever a plan from scratch adds, the
                // incremental plan missed. A full pool can already know
                // about a mixed leaf it cannot replace. Rechecking it
                // every pass would keep the worker busy indefinitely.
                self.plan_all = true;
                self.plan(cam, &pool);
            }
            let t1 = std::time::Instant::now();
            let batch = self.select(cam, eye, travelling, &pool);
            let t2 = std::time::Instant::now();
            let us = |a: std::time::Instant, b: std::time::Instant| (b - a).as_micros() as u64;
            self.shared.stats.plan_us.fetch_add(us(t0, t1), Ordering::Relaxed);
            self.shared.stats.select_us.fetch_add(us(t1, t2), Ordering::Relaxed);
            self.shared
                .stats
                .pending
                .store(self.pending.len() + self.pending_coarsen.count, Ordering::Relaxed);
            // The batch sent off a pass ago was generated while this one
            // was planned and selected: it is taken in, and this one sent
            // off - in which order, depends on whether the camera travels.
            //
            // Taking a batch in is this thread's work alone, and the
            // generation threads stand idle through it: two fifths of a
            // pass. With the camera at rest - after a jump, or a stop -
            // all that matters is when the last block is there, so this
            // batch is sent off first and generated while that one is
            // taken in: a jump of 316 m is settled in 3.3 s, where it
            // took 4.4. But both then go slower for sharing the machine
            // (twelve threads generating on eight cores, and this one),
            // and what a moving camera waits for is the block it needs
            // next, not the last: at 195 m/s the coarsest block still
            // waiting showed cells of 2.6 pixels so, against 2.0 with the
            // batch taken in first and the machine to itself. So in
            // flight that is the order. (Never sent off while the one
            // before is still being generated: two batches in the pool
            // at once share it, and the earlier - the more urgent - is
            // the later for it. 2.9 pixels.)
            //
            // (Measured again 2026-12-08 by what shows in the moving
            // picture, tools/measure/lod_lag_moving.sh, sent off first
            // against taken in first: at 180 m/s 1.8-2.2% of the frame
            // behind against 1.2-1.5%, three pairs; at 230 m/s 4.1%
            // against 5.5%; at 300 m/s 4.8-7.0% against 7.4-8.0%, three
            // pairs. As many blocks are refined either way, 1.7 million
            // in ten seconds; sent off first there are a seventh more
            // passes and a quarter more coarsening. Better only where the
            // streamer is furthest behind, worse where it nearly keeps
            // up: the order stays.)
            let arrived = landing.take().map(|(rx, built_for, keys, id)| (rx.recv().ok(), built_for, keys, id));
            let mut next = None;
            let mut batch = Some(batch).filter(|b| !b.is_empty());
            if !travelling {
                next = batch.take().map(|b| self.send_off(b, cam, &gen_pool));
            }
            let mut landed = false;
            if let Some((results, built_for, keys, id)) = arrived {
                if let Some(results) = results {
                    self.land(results, cam, built_for, id);
                    landed = true;
                }
                // At rest the next batch is already in flight. Its
                // keys must survive until that batch lands.
                for k in &keys {
                    self.flying.remove(k);
                }
                // (every batch sent before this one has arrived too)
                self.edit_boxes.retain(|b| b.0 > id + 1);
            } else if next.is_none() {
                // nothing in flight at all
                self.edit_boxes.clear();
            }
            if let Some(b) = batch.take() {
                next = Some(self.send_off(b, cam, &gen_pool));
            }
            let Some(next) = next else {
                if landed {
                    // what arrived may want more: look again before
                    // calling anything settled
                    continue;
                }
                if !self.checked_all && self.last_walk.elapsed() > PLAN_CHECK_REST {
                    // Nothing left to do, and the camera is still - or so
                    // the incremental planning says. Plan everything from
                    // scratch once: it should find nothing.
                    self.checked_all = true;
                    self.plan_all = true;
                    continue;
                }
                if !self.checked_all {
                    std::thread::sleep(nap);
                    continue;
                }
                self.shared.planned_gen.store(cam_gen, Ordering::Relaxed);
                self.shared.idle.store(true, Ordering::Relaxed);
                std::thread::sleep(nap);
                continue;
            };
            self.shared.idle.store(false, Ordering::Relaxed);
            landing = Some(next);
        }
        self.pack_tx = None;
        let _ = packer.join();
    }

    /// Send a batch off to be generated in the background, and say how
    /// to take it in: where its results will arrive, where the camera
    /// was when it was cut, and its tasks' keys (in `flying` from now
    /// until it has been taken in).
    fn send_off(
        &mut self,
        batch: Vec<Task>,
        cam: [f64; 3],
        gen_pool: &rayon::ThreadPool,
    ) -> (std::sync::mpsc::Receiver<Vec<(Task, Option<BNode>)>>, [f64; 3], Vec<Key>, u64) {
        let id = self.sends;
        self.sends += 1;
        // (diagnostic, LV_WATCH="tree,x,y,z" in the tree's units: every
        // task sent off for a block that point is in, or that is in the
        // block of 4096 about it - who made a place what it is)
        if let Some((wt, wp)) = watched() {
            for t in &batch {
                let about = wp.map(|v| v.div_euclid(4096) * 4096);
                let holds = (0..3).all(|a| wp[a] >= t.key.origin[a] && wp[a] < t.key.origin[a] + t.key.size);
                let within = t.key.size <= 4096 && (0..3).all(|a| t.key.origin[a] >= about[a] && t.key.origin[a] < about[a] + 4096);
                if t.key.tree == wt && (holds || within) {
                    let anchor = self.trees[wt as usize].anchor(cam);
                    log::info!(
                        "watched: batch {id}, the camera at {:.1?}: {t:?}, {:.1} units off ({})",
                        cam,
                        aabb_dist(&anchor, t.key.origin, t.key.size),
                        if holds { "holds the point" } else { "beside it" },
                    );
                }
            }
        }
        let keys: Vec<Key> = batch.iter().map(|t| t.key).collect();
        self.flying.extend(batch.iter().map(|t| (t.key, *t)));
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let (trees, reg, ga) = (self.trees.clone(), self.registry.clone(), self.gen_angle);
        let shared = self.shared.clone();
        let slots = self.slots.clone();
        gen_pool.spawn(move || {
            use rayon::prelude::*;
            let t0 = std::time::Instant::now();
            let (trees, reg): (&[TreeDesc], &MaterialRegistry) = (&trees, &reg);
            // A stack of blocks in the same column often needs just
            // one surface query. Give the generation workers neighbouring
            // tasks together after priority selection. Process small
            // blocks before their ancestors within this batch.
            let mut batch = batch;
            batch.sort_unstable_by_key(|t| {
                let [x, y, z] = t.key.origin;
                (t.key.tree, t.key.size, z, x, y)
            });
            let params: Vec<_> = trees.iter().map(|tree| BuildParams {
                depth: tree.depth,
                anchor_vox: tree.anchor(cam),
                gen_angle: ga,
                prefabs: tree.prefabs.clone(),
            }).collect();
            // Allocate the result array once. Splitting between vertical
            // runs keeps each column local without serialising a whole
            // sibling mask on one thread. Workers fill disjoint slots,
            // so landing still sees the same child-before-ancestor order.
            let mut results = Vec::with_capacity(batch.iter().map(Task::blocks).sum());
            for task in batch {
                task.expand(&mut results);
            }
            results.par_chunk_by_mut(|a, b| a.0.same_column(&b.0)).for_each(|column| {
                for (task, result) in column {
                    let i = task.key.tree as usize;
                    let source = trees[i].source.as_ref();
                    let key = task.key;
                    *result = match task.kind {
                        Kind::RefineKids => unreachable!(),
                        Kind::Refine => subdivide(source, &params[i], reg, key.origin, key.size, task.levels, None),
                        Kind::Coarsen => sample_cut(source, reg, key.origin, key.size),
                        Kind::Probe | Kind::Rebuild => slots.build(task, source, &params[i], reg),
                    };
                }
            });
            shared.stats.gen_us.fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
            let _ = tx.send(results);
        });
        (rx, cam, keys, id)
    }

    /// The content of these boxes has changed: queue what the trees hold
    /// of them to be built again, and take in nothing that touches them
    /// from a batch already sent off.
    fn changed(&mut self, edits: &[(u8, [i64; 3], [i64; 3])], eye: [f64; 3]) {
        let shared = self.shared.clone();
        let nodes = shared.nodes.read().unwrap();
        let mut keys = Vec::new();
        for &(tree, lo, hi) in edits {
            let Some(desc) = self.trees.get(tree as usize) else { continue };
            // (said in the world's coordinates: the tree's are those less
            // its corner, as it is now. A shift between this and the
            // builds it queues carries them with the tree: `shift`.)
            let c = self.corners[tree as usize];
            let (lo, hi) = ([0, 1, 2].map(|a| lo[a] - c[a]), [0, 1, 2].map(|a| hi[a] - c[a]));
            self.edit_boxes.push((self.sends, tree, lo, hi));
            self.slots.invalidate(tree, desc.size(), lo, hi);
            keys.clear();
            touched_by(&nodes, &self.links, desc.root, desc.size(), lo, hi, &mut keys);
            let anchor = desc.anchor(eye);
            for &(origin, size) in &keys {
                // The pending map discards enqueue order. Score edits in
                // metres across both trees, ahead of window slabs (1e30).
                let metres = aabb_dist(&anchor, origin, size) / desc.units_per_m;
                let prio = (1e38 / (1.0 + metres.ln_1p())) as f32;
                let key = Key { tree, origin, size };
                self.pending_coarsen.remove(key);
                self.pending.insert(
                    key,
                    Task { key, kind: Kind::Rebuild, prio, levels: u32::MAX, cell: 0.0, kids: 0, probes: 0 },
                );
                self.fresh.push(key);
            }
        }
        // (nothing else is to be planned for it: what the tree wants of
        // these regions at this distance the builds themselves decide)
    }

    /// The window to move now, if there is one: a shift that was asked
    /// for (`Streamer::shift`), else a tree that follows the camera and
    /// has it where [`follow_by`] moves a window - by as many whole
    /// cells as that says (one, for a camera that flies; all of them at
    /// once for one that has jumped).
    fn shift_wanted(&mut self, eye: [f64; 3]) -> Option<(usize, [i32; 3])> {
        if let Some((tree, by)) = self.shared.shifts.lock().unwrap().pop_front() {
            return Some((tree as usize, by));
        }
        if self.shift_refused.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(1)) {
            return None;
        }
        for (ti, tree) in self.trees.iter().enumerate() {
            if tree.depth < 2 || !self.shared.follow[ti].load(Ordering::Relaxed) {
                continue;
            }
            let by = follow_by(tree.anchor(eye), tree.size(), tree.units_per_m);
            if by != [0; 3] {
                return Some((ti, by));
            }
        }
        None
    }

    /// Move tree `ti`'s window `by` whole shift cells on each axis: the
    /// tree holds the same world as before, `by` cells further on.
    /// Nothing may be in flight (`run` sees to it). False, and nothing
    /// done, if there was no room for it.
    ///
    /// A shift cell is a sixteenth of the root a side, which is the
    /// third level of the tree: the root's children's children, 4,096
    /// slots. Below that level a subtree does not know where it is - a
    /// node is a mask and the address of its children, and they follow
    /// it - so moving the window moves nothing but which slot of the
    /// top each third-level subtree hangs in:
    ///
    /// - The root and its children are written again. Each third-level
    ///   record that stays (16 bytes and its normal) is copied to the
    ///   slot `by` cells back from where it was, into blocks newly
    ///   taken; what hangs below it is where it was, untouched and not
    ///   sent to the GPU again. The root keeps its address: who draws
    ///   the tree finds it where it always was.
    /// - What has no slot to go to has left the window: its nodes and
    ///   materials are given back.
    /// - What has come into the window, a slab `by` cells thick, is not
    ///   in the tree until it has been built: each of its third-level
    ///   slots is queued to be built from the source by the rule a fresh
    ///   build goes by, as a region whose content has changed is
    ///   (`Kind::Rebuild`), the nearest the camera first. So is
    ///   everything a second-level child held that was no interior node
    ///   - one block: a material through and through - since there are
    ///   no third-level records of it to carry. (Splitting such a block
    ///   into 64 of itself would do for the first kind and not for one
    ///   that was sampled; in a tree whose window is refined far below
    ///   its third level neither is met but in a world made for it, and
    ///   one path that is right for both is the one a change takes.)
    /// - The writes are one packet, which carries the trees' corners:
    ///   the bytes are the tree at the new corner and at no other.
    ///
    /// What the planner holds by a block's place is of the tree as it
    /// lay, and goes: what waits to be refined or made coarse, what was
    /// to be looked at again, what rays met too coarse, the sources'
    /// answers about empty slots. The next plan is of everything, from
    /// scratch, and finds all of that again (half a second of this
    /// thread for the detailed tree, once in four kilometres of travel;
    /// moving the keys instead is a saving for later).
    ///
    /// Three things are not found again by any plan, because the tree
    /// does not show them, and so are carried - each a region's place,
    /// moved `by` cells, or dropped where that is out of the window:
    /// regions still to be built again for a change to the world or for
    /// an earlier shift (a camera that jumps moves a window twice before
    /// anything is built); empty slots still to be looked into because
    /// something came up against their faces or their last content
    /// vanished (`Kind::Probe`); and the slots a coarsening emptied
    /// (`emptied`) - without those a camera that crossed a cell's line
    /// and came back would find a peak without its top, as it did
    /// before they were kept. A place of the tree's top two levels is
    /// carried as the shift cells it covers, built again with the slab.
    fn shift(&mut self, ti: usize, by: [i32; 3], cam: [f64; 3]) -> bool {
        let t0 = std::time::Instant::now();
        let (root, size, depth) = {
            let t = &self.trees[ti];
            (t.root, t.size(), t.depth)
        };
        if depth < 2 || by == [0; 3] {
            return false;
        }
        let cell = size / 16;
        let by = by.map(|b| b as i64);
        let shared = self.shared.clone();
        let mut nodes = shared.nodes.write().unwrap();
        let links = self.links.clone();
        // a third-level slot by its place in the top (cells from the corner)
        let slot = |c: [i64; 3]| (c[0] + 16 * c[1] + 256 * c[2]) as usize;
        let cell_of = |i: usize| [(i & 15) as i64, ((i >> 4) & 15) as i64, (i >> 8) as i64];
        let inside = |c: [i64; 3]| c.iter().all(|v| (0..16).contains(v));
        // the 64 third-level slots of second-level slot `b`, in bit order
        let cells_of = |b: usize| {
            let c2 = [(b & 3) as i64 * 4, ((b >> 2) & 3) as i64 * 4, (b >> 4) as i64 * 4];
            (0..64usize).map(move |k| [c2[0] + (k & 3) as i64, c2[1] + ((k >> 2) & 3) as i64, c2[2] + (k >> 4) as i64])
        };

        // What the top holds now. For each third-level slot: where its
        // record is, if it has one; or that it is part of a block larger
        // than itself, which has no record to carry.
        let old_root = nodes[root as usize];
        let mut have: Vec<Option<u32>> = vec![None; 4096];
        let mut in_block = vec![false; 4096];
        // (the top's own blocks, to give back: the root's children and
        // theirs - and what goes with what cannot be carried)
        let mut old_top: Vec<(u32, usize)> = Vec::new();
        let (mut gone_nodes, mut gone_mats) = (Vec::new(), Vec::new());
        if is_inner(&old_root) && !is_link(&old_root, &links) {
            let rmask = mask_of(&old_root);
            old_top.push((old_root.base, rmask.count_ones() as usize));
            for b in (0..64usize).filter(|b| rmask >> b & 1 == 1) {
                let i2 = old_root.base + (rmask & ((1u64 << b) - 1)).count_ones();
                let n2 = nodes[i2 as usize];
                if is_inner(&n2) && !is_link(&n2, &links) {
                    let m2 = mask_of(&n2);
                    old_top.push((n2.base, m2.count_ones() as usize));
                    for (k, c) in cells_of(b).enumerate().filter(|(k, _)| m2 >> k & 1 == 1) {
                        have[slot(c)] = Some(n2.base + (m2 & ((1u64 << k) - 1)).count_ones());
                    }
                } else {
                    for c in cells_of(b) {
                        in_block[slot(c)] = true;
                    }
                    self.collect(&nodes, &links, i2, &mut gone_nodes, &mut gone_mats);
                }
            }
        } else {
            // (a tree that is one block)
            in_block.fill(true);
            self.collect(&nodes, &links, root, &mut gone_nodes, &mut gone_mats);
        }
        // The top as it will be. For each third-level slot: the record
        // that comes to it, if one does; and whether it is to be built
        // again - it has come into the window, or was part of a block.
        let mut carried: Vec<Option<u32>> = vec![None; 4096];
        let mut again = vec![false; 4096];
        for i in 0..4096 {
            let c = cell_of(i);
            let from = [c[0] + by[0], c[1] + by[1], c[2] + by[2]];
            if !inside(from) || in_block[slot(from)] {
                again[i] = true;
            } else {
                carried[i] = have[slot(from)];
            }
        }
        // Room for it first, before anything is given back: a block is
        // never written where the one it replaces lies (see the module's
        // notes - though this is one packet, and would survive it).
        // Each block as near as may be to where its records hung.
        struct Second {
            bit: usize,
            base: u32,
            mask: u64,
            from: Vec<u32>,
        }
        let mut seconds: Vec<Second> = Vec::new();
        let mut taken: Vec<(u32, usize)> = Vec::new();
        let mut room = true;
        for b in 0..64usize {
            let (mut mask, mut from) = (0u64, Vec::new());
            for (k, c) in cells_of(b).enumerate() {
                if let Some(i) = carried[slot(c)] {
                    mask |= 1u64 << k;
                    from.push(i);
                }
            }
            if mask == 0 {
                continue;
            }
            let Some(base) = self.node_alloc.alloc(from.len(), from[0]) else {
                room = false;
                break;
            };
            taken.push((base, from.len()));
            seconds.push(Second { bit: b, base, mask, from });
        }
        let mut root_base = 0;
        if room && !seconds.is_empty() {
            match self.node_alloc.alloc(seconds.len(), if old_top.is_empty() { root } else { old_root.base }) {
                Some(base) => {
                    taken.push((base, seconds.len()));
                    root_base = base;
                }
                None => room = false,
            }
        }
        if !room {
            for (o, n) in taken {
                self.node_alloc.free(o, n);
            }
            shared.stats.out_of_space.fetch_add(1, Ordering::Relaxed);
            self.shift_refused = Some(std::time::Instant::now());
            log::warn!("no room to move tree {ti}'s window: left where it is");
            return false;
        }
        let mut writes = Vec::new();
        let mut rmask = 0u64;
        for (rank, s) in seconds.iter().enumerate() {
            let (base, n) = (s.base as usize, s.from.len());
            for (i, &f) in s.from.iter().enumerate() {
                nodes[base + i] = nodes[f as usize];
                self.normals[base + i] = self.normals[f as usize];
            }
            let (meta, normal) = summed(&nodes[base..base + n], &self.normals[base..base + n], s.mask);
            let at = root_base as usize + rank;
            nodes[at] = GpuNode { mask: [s.mask as u32, (s.mask >> 32) as u32], base: s.base, meta };
            self.normals[at] = normal;
            rmask |= 1u64 << s.bit;
            self.push_block(&nodes, s.base, n, &mut writes);
        }
        if seconds.is_empty() {
            // (nothing stays: a root with no children, as when the last
            // of them is made coarse to nothing - `apply`)
            nodes[root as usize] = GpuNode { mask: [0, 0], base: 0, meta: old_root.meta & 0x00FF_FFFF };
        } else {
            let (b, n) = (root_base as usize, seconds.len());
            let (meta, normal) = summed(&nodes[b..b + n], &self.normals[b..b + n], rmask);
            nodes[root as usize] = GpuNode { mask: [rmask as u32, (rmask >> 32) as u32], base: root_base, meta };
            self.normals[root as usize] = normal;
            self.push_block(&nodes, root_base, n, &mut writes);
        }
        // the link: the root, where it always was
        self.push_block(&nodes, root, 1, &mut writes);
        // What has left: everything below the records with no slot to go
        // to. (Their own 16 bytes were in the old top's blocks.)
        for i in 0..4096 {
            let c = cell_of(i);
            if let (Some(idx), false) = (have[i], inside([c[0] - by[0], c[1] - by[1], c[2] - by[2]])) {
                self.collect(&nodes, &links, idx, &mut gone_nodes, &mut gone_mats);
            }
        }
        for (o, n) in old_top.into_iter().chain(gone_nodes) {
            self.node_alloc.free(o, n);
        }
        for (o, n) in gone_mats {
            self.mat_alloc.free(o, n);
        }
        // The tree is at its new corner from here: its source is asked
        // that much further on, and the world's origin is that much
        // further back.
        let corner = [0, 1, 2].map(|a| self.corners[ti][a] + by[a] * cell);
        self.corners[ti] = corner;
        for a in 0..3 {
            shared.corners[ti][a].store(corner[a], Ordering::Relaxed);
        }
        self.trees = Arc::new(
            self.trees
                .iter()
                .enumerate()
                .map(|(i, t)| TreeDesc {
                    root: t.root,
                    depth: t.depth,
                    source: if i == ti { Arc::new(Windowed::new(self.content[i].clone(), corner)) } else { t.source.clone() },
                    corner: if i == ti { corner } else { t.corner },
                    units_per_m: t.units_per_m,
                    offset: if i == ti { [0, 1, 2].map(|a| self.offsets[i][a] - corner[a] as f64) } else { t.offset },
                    prefabs: t.prefabs.clone(),
                })
                .collect(),
        );
        // (A second-level child whose 64 records have all come to it
        // solid is one solid block, as the builder has it and as the
        // streamer makes it wherever something lands: `merge_up` looks,
        // and does nothing for any other.)
        for s in seconds.iter().filter(|s| s.mask == u64::MAX) {
            let c = cells_of(s.bit).next().unwrap();
            let key = Key { tree: ti as u8, origin: c.map(|v| v * cell), size: cell };
            self.merge_up(&mut nodes, key, cam, &mut writes);
        }

        // The planner's books. Other trees' are as good as they were.
        let t = ti as u8;
        let moved = |o: [i64; 3], s: i64| {
            let n = [0, 1, 2].map(|a| o[a] - by[a] * cell);
            (0..3).all(|a| n[a] >= 0 && n[a] + s <= size).then_some(n)
        };
        let mut owed: Vec<Task> = Vec::new();
        self.pending.retain(|k, task| {
            if k.tree == t && matches!(task.kind, Kind::Probe | Kind::Rebuild) {
                owed.push(*task);
            }
            k.tree != t
        });
        self.pending_coarsen.forget(t);
        self.shortlist.retain(|k| k.tree != t);
        self.fresh.retain(|k| k.tree != t);
        self.recheck.retain(|k| k.tree != t);
        self.recheck_moved.retain(|(k, _)| k.tree != t);
        self.rebuild.retain(|k| k.tree != t);
        self.slots = SlotCache::new();
        // (What rays met too coarse and has been made keys of, was met
        // in the tree as it lay: an order of work, and found again from
        // the next frames' rays. What is still on its way - from frames
        // drawn before this shift's packet is - says the corner it was
        // drawn at, and is put where it is when it is taken:
        // `set_seen`.)
        self.seen = [SlotMap::default(), SlotMap::default()];
        self.was_behind = false;
        // (LV_SHIFT_FORGETS: the slots a coarsening emptied dropped with
        // the rest, to see what they are kept for)
        let forgets = std::env::var_os("LV_SHIFT_FORGETS").is_some();
        for (k, m) in std::mem::take(&mut self.emptied) {
            if k.tree != t {
                self.emptied.insert(k, m);
            } else if let Some(origin) = moved(k.origin, k.size).filter(|_| k.size <= cell && !forgets) {
                self.emptied.insert(Key { tree: t, origin, size: k.size }, m);
            }
        }
        for (k, with) in std::mem::take(&mut self.looked) {
            if k.tree != t {
                self.looked.insert(k, with);
            } else if let Some(origin) = moved(k.origin, k.size).filter(|_| k.size * 4 <= cell && !forgets) {
                self.looked.insert(Key { tree: t, origin, size: k.size }, with);
            }
        }
        for task in owed {
            let k = task.key;
            if k.size < cell {
                if let Some(origin) = moved(k.origin, k.size) {
                    let key = Key { tree: t, origin, size: k.size };
                    self.pending.insert(key, Task { key, ..task });
                    self.fresh.push(key);
                }
                continue;
            }
            // a shift cell or more: the cells of it that stay
            let (c0, n) = (k.origin.map(|o| o.div_euclid(cell)), k.size / cell);
            for z in 0..n {
                for y in 0..n {
                    for x in 0..n {
                        let c = [c0[0] + x - by[0], c0[1] + y - by[1], c0[2] + z - by[2]];
                        if inside(c) {
                            again[slot(c)] = true;
                        }
                    }
                }
            }
        }
        // What is to be built: each such slot of a second-level child
        // that is there, by itself; where there is no child (nothing
        // came to it) or it is one block, the child's whole place - a
        // region to build is a node of the tree or exactly an empty
        // slot of one (`select`). Ahead of all other work but a change
        // to the world, the nearest first.
        let anchor = self.trees[ti].anchor(cam);
        let rnode = nodes[root as usize];
        let rmask = mask_of(&rnode);
        let mut queued = 0u64;
        let mut queue = |origin: [i64; 3], size: i64, pending: &mut KeyMap, fresh: &mut Vec<Key>| {
            let key = Key { tree: t, origin, size };
            let prio = (1e30 / (1.0 + aabb_dist(&anchor, origin, size))) as f32;
            pending.insert(key, Task { key, kind: Kind::Rebuild, prio, levels: u32::MAX, cell: 0.0, kids: 0, probes: 0 });
            fresh.push(key);
            queued += 1;
        };
        for b in 0..64usize {
            let wanted: Vec<[i64; 3]> = cells_of(b).filter(|&c| again[slot(c)]).collect();
            if wanted.is_empty() {
                continue;
            }
            let there = rmask >> b & 1 == 1
                && is_inner(&nodes[(rnode.base + (rmask & ((1u64 << b) - 1)).count_ones()) as usize]);
            if there {
                for c in wanted {
                    queue(c.map(|v| v * cell), cell, &mut self.pending, &mut self.fresh);
                }
            } else {
                let c = cells_of(b).next().unwrap();
                queue(c.map(|v| v * cell), cell * 4, &mut self.pending, &mut self.fresh);
            }
        }
        drop(nodes);
        self.plan_all = true;
        self.checked_all = false;
        self.reconfigured = true;
        self.shift_refused = None;

        let bytes: usize = writes.iter().map(|w| w.data.len()).sum();
        self.shared.packing.fetch_add(1, Ordering::Relaxed);
        if let Some(tx) = &self.pack_tx {
            let _ = tx.send((writes, Some(self.corners.clone()), None, 0.0, None, None, Vec::new()));
        }
        self.say_room();
        let us = t0.elapsed().as_micros() as u64;
        let st = &self.shared.stats;
        st.shifts.fetch_add(1, Ordering::Relaxed);
        st.shift_us.fetch_add(us, Ordering::Relaxed);
        st.shift_worst_us.fetch_max(us, Ordering::Relaxed);
        st.shift_queued.fetch_add(queued, Ordering::Relaxed);
        st.shift_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
        log::debug!(
            "tree {ti}'s window moved {by:?} cells to {corner:?} in {:.2} ms: {queued} regions to build, {bytes} bytes",
            us as f64 / 1e3
        );
        true
    }

    fn change_angle(&mut self, angle: f64) {
        debug_assert!(self.flying.is_empty());
        self.gen_angle = angle;
        self.stalled_at = None;
        // A full walk below replaces the entire old LOD plan. Keep
        // edits, shifted slabs and probes joining an existing surface.
        // Cached empty slots remain sound: uniform masks record actual
        // cell sizes and each mixed cut stores both anchor and angle.
        self.pending.retain(|_, task| !task.detail());
        self.pending_coarsen = Coarsening::default();
        self.shortlist.clear();
        self.fresh.clear();
        self.recheck.clear();
        self.recheck_moved.clear();
        self.plan_all = true;
        self.checked_all = false;
        self.reconfigured = true;
    }

    fn low(&self, margin: usize) -> bool {
        self.node_alloc.low(margin) || self.mat_alloc.units.low(margin)
    }

    // First return the extra detail kept behind a moving camera. This
    // preserves the same sampling angle a fresh build would use. Only if
    // that proves insufficient, defer speculative splits. Actual edits,
    // window slabs, continuity probes and coarsening still go through.
    fn check_room(&mut self) {
        if self.stalled_at.is_some_and(|[nodes, mats]| {
            self.node_alloc.used < nodes || self.mat_alloc.units.used < mats
        }) {
            self.stalled_at = None;
        }
        let was_tight = self.hysteresis != self.normal_hysteresis;
        let tight = self.stalled_at.is_some() || self.low(if was_tight { 8 } else { 4 });
        let hysteresis = if tight { 1.0 } else { self.normal_hysteresis };
        let reserve = self.stalled_at.is_some() || self.low(if self.reserving { 2 } else { 1 });
        // Recompute the boundaries on a threshold change. In particular
        // retry deferred work even when new room came from a stationary
        // edit, with no camera movement to trigger planning.
        if self.hysteresis != hysteresis || (self.reserving && !reserve) {
            self.hysteresis = hysteresis;
            self.plan_all = true;
            self.reconfigured = true;
        }
        self.hold_for_edits(reserve);
    }

    fn hold_for_edits(&mut self, reserve: bool) {
        if self.reserving != reserve {
            self.reserving = reserve;
            self.shared.stats.constrained.store(reserve, Ordering::Relaxed);
        }
    }

    /// Take a generated batch into the tree, and queue what that changed
    /// for the GPU.
    fn land(&mut self, mut results: Vec<(Task, Option<BNode>)>, cam: [f64; 3], built_for: [f64; 3], batch: u64) {
        let t3 = std::time::Instant::now();
        let ga = self.gen_angle;
        let us = |a: std::time::Instant, b: std::time::Instant| (b - a).as_micros() as u64;
        // What is taken in was cut for where the camera was when the batch
        // was sent off, and the camera has travelled since - by the time
        // the planner next walks, a pass or two's worth: two metres at
        // 65 m/s, seventeen at 140. A block whose threshold lies inside
        // that stretch is never seen to cross it: the walk only looks at
        // what the camera's last step can have changed, and this block was
        // not there, or not like this, when the step was taken. It stayed
        // as coarse as it arrived until some other threshold swept over
        // it, a hundred metres out, at three pixels to the cell. So every
        // region taken in that has a threshold within the distance
        // travelled is handed to the planner to look at again, as far
        // back as that.
        let thresholds = lod_thresholds(ga, self.hysteresis);
        let mut writes = Vec::new();
        let shared = self.shared.clone();
        let failures = shared.stats.out_of_space.load(Ordering::Relaxed);
        // A full-start tree can occupy every node and material unit.
        // First collapse any subtrees whose new record stands alone,
        // freeing room for coarsenings that need a new material payload.
        if self.low(1) {
            results.sort_by_key(|(t, node)| {
                t.kind != Kind::Coarsen || !matches!(node,
                    Some(BNode::Homog { .. } | BNode::Shared { .. }
                        | BNode::Leaf { inline: Some(_), .. } | BNode::Leaf { mask: 0, .. }))
            });
        }
        let mut results = results.into_iter().peekable();
        // (does anything taken in stand higher than all that was before?)
        let mut higher = false;
        // (how near the camera does the nearest of it lie? - of the
        // detailed tree; anything of another tree is taken for near:
        // `Packet::nearest`)
        let mut rebuilt: Option<crate::place::VoxelBox> = None;
        let mut refined: Option<crate::place::VoxelBox> = None;
        let mut additions = Vec::new();
        let eye_in_near = self.trees[0].anchor(cam);
        let mut clearance = f64::MAX;
        let mut nearest = f64::MAX;
        // the tree is locked for a few dozen patches at a time, so a
        // reader (the renderer's clearance query) is never held off
        // for more than a fraction of a millisecond
        while results.peek().is_some() {
            let mut nodes = shared.nodes.write().unwrap();
            for (t, node) in results.by_ref().take(48) {
                // A single batch can consume the entire margin between
                // two planning passes. Stop at a whole subtree boundary.
                if t.detail() && self.low(1) {
                    // A later coarsening in this same batch could free
                    // enough space to resume at the next planning pass.
                    self.hold_for_edits(true);
                    continue;
                }
                // (made, perhaps, from the world as it was before a
                // change to it: see `edit_boxes`. Not what was built
                // again for a change: that is of the world as it was
                // after the change it was built for, which is newer than
                // what the tree holds, and each later change has queued
                // the same region to be built again after it. Left out
                // with the rest, a place that changed in every pass -
                // water running - was never taken in at all until it
                // stopped: every batch had a newer change behind it. A
                // poured ball of water hung in the air in the picture
                // while the simulation had it long since on the ground.)
                if t.kind != Kind::Rebuild
                    && self.edit_boxes.iter().any(|&(heard, tree, lo, hi)| {
                        heard > batch
                            && tree == t.key.tree
                            && (0..3).all(|a| t.key.origin[a] <= hi[a] && t.key.origin[a] + t.key.size > lo[a])
                    })
                {
                    continue;
                }
                // How high what is put where the tree had nothing, or
                // other content, reaches: whoever draws the trees cuts
                // its rays off above the highest of it, and was told
                // that height once, when the trees were built
                // (`Packet::tops`). A slab that a window's move brings
                // in may hold a higher mountain than the window did; so
                // may something built. (Detail made finer or coarser
                // where content was is under what was there, by the room
                // the drawer leaves over it.)
                if let (Some(n), Kind::Probe | Kind::Rebuild) = (&node, t.kind) {
                    let tree = t.key.tree as usize;
                    let top = self.corners[tree][1] + t.key.origin[1] + top_of(n, t.key.size);
                    if top > self.tops[tree] {
                        self.tops[tree] = top;
                        higher = true;
                    }
                }
                // where does the new content reach the edge of its region?
                let touched = match (&node, t.kind) {
                    (Some(n), Kind::Refine | Kind::Probe | Kind::Rebuild) => n.faces(),
                    _ => [false; 6],
                };
                let traced = trace_key().is_some_and(|k| {
                    k.tree == t.key.tree && {
                        let (a, b) = if k.size <= t.key.size { (k, t.key) } else { (t.key, k) };
                        (0..3).all(|i| a.origin[i] >= b.origin[i] && a.origin[i] + a.size <= b.origin[i] + b.size)
                    }
                });
                let what = match &node {
                    None => "nothing",
                    Some(BNode::Inner { .. }) => "inner",
                    Some(BNode::Leaf { .. }) => "leaf",
                    Some(BNode::Homog { .. }) => "homog",
                    Some(BNode::Shared { .. }) => "prefab link",
                };
                let written = writes.len();
                let (applied, added) = self.apply(&mut nodes, &t, node, &mut writes);
                // (Only what changed the tree: a region looked into and
                // found empty is no change, however near it is - and a
                // window's move has whole second-level places of sky
                // looked into, sixteen kilometres wide, that reach to
                // within sight of a camera six kilometres up.)
                if writes.len() > written {
                    let dist = if t.key.tree == 0 { aabb_dist(&eye_in_near, t.key.origin, t.key.size) } else { 0.0 };
                    nearest = nearest.min(dist);
                    // Keep far-field refinements and window shifts out of
                    // the working set of small, nearby silhouettes.
                    let detail = matches!(t.kind, Kind::Refine | Kind::Probe | Kind::RefineKids)
                        && dist <= 2048. && t.key.size <= 4096;
                    if t.key.tree == 0 && (t.kind == Kind::Rebuild || detail) {
                        let lo = [0, 1, 2].map(|a| t.key.origin[a] + self.corners[0][a]);
                        let b = crate::place::VoxelBox { lo, hi: lo.map(|v| v + t.key.size - 1) };
                        if detail {
                            clearance = clearance.min(dist);
                            if added != 0 {
                                // Refine writes the leaf link last, Probe the
                                // parent link. Normals follow each node write.
                                let link = writes[written..].iter().rposition(|w| w.target == Target::Nodes).unwrap();
                                additions.push((written + link, added_bounds(added, lo, t.key.size)));
                            }
                        }
                        let area = if detail { &mut refined } else { &mut rebuilt };
                        *area = Some(area.map_or(b, |prior| b.union(prior)));
                    }
                }
                if traced {
                    log::info!(
                        "trace: {:?} {:?} size {} levels {} -> {what}, applied {applied}",
                        t.kind, t.key.origin, t.key.size, t.levels
                    );
                }
                if !applied {
                    // (a look into an empty slot that found nothing - and
                    // was cut, by the rule that cuts every look at the
                    // slot's own distance, before the level it was sent
                    // to: `looked`)
                    let tree = &self.trees[t.key.tree as usize];
                    if t.kind == Kind::Probe && what == "nothing" && t.key.size < tree.size() {
                        let d = aabb_dist(&tree.anchor(built_for), t.key.origin, t.key.size);
                        // the cells the rule cuts at there: the largest
                        // power of four below d * ga, one at the least
                        let mut by_rule = 1i64;
                        while ((by_rule * 4) as f64) < d * ga && by_rule * 16 <= t.key.size {
                            by_rule *= 4;
                        }
                        // ... and the cells of the level it was sent to
                        let sent_to = ProbeCut::floor(&t);
                        let with = by_rule.max(sent_to);
                        let (parent, bit) = t.key.parent_slot();
                        if t.key.size >= 1024 || t.key.size / 4 >= tree.source.keeps_from() {
                            self.slots.remember_empty(t.key, tree.anchor(built_for), ga, sent_to);
                        }
                        let known = self.emptied.get(&parent).is_some_and(|m| m & bit != 0);
                        if with <= 1 || tree.source.kept_empty(t.key.origin, t.key.size) {
                            // (looked into to the voxel: there is nothing
                            // finer to ask. Or the source says it keeps
                            // what is here out of cells this size, and
                            // will be asked by that path. Either way it
                            // is no longer waited for here - left
                            // remembered with what it was looked into
                            // with before, it was asked for again by
                            // every plan from scratch, and by none other:
                            // 1,781 looks in a 200 km flight that the
                            // planner counted as its own misses.)
                            if known {
                                if let Some(m) = self.emptied.get_mut(&parent) {
                                    *m &= !bit;
                                }
                                self.looked.remove(&t.key);
                            }
                        } else if by_rule > sent_to || known {
                            // (... and it was cut for where the camera
                            // was when the look was sent off: if the
                            // camera has travelled since, the line the
                            // slot is waiting for may be behind it
                            // already, and the walk, which looks only at
                            // what the camera's last step can have
                            // changed, would not see it cross. Its node
                            // is handed to the planner to look at again,
                            // as far back as that - as what is taken in
                            // is, below.)
                            let (now, then) = (tree.anchor(cam), tree.anchor(built_for));
                            if now != then {
                                self.recheck_moved.push((parent, built_for));
                            }
                            // (the finest it has been looked into with: a
                            // look to a neighbour's level, coarser than
                            // one before it, tells nothing new - taken
                            // for what the slot was known at, it had the
                            // slot asked for again by the next plan from
                            // scratch and by none other)
                            let with = if known { with.min(self.looked.get(&t.key).copied().unwrap_or(t.key.size / 4)) } else { with };
                            self.remember_empty(t.key, with);
                        }
                    }
                    continue;
                }
                self.merge_up(&mut nodes, t.key, cam, &mut writes);
                let tree = &self.trees[t.key.tree as usize];
                {
                    let (now, then) = (tree.anchor(cam), tree.anchor(built_for));
                    let travelled = (0..3).map(|a| (now[a] - then[a]).powi(2)).sum::<f64>().sqrt();
                    if travelled > 0.0 {
                        let size = t.key.size as f64;
                        let near = aabb_dist(&now, t.key.origin, t.key.size);
                        let far = near + size * 1.7321;
                        if thresholds
                            .iter()
                            .any(|&(d, s)| s <= size && near - travelled <= d && d <= far + travelled)
                        {
                            // (its parent: the walk examines a node's
                            // children, and the block itself is one)
                            let ps = (t.key.size * 4).min(tree.size());
                            self.recheck_moved.push((
                                Key {
                                    tree: t.key.tree,
                                    origin: t.key.origin.map(|o| o.div_euclid(ps) * ps),
                                    size: ps,
                                },
                                built_for,
                            ));
                        }
                    }
                }
                // The new content was cut by the LOD rule, or where its
                // levels ran out. Only in the second case can any of it
                // want refining again (a camera that jumped is several
                // levels behind): when the finest cell it could reach
                // is still a pixel or more at the block's near side.
                let finest = t.key.size as f64 / 4f64.powi(t.levels.min(24) as i32 + 1);
                let short = finest
                    >= aabb_dist(&tree.anchor(cam), t.key.origin, t.key.size) * ga * 0.999;
                match t.kind {
                    Kind::Refine => {
                        if short {
                            self.recheck.push(t.key);
                        }
                        shared.stats.refined.fetch_add(1, Ordering::Relaxed);
                    }
                    Kind::Coarsen => {
                        shared.stats.coarsened.fetch_add(1, Ordering::Relaxed);
                    }
                    Kind::Probe => {
                        if short {
                            self.recheck.push(t.key);
                        }
                        shared.stats.probed.fetch_add(1, Ordering::Relaxed);
                    }
                    Kind::Rebuild => {
                        shared.stats.rebuilt.fetch_add(1, Ordering::Relaxed);
                    }
                    Kind::RefineKids => unreachable!("built child by child"),
                }
                for (f, _) in touched.iter().enumerate().filter(|(_, &on)| on) {
                    let mut o = t.key.origin;
                    o[f / 2] += if f % 2 == 0 { -t.key.size } else { t.key.size };
                    // the empty slot (possibly a larger one) on that side
                    if let Some((_, _, so, ss, false)) =
                        locate_slot(&nodes, &self.links, tree.root, tree.size(), o, t.key.size)
                    {
                        // deep enough to reach the level just built
                        let extra = ((ss / t.key.size).trailing_zeros() / 2).min(2);
                        let key = Key {
                            tree: t.key.tree,
                            origin: so,
                            size: ss,
                        };
                        self.pending.entry(key).or_insert(Task {
                            key,
                            kind: Kind::Probe,
                            prio: t.prio,
                            levels: t.levels.saturating_add(extra),
                            cell: 0.0,
                            kids: 0,
                            probes: 0,
                        });
                        self.fresh.push(key);
                    }
                }
            }
        }
        // emptied regions: the outermost of each chain, built by the
        // full LOD rule, ahead of everything else
        let mut rebuild = std::mem::take(&mut self.rebuild);
        rebuild.sort_unstable_by_key(|k| std::cmp::Reverse(k.size));
        let mut kept: Vec<Key> = Vec::new();
        for key in rebuild {
            let inside_one = kept.iter().any(|k| {
                k.tree == key.tree
                    && (0..3).all(|a| {
                        key.origin[a] >= k.origin[a]
                            && key.origin[a] + key.size <= k.origin[a] + k.size
                    })
            });
            if !inside_one {
                kept.push(key);
                self.fresh.push(key);
                self.pending.insert(
                    key,
                    Task {
                        key,
                        kind: Kind::Probe,
                        prio: f32::MAX,
                        levels: u32::MAX,
                        cell: 0.0,
                        kids: 0,
                        probes: 0,
                    },
                );
            }
        }
        self.shared
            .stats
            .apply_us
            .fetch_add(us(t3, std::time::Instant::now()), Ordering::Relaxed);
        // A full verification walk would otherwise regenerate the same
        // oversized probe forever. Only stop speculative work after
        // draining the backlog and making no progress on this pass.
        if writes.is_empty() && self.pending.is_empty() && self.pending_coarsen.count == 0
            && shared.stats.out_of_space.load(Ordering::Relaxed) != failures
        {
            self.stalled_at = Some([self.node_alloc.used, self.mat_alloc.units.used]);
        }
        // (packed for the render thread elsewhere: see `run`)
        if !writes.is_empty() {
            self.shared.packing.fetch_add(1, Ordering::Relaxed);
            if let Some(tx) = &self.pack_tx {
                let nearest = if nearest == f64::MAX { 0.0 } else { nearest as f32 };
                let detail = refined.map(|bounds| (bounds, cam, clearance as f32));
                let _ = tx.send((writes, None, higher.then(|| self.tops.clone()), nearest, rebuilt, detail, additions));
            }
        }
        self.say_room();
        self.shared.stats.passes.fetch_add(1, Ordering::Relaxed);
    }

    /// Tell the counters how much of the buffers is in use.
    fn say_room(&self) {
        let st = &self.shared.stats;
        st.nodes_top.store(self.node_alloc.top as usize, Ordering::Relaxed);
        st.mats_top.store(self.mat_alloc.top(), Ordering::Relaxed);
        st.nodes_used.store(self.node_alloc.used, Ordering::Relaxed);
        st.mats_used.store(self.mat_alloc.bytes, Ordering::Relaxed);
        st.mats_occupied.store(self.mat_alloc.occupied(), Ordering::Relaxed);
    }

    /// Find blocks whose LOD decision changed since the last plan.
    fn plan(&mut self, cam: [f64; 3], pool: &rayon::ThreadPool) {
        use rayon::prelude::*;
        self.check_room();
        let shared = self.shared.clone();
        let nodes = shared.nodes.read().unwrap();
        let initial = std::mem::take(&mut self.initial);
        let all = std::mem::take(&mut self.plan_all);
        let ctx = PlanCtx {
            ga: self.gen_angle,
            hyst: self.hysteresis,
            links: self.links.clone(),
            pending: &self.pending,
            flying: &self.flying,
            pending_coarsen: &self.pending_coarsen,
            emptied: &self.emptied,
            looked: &self.looked,
            trees: &self.trees,
            slots: &self.slots,
            initial: &initial,
            keeps: self.trees.iter().map(|t| t.source.keeps_from()).collect(),
            keeps_to: self.trees.iter().map(|t| t.source.keeps_to()).collect(),
            thresholds: lod_thresholds(self.gen_angle, self.hysteresis),
        };
        // The top of each tree is walked here; subtrees below the frontier
        // size are collected and walked on the generation threads, which
        // have nothing else to do while this runs. (Planning was most of
        // the streamer's time in flight: a walk of everything near any
        // LOD boundary, every pass, on one thread.)
        let mut found = Vec::new();
        let mut jobs: Vec<(usize, u32, [i64; 3], i64, [f64; 3], f64)> = Vec::new();
        let moved_m = (0..3)
            .map(|a| (cam[a] - self.last_cam[a]).powi(2))
            .sum::<f64>()
            .sqrt();
        let walk = all
            || moved_m >= PLAN_STEP_M
            || (moved_m > 0.0 && self.last_walk.elapsed() >= PLAN_STEP_WAIT);
        let mut moved = false;
        for (ti, tree) in self.trees.iter().enumerate() {
            let anchor = tree.anchor(cam);
            let prev = tree.anchor(self.last_cam);
            let delta = if all {
                f64::INFINITY
            } else {
                (0..3)
                    .map(|a| (anchor[a] - prev[a]).powi(2))
                    .sum::<f64>()
                    .sqrt()
            };
            if walk && delta > 0.0 {
                moved |= !all;
                let mut frontier = Vec::new();
                ctx.visit(
                    &nodes,
                    ti,
                    tree.root,
                    [0; 3],
                    tree.size(),
                    &anchor,
                    delta,
                    (!all).then_some(&prev),
                    &ctx.thresholds,
                    &mut found,
                    &mut Some(&mut frontier),
                );
                jobs.extend(frontier.into_iter().map(|(idx, o, sz)| (ti, idx, o, sz, anchor, delta)));
            }
        }
        let moving_jobs = if all { 0 } else { jobs.len() };
        let last_cam = self.last_cam;
        // Regions to look at again: the walk examines the children of a
        // node, so a region that is one block (it came back uniform, or
        // has been merged into one since) is looked at from the node
        // above it. (Asked for by its own key alone, such a block was
        // never looked at: a slab of lake that still wanted another
        // level waited for the camera to stop.)
        let trees = &self.trees;
        let look = |mut key: Key, delta: f64, jobs: &mut Vec<(usize, u32, [i64; 3], i64, [f64; 3], f64)>| {
            let tree = &trees[key.tree as usize];
            for _ in 0..3 {
                match locate(&nodes, tree.root, tree.size(), key.origin, key.size) {
                    Some(idx) if is_inner(&nodes[idx as usize]) => {
                        jobs.push((
                            key.tree as usize,
                            idx,
                            key.origin,
                            key.size,
                            tree.anchor(cam),
                            delta,
                        ));
                        return;
                    }
                    _ if key.size < tree.size() => {
                        let ps = (key.size * 4).min(tree.size());
                        key = Key {
                            tree: key.tree,
                            origin: key.origin.map(|o| o.div_euclid(ps) * ps),
                            size: ps,
                        };
                    }
                    _ => return,
                }
            }
        };
        for key in std::mem::take(&mut self.recheck) {
            look(key, f64::INFINITY, &mut jobs);
        }
        let mut again = std::mem::take(&mut self.recheck_moved);
        again.sort_unstable_by_key(|(k, _)| (k.tree, k.size, k.origin));
        again.dedup_by_key(|(k, _)| *k);
        for (key, built_for) in again {
            let tree = &trees[key.tree as usize];
            let (anchor, then) = (tree.anchor(cam), tree.anchor(built_for));
            let travelled = (0..3).map(|a| (anchor[a] - then[a]).powi(2)).sum::<f64>().sqrt();
            look(key, travelled + 1.0, &mut jobs);
        }
        let nodes_ref: &[GpuNode] = &nodes;
        let more: Vec<Vec<Task>> = pool.install(|| {
            // (A few at a time: the subtrees near the camera are the
            // heavy ones and lie side by side in the list, and handed
            // out in long runs they were one thread's - which did half
            // of the walking while five waited, and the generation
            // threads with them. At 300 m/s the walks of a plan took
            // 56 ms and take 30; the streamer makes 121 passes in ten
            // seconds where it made 88.)
            jobs.par_iter()
                .with_max_len(4)
                .enumerate()
                .map(|(index, &(ti, idx, o, sz, anchor, delta))| {
                    let mut out = Vec::new();
                    let prev = (index < moving_jobs).then(|| trees[ti].anchor(last_cam));
                    ctx.visit(
                        nodes_ref, ti, idx, o, sz, &anchor, delta, prev.as_ref(), &ctx.thresholds, &mut out, &mut None,
                    );
                    out
                })
                .collect()
        });
        drop(nodes);
        let mut new = 0usize;
        let say = all && std::env::var_os("LV_PLAN_SAYS").is_some();
        for t in found.into_iter().chain(more.into_iter().flatten()) {
            new += 1;
            if say {
                let tree = &self.trees[t.key.tree as usize];
                let d = aabb_dist(&tree.anchor(cam), t.key.origin, t.key.size);
                log::info!(
                    "a plan from scratch: {:?} tree {} at {:?} size {}, {:.1} units off; its cells {} or {} want it within {:.1} or {:.1}",
                    t.kind, t.key.tree, t.key.origin, t.key.size, d,
                    t.key.size / 4, t.key.size / 16,
                    (t.key.size / 4) as f64 / self.gen_angle, (t.key.size / 16) as f64 / self.gen_angle,
                );
                // (... and of its children that are asked for: what each is)
                if t.kind == Kind::RefineKids {
                    let nodes = shared.nodes.read().unwrap();
                    if let Some(idx) = locate(&nodes, tree.root, tree.size(), t.key.origin, t.key.size) {
                        let n = nodes[idx as usize];
                        let (mask, cell) = (mask_of(&n), t.key.size / 4);
                        let mut kids = t.kids;
                        while kids != 0 {
                            let bit = kids.trailing_zeros() as usize;
                            kids &= kids - 1;
                            let c = nodes[(n.base + (mask & ((1u64 << bit) - 1)).count_ones()) as usize];
                            let co = [0, 1, 2].map(|a| t.key.origin[a] + ((bit >> (2 * a)) & 3) as i64 * cell);
                            log::info!(
                                "    its child at {co:?}: {}, known in cells of {:?}, {:.1} units off",
                                if c.meta & META_LEAF != 0 { "a leaf" } else if c.meta & META_HOMOG != 0 { "one material" } else { "inner" },
                                sampled_cell(&c, cell),
                                aabb_dist(&tree.anchor(cam), co, cell),
                            );
                        }
                    }
                }
            }
            // Changes to the source invalidate the old tree and cover
            // any LOD work at the same key.
            if self.pending.get(&t.key).is_some_and(|w| w.kind == Kind::Rebuild) {
                continue;
            }
            if t.kind == Kind::Coarsen {
                let mut keep = t.kids;
                let mut left = keep;
                while left != 0 && !self.pending.is_empty() {
                    let bit = left.trailing_zeros();
                    if let std::collections::hash_map::Entry::Occupied(entry) = self.pending.entry(t.key.child(bit)) {
                        if entry.get().kind == Kind::Rebuild {
                            keep &= !(1 << bit);
                        } else {
                            entry.remove();
                        }
                    }
                    left &= left - 1;
                }
                if keep != 0 {
                    self.pending_coarsen.add(t.key, keep);
                }
            } else {
                self.pending_coarsen.remove(t.key);
                match self.pending.get_mut(&t.key) {
                    // more children of a parent already waiting
                    Some(w)
                        if t.kind == Kind::RefineKids
                            && w.kind == Kind::RefineKids
                            && w.levels == t.levels
                            && w.cell == t.cell =>
                    {
                        w.kids |= t.kids;
                        w.probes |= t.probes;
                        w.prio = w.prio.max(t.prio);
                    }
                    _ => {
                        self.pending.insert(t.key, t);
                    }
                }
                self.fresh.push(t.key);
            }
        }
        let owed = std::mem::take(&mut self.reconfigured);
        if all && !owed {
            // what a plan from scratch finds that was not already waiting,
            // the incremental planning had lost
            self.shared.stats.replanned.fetch_add(new as u64, Ordering::Relaxed);
        }
        if moved {
            self.checked_all = false;
            self.last_walk = std::time::Instant::now();
        }
        if walk {
            self.last_cam = cam;
        }
    }

    /// Take the most urgent batch, checking each candidate against the
    /// current tree and camera (the tree has moved on since it was planned).
    fn select(
        &mut self,
        cam: [f64; 3],
        eye: [f64; 3],
        travelling: bool,
        pool: &rayon::ThreadPool,
    ) -> Vec<Task> {
        use rayon::prelude::*;
        let shared = self.shared.clone();
        let nodes = shared.nodes.read().unwrap();
        let (ga, hyst) = (self.gen_angle, self.hysteresis);
        let trees = &self.trees;
        let links = &self.links;
        // Still wanted? Trim grouped tasks to the children still due.
        let nodes: &[GpuNode] = &nodes;
        let reserve = self.reserving;
        let valid = |t: &mut Task| -> bool {
            if reserve && t.detail() {
                return false;
            }
            let tree = &trees[t.key.tree as usize];
            if t.kind == Kind::Probe {
                // still exactly an empty slot
                return matches!(
                    locate_slot(&nodes, links, tree.root, tree.size(), t.key.origin, t.key.size),
                    Some((_, _, so, ss, false)) if so == t.key.origin && ss == t.key.size
                );
            }
            if t.kind == Kind::Rebuild {
                // still a node of the tree, or exactly an empty slot.
                // (If not, what is there now was built since the change:
                // nothing that was not is ever taken in.)
                return locate(&nodes, tree.root, tree.size(), t.key.origin, t.key.size).is_some()
                    || matches!(
                        locate_slot(&nodes, links, tree.root, tree.size(), t.key.origin, t.key.size),
                        Some((_, _, so, ss, false)) if so == t.key.origin && ss == t.key.size
                    );
            }
            let Some(idx) = locate(&nodes, tree.root, tree.size(), t.key.origin, t.key.size)
            else {
                return false;
            };
            let n = &nodes[idx as usize];
            if t.kind == Kind::RefineKids {
                // of the children named: those still there, still known at
                // that cell and still too coarse
                if !is_inner(n) || is_link(n, links) {
                    return false;
                }
                let mask = mask_of(n);
                let cs = t.key.size / 4;
                let anchor = tree.anchor(cam);
                let mut keep = 0u64;
                let mut left = t.kids & mask;
                while left != 0 {
                    let bit = left.trailing_zeros() as i64;
                    left &= left - 1;
                    let c = &nodes[(n.base + (mask & ((1u64 << bit) - 1)).count_ones()) as usize];
                    let co = [
                        t.key.origin[0] + (bit & 3) * cs,
                        t.key.origin[1] + ((bit >> 2) & 3) * cs,
                        t.key.origin[2] + (bit >> 4) * cs,
                    ];
                    let d = aabb_dist(&anchor, co, cs);
                    if !is_link(c, links)
                        && sampled_cell(c, cs).is_some_and(|sc| sc as f32 == t.cell && sc as f64 >= d * ga)
                    {
                        keep |= 1u64 << bit;
                    }
                }
                t.kids = keep;
                t.probes &= !mask;
                return keep | t.probes != 0;
            }
            let d = aabb_dist(&tree.anchor(cam), t.key.origin, t.key.size);
            match t.kind {
                Kind::Refine => sampled_cell(n, t.key.size).is_some_and(|sc| sc as f64 >= d * ga),
                Kind::Coarsen => {
                    (is_inner(n) || over_resolved(n, t.key.size))
                        && ((t.key.size / 4) as f64) < d * ga * hyst
                        && idx != tree.root
                }
                Kind::Probe | Kind::RefineKids | Kind::Rebuild => unreachable!(),
            }
        };
        // worst refinements first; a quarter of a full batch is coarsening,
        // so memory is handed back even while the camera keeps moving
        // out of room: hand memory back before asking for more
        let oos = self.shared.stats.out_of_space.load(Ordering::Relaxed);
        let starved = oos != self.seen_out_of_space;
        self.seen_out_of_space = oos;
        if starved && !reserve {
            // work was dropped for want of memory: nothing remembers it
            self.checked_all = false;
        }
        // A big backlog is worked off in bigger batches: each pass costs a
        // scan of everything pending, and with the camera far ahead of the
        // tree the order within a batch matters less than getting through.
        // (Up to ten times the usual, now that a batch is built while the
        // next is planned: at 157 m/s that leaves 11% of the screen behind
        // against 14% for five times; sixteen is worse again.)
        //
        // In flight, six times. Since a batch is generated a fifth faster
        // than it was (2026-12-08), one of ten is ready well before the
        // next has been planned and chosen, and what a larger batch then
        // buys is only an older choice of what to build: as many blocks
        // are refined in ten seconds whatever the size, in more passes
        // the smaller it is. By what shows in the moving picture
        // (tools/measure/lod_lag_moving.sh, three flights each): at
        // 180 m/s 0.36% of the frame behind with five, 0.40% with seven,
        // 0.79% with ten, 1.1% with thirteen, 1.2% with sixteen; at
        // 300 m/s 5.1-5.4% with five to ten, 7.1% and 8.7% with thirteen
        // and sixteen. At rest it is getting through that counts.
        let cap = if travelling { 6 } else { 10 };
        let batch_size = ((self.pending.len() + self.pending_coarsen.count / 4) / 6)
            .clamp(BATCH, BATCH * cap);
        // What is waiting to be refined, with its priority as it is *now*:
        // how many pixels its cells span from where the camera is, less if
        // it is out of view. What the camera has left behind and no longer
        // needs refining is dropped (it is found again if the camera comes
        // back).
        let anchors: Vec<[f64; 3]> = trees.iter().map(|t| t.anchor(cam)).collect();
        // (where the camera is now: what is reported as waiting is what
        // is too coarse on screen, not what will be)
        let eyes: Vec<[f64; 3]> = trees.iter().map(|t| t.anchor(eye)).collect();
        let view = *shared.view.lock().unwrap();
        // what rays have met too coarse since the last pass
        {
            self.seen_spare.0.clear();
            self.seen_spare.1.clear();
            std::mem::swap(&mut *shared.seen.lock().unwrap(), &mut self.seen_spare);
            let (fresh, lots) = &self.seen_spare;
            if !fresh.is_empty() {
                self.seen.swap(0, 1);
                let now = &mut self.seen[0];
                now.clear();
                let mut lots = lots.iter().copied().peekable();
                // (how far each tree's window has moved since the frame
                // the cells in hand were met in: they are cells of the
                // tree as it was drawn)
                let mut since = [[0i64; 3]; 2];
                for (i, &[w0, w1]) in fresh.iter().enumerate() {
                    while let Some((_, drawn_at)) = lots.next_if(|lot| lot.0 <= i) {
                        for (t, c) in self.corners.iter().take(2).enumerate() {
                            since[t] = [0, 1, 2].map(|a| drawn_at[t][a] - c[a]);
                        }
                    }
                    let c = [
                        (w0 & 0x3FFFF) as i64,
                        ((w0 >> 18) | ((w1 & 0xF) << 14)) as i64,
                        ((w1 >> 4) & 0x3FFFF) as i64,
                    ];
                    let lv = (w1 >> 22) & 31;
                    let tree = ((w1 >> 27) & 1) as u8;
                    let Some(size) = trees.get(tree as usize).map(|t| t.size()) else { continue };
                    // (where it is in the tree now - or nowhere, if
                    // that part of the world has left the window)
                    let at = [0, 1, 2].map(|a| (c[a] << lv) + since[tree as usize][a]);
                    if at.iter().any(|&v| v < 0 || v >= size) {
                        continue;
                    }
                    // the block the cell is one of, and the node that
                    // block is in: a task is one or the other
                    // (`Kind::RefineKids`)
                    let key = Key {
                        tree,
                        origin: at.map(|v| (v >> (lv + 2)) << (lv + 2)),
                        size: 1i64 << (lv + 2),
                    };
                    let (parent, bit) = key.parent_slot();
                    now.entry(key).or_default();
                    *now.entry(parent).or_default() |= bit;
                }
            }
        }
        let met = &self.seen;
        let seen_slots = |key: &Key| {
            met[0].get(key).copied().unwrap_or_default() | met[1].get(key).copied().unwrap_or_default()
        };
        // how the camera moves (metres a second)
        let vel = shared.motion.lock().unwrap().felt();
        let window = RefinementWindow::new(
            batch_size, self.was_behind && !starved && !reserve, self.pending.len(),
            self.shortlist.len(), self.fresh.len(), self.since_scan,
        );
        // Current priority, pixels across on screen (only reported by a
        // full scan), and whether a ray saw an overdue refinement.
        let rescore = |t: &Task| -> Option<(f32, f32, bool)> {
            if !matches!(t.kind, Kind::Refine | Kind::RefineKids | Kind::Probe) || t.cell <= 0.0 {
                return Some((t.prio, 0.0, false));
            }
            let tree = &trees[t.key.tree as usize];
            let a = &anchors[t.key.tree as usize];
            let d = aabb_dist(a, t.key.origin, t.key.size);
            let px = t.cell as f64 / (d * ga).max(1e-9);
            if px < 0.98 && t.probes == 0 && t.kind != Kind::Probe {
                return None;
            }
            // in view: within a generous cone of the view direction, or
            // close enough that a turn of the head would show it. (The
            // frustum itself instead, widened by 15 degrees, changes
            // nothing at 160 or 320 m/s: what is on screen alone is more
            // than can be built - tools/measure/lod_lag.sh.)
            let half = t.key.size as f64 * 0.5;
            let v = [0, 1, 2].map(|i| t.key.origin[i] as f64 + half - a[i]);
            let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let seen = match view {
                Some(f) => {
                    len < 40.0 * tree.units_per_m
                        || (v[0] * f[0] + v[1] * f[1] + v[2] * f[2]) > 0.45 * len
                }
                None => true,
            };
            let mut priority = px as f32 * if seen { 1.0 } else { 0.4 };
            let observed = if t.kind == Kind::RefineKids {
                seen_slots(&t.key) & t.kids != 0
            } else {
                met[0].contains_key(&t.key) || met[1].contains_key(&t.key)
            };
            let urgent = observed && seen && px > 1.25 && (t.kind == Kind::Refine || t.kids != 0);
            if observed {
                priority *= SEEN_FIRST;
            }
            if len > 0.0 {
                // How fast it turns about the eye as the camera flies
                // (radians a second): what is flown past is gone from the
                // picture before it is built, and what lies ahead stays.
                let u = tree.units_per_m;
                let along = (vel[0] * v[0] + vel[1] * v[1] + vel[2] * v[2]) / len;
                let across2 = (vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2] - along * along).max(0.0);
                let turn = across2.sqrt() * u / len;
                priority /= 1.0 + (turn * PASSING_S) as f32;
            }
            let pixels = if seen && window.full {
                let d_now = aabb_dist(&eyes[t.key.tree as usize], t.key.origin, t.key.size);
                (t.cell as f64 / (d_now * ga).max(1e-9)) as f32
            } else {
                0.0
            };
            Some((priority, pixels, urgent))
        };
        let mut ranked = window.candidates(&self.pending, &self.shortlist, &self.fresh, &met[0]);
        let (behind, worst) = score_refinements(&mut ranked, pool, rescore);
        let mut stale = Vec::new();
        ranked.retain(|(task, priority)| {
            if priority.is_none() {
                stale.push(task.key);
            }
            priority.is_some()
        });
        let by_prio = |a: &(&Task, Option<f32>), b: &(&Task, Option<f32>)| b.1.partial_cmp(&a.1).unwrap();
        if window.full {
            self.since_scan = 0;
            shared.stats.worst_px_milli.store((worst.min(1e6) * 1000.0) as u64, Ordering::Relaxed);
            if ranked.len() > window.limit {
                ranked.select_nth_unstable_by(window.limit, by_prio);
                ranked.truncate(window.limit);
            }
        } else {
            self.since_scan += 1;
        }
        // Visible cells more than a quarter over budget are waiting.
        // Deliver these in shorter batches, so the first corrections
        // can be drawn while we build the rest. One further pass may
        // be sent before the previous results have been applied.
        let batch_size = if (behind || self.was_behind) && !starved && !reserve {
            batch_size.min(2 * BATCH)
        } else {
            batch_size
        };
        self.was_behind = behind;
        self.fresh.clear();
        // Only the head is needed in order. Keep entries past it too:
        // validation against the live tree can exhaust the entire head.
        let head = ranked.len().min(batch_size * 2);
        if head < ranked.len() {
            ranked.select_nth_unstable_by(head, by_prio);
        }
        ranked[..head].sort_unstable_by(by_prio);
        let mut refine: Vec<Task> = ranked.into_iter()
            .map(|(task, priority)| Task { prio: priority.unwrap(), ..*task })
            .collect();
        for k in stale {
            self.pending.remove(&k);
        }
        let keep_list = window.keep;
        let mut batch = Vec::with_capacity(batch_size);
        // refinement first, but a third of the batch is kept for
        // coarsening (all of it when memory ran out), which also takes
        // whatever refinement leaves unused: a coarsening is one sampled
        // block against a refinement's dozen, and it is what hands memory
        // back
        // (A smaller share for coarsening in flight, to give refinement the
        // room: a tenth or a thirtieth of the batch, and the node buffer
        // runs out - 20-45 thousand refinements turned away over a
        // 1-2 km flight, and the coarsest block waiting at 3.5-4.5 px
        // where it had been 1.3-2.8.)
        let coarsen_share = self.pending_coarsen.count.min(if starved || reserve { batch_size } else { batch_size / 3 });
        // (each check is a walk down the tree: the head of the list is
        // checked on all threads at once)
        let check = |list: &mut [Task]| -> Vec<bool> {
            pool.install(|| {
                list.par_iter_mut()
                    .with_min_len(64)
                    .map(valid)
                    .collect()
            })
        };
        // Check two batches' worth of blocks. Counting groups here
        // instead would walk up to 64 times as many paths as needed.
        // A stale backlog can still exhaust the prefix, so keep
        // checking individual entries below until the batch is full.
        let mut candidates = 0;
        let head = refine.iter().position(|t| {
            candidates += t.blocks();
            candidates >= batch_size * 2
        }).map_or(refine.len(), |i| i + 1);
        let ok = check(&mut refine[..head]);
        let mut deferred = Vec::new();
        let mut left = Vec::with_capacity(if keep_list { refine.len() } else { 0 });
        // (a batch is measured in blocks to build, not in tasks)
        let mut load = 0usize;
        for (i, mut t) in refine.into_iter().enumerate() {
            if load >= batch_size - coarsen_share {
                if !keep_list {
                    break;
                }
                left.push(t.key);
                continue;
            }
            // (what is being built is left until it has arrived)
            if self.flying.contains_key(&t.key) {
                if keep_list {
                    left.push(t.key);
                }
                continue;
            }
            // (listed twice, it is taken once)
            if self.pending.remove(&t.key).is_none() {
                continue;
            }
            if if i < head { ok[i] } else { valid(&mut t) } {
                if behind && t.kind == Kind::RefineKids && t.kids != 0 {
                    if let Some(later) = t.defer_siblings(seen_slots(&t.key)) {
                        deferred.push(later);
                    }
                }
                load += t.blocks();
                batch.push(t);
            }
        }
        // A key may occur twice in the list. Reinsert only after
        // selection so the rest cannot follow it into this same batch.
        for t in deferred {
            self.pending.insert(t.key, t);
            if keep_list {
                left.push(t.key);
            }
        }
        self.shortlist = left;
        let mut coarsen = self.pending_coarsen.first(batch_size.saturating_sub(load).max(coarsen_share));
        let ok = check(&mut coarsen);
        for (t, ok) in coarsen.into_iter().zip(ok) {
            if let Some(in_flight) = self.flying.get(&t.key) {
                // A verification walk can rediscover a collapse before
                // it lands. Keeping the duplicate would prevent an
                // exhausted pool from ever draining its pending queue.
                if in_flight.kind == Kind::Coarsen {
                    self.pending_coarsen.remove(t.key);
                }
                continue;
            }
            self.pending_coarsen.remove(t.key);
            if ok {
                batch.push(t);
            }
        }
        batch
    }

    /// Blocks owned by the subtree of node `idx` (not `idx` itself).
    fn collect(
        &self,
        nodes: &[GpuNode],
        links: &std::ops::Range<u32>,
        idx: u32,
        node_blocks: &mut Vec<(u32, usize)>,
        mat_blocks: &mut Vec<(u32, usize)>,
    ) {
        let n = &nodes[idx as usize];
        let count = mask_of(n).count_ones() as usize;
        if n.meta & META_LEAF != 0 {
            // (a leaf kept with no cells has no materials to hand back)
            let bytes = crate::world::leaf_bytes(mask_of(n), n.meta);
            if bytes > 0 && !self.shared_materials.contains(n.base) {
                mat_blocks.push((n.base, bytes));
            }
        } else if n.meta & META_HOMOG == 0 && !links.contains(&n.base) {
            node_blocks.push((n.base, count));
            for i in 0..count as u32 {
                self.collect(nodes, links, n.base + i, node_blocks, mat_blocks);
            }
        }
    }

    /// Write `node` at index `idx`, allocating whatever hangs below it.
    /// Returns false (having allocated nothing that is not recorded in
    /// `taken`) when space ran out. A leaf's materials go to `mats_at`,
    /// if its block has taken room for them already, or else near
    /// `mat_hint` - as do those of the leaves below an inner node.
    #[allow(clippy::too_many_arguments)]
    fn emplace(
        &mut self,
        nodes: &mut [GpuNode],
        idx: u32,
        node: BNode,
        writes: &mut Vec<Write>,
        taken_nodes: &mut Vec<(u32, usize)>,
        taken_mats: &mut Vec<(u32, usize)>,
        mats_at: Option<u32>,
        mat_hint: u32,
    ) -> bool {
        self.normals[idx as usize] = oct_encode(node.normal());
        match node {
            BNode::Shared { link, .. } => {
                // the instance is this record; everything below is shared
                nodes[idx as usize] = link.node;
                self.normals[idx as usize] = link.normal;
            }
            BNode::Leaf { mask, avg, class, sway, .. } if mask == 0 => {
                // (kept though nothing is drawn in it: no materials)
                nodes[idx as usize] = GpuNode {
                    mask: [0, 0],
                    base: 0,
                    meta: meta_of(avg, META_LEAF | if sway { META_SWAY } else { 0 }, class, 0),
                };
            }
            BNode::Leaf { mask, inline: Some(material), avg, class, .. } => {
                nodes[idx as usize] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: u32::from(material),
                    meta: crate::world::leaf_meta(avg, class, false, Some(material), crate::world::Palette::Raw),
                };
            }
            BNode::Leaf { mask, mut mats, avg, class, sway, palette, .. } => {
                let off = match mats_at.or_else(|| self.shared_materials.lookup(&mats, palette)) {
                    Some(off) => off,
                    None => {
                        let Some(off) = self.mat_alloc.alloc(mats.len(), mat_hint) else {
                            return false;
                        };
                        taken_mats.push((off, mats.len()));
                        off
                    }
                };
                nodes[idx as usize] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: off,
                    meta: crate::world::leaf_meta(avg, class, sway, None, palette),
                };
                if self.shared_materials.contains(off) {
                    return true;
                }
                crate::world::align_leaf_payload(&mut mats, off, palette != crate::world::Palette::Raw);
                writes.push(Write {
                    target: Target::Mats,
                    offset: off as u64,
                    data: mats,
                });
            }
            BNode::Homog { material, avg, class, res, .. } => {
                nodes[idx as usize] = GpuNode {
                    mask: [u32::MAX, u32::MAX],
                    base: material as u32,
                    meta: meta_of(avg, META_HOMOG, class, res),
                };
            }
            BNode::Inner { mask, children, avg, class, .. } => {
                let n = children.len();
                let Some(base) = self.node_alloc.alloc(n, idx) else {
                    return false;
                };
                taken_nodes.push((base, n));
                // One run for all private leaves. Look up each leaf once,
                // before allocating, so no bytes are stranded in the run.
                let mut shared = [u32::MAX; 64];
                let mut total = 0;
                for (i, child) in children.iter().enumerate() {
                    if let BNode::Leaf { mats, palette, .. } = child {
                        if let Some(off) = self.shared_materials.lookup(mats, *palette) {
                            shared[i] = off;
                        } else {
                            total += mats.len();
                        }
                    }
                }
                let mut run = mat_hint;
                if total > 0 {
                    let Some(off) = self.mat_alloc.alloc(total, mat_hint) else {
                        return false;
                    };
                    taken_mats.push((off, total));
                    run = off;
                }
                let mut next = run;
                for (i, child) in children.into_iter().enumerate() {
                    let at = match &child {
                        BNode::Leaf { .. } if shared[i] != u32::MAX => Some(shared[i]),
                        BNode::Leaf { mats, .. } => {
                            next += mats.len() as u32;
                            Some(next - mats.len() as u32)
                        }
                        _ => None,
                    };
                    // (what hangs below the children goes near this run)
                    if !self.emplace(nodes, base + i as u32, child, writes, taken_nodes, taken_mats, at, run) {
                        return false;
                    }
                }
                nodes[idx as usize] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base,
                    meta: meta_of(avg, 0, class, 0),
                };
                self.push_block(nodes, base, n, writes);
            }
        }
        true
    }

    /// Queue the node and normal bytes of `n` nodes starting at `base`.
    fn push_block(&self, nodes: &[GpuNode], base: u32, n: usize, writes: &mut Vec<Write>) {
        let (b, e) = (base as usize, base as usize + n);
        writes.push(Write {
            target: Target::Nodes,
            offset: b as u64 * 16,
            data: bytemuck::cast_slice(&nodes[b..e]).to_vec(),
        });
        writes.push(Write {
            target: Target::Normals,
            offset: b as u64 * 2,
            data: bytemuck::cast_slice(&self.normals[b..e]).to_vec(),
        });
    }

    /// A rebuilt child can change the material and normal seen at coarser
    /// levels. Refresh the surviving parents from the deepest one upwards.
    fn refresh_ancestors(&mut self, nodes: &mut [GpuNode], path: &[u32], writes: &mut Vec<Write>) {
        for &idx in path.iter().rev() {
            let n = nodes[idx as usize];
            let mask = mask_of(&n);
            let range = n.base as usize..n.base as usize + mask.count_ones() as usize;
            let (meta, normal) = summed_with(&nodes[range.clone()], &self.normals[range], mask,
                |k| self.palette.child_colour(nodes, k, &self.links));
            if n.meta != meta || self.normals[idx as usize] != normal {
                nodes[idx as usize].meta = meta;
                self.normals[idx as usize] = normal;
                self.push_block(nodes, idx, 1, writes);
            }
        }
    }

    /// Merge fully solid interior nodes above the region `key` into single
    /// homogeneous nodes, as the builder does: an interior node whose 64
    /// children are all solid blocks is one solid block.
    ///
    /// ... and only where the one block is then fine enough for where the
    /// camera is (`cam`, metres): `world::whole_is_fine`.
    fn merge_up(&mut self, nodes: &mut [GpuNode], mut key: Key, cam: [f64; 3], writes: &mut Vec<Write>) {
        let tree = &self.trees[key.tree as usize];
        let (root, root_size) = (tree.root, tree.size());
        let anchor = tree.anchor(cam);
        loop {
            let psize = key.size * 4;
            if psize >= root_size {
                return; // the root stays an interior node
            }
            let porigin = key.origin.map(|o| o.div_euclid(psize) * psize);
            let Some(pidx) = locate(nodes, root, root_size, porigin, psize) else {
                return;
            };
            let p = nodes[pidx as usize];
            if !is_inner(&p) || mask_of(&p) != u64::MAX {
                return;
            }
            let base = p.base as usize;
            let material = nodes[base].base;
            if nodes[base..base + 64].iter().any(|k| k.meta & META_HOMOG == 0 || k.base != material) {
                return;
            }
            let (mut res, mut exact) = (0u8, true);
            let mut shown = [[0f32; 3]; 64];
            let mut nsum = [0f32; 3];
            for i in 0..64 {
                let k = &nodes[base + i];
                let m = k.base as u8;
                let r = homog_res(k.meta);
                if r != RES_EXACT {
                    exact = false;
                    res = res.max(r);
                }
                // a sampled block's colour is its material's, exactly; a
                // merged one's is whatever its meta kept of the mean
                let a = self.registry.albedo(m);
                let stored = meta_avg(k.meta);
                let a = if meta_avg(meta_of(a, 0, 0, 0)) == stored { a } else { stored };
                shown[i] = a;
                let n = oct_decode(self.normals[base + i]);
                for c in 0..3 {
                    nsum[c] += n[c];
                }
            }
            if !exact && !crate::world::whole_is_fine(&anchor, self.gen_angle, porigin, psize, res) {
                return;
            }
            // (what its columns show from above, as `assemble` has it)
            let avg = crate::world::top_mean(u64::MAX, |bit| Some(shown[bit])).unwrap_or([0.0; 3]);
            let nlen = (nsum[0] * nsum[0] + nsum[1] * nsum[1] + nsum[2] * nsum[2])
                .sqrt()
                .max(1e-6);
            nodes[pidx as usize] = GpuNode {
                mask: [u32::MAX, u32::MAX],
                base: material,
                meta: meta_of(
                    avg,
                    META_HOMOG,
                    class_of(&self.registry, material as u8),
                    if exact { RES_EXACT } else { res },
                ),
            };
            self.normals[pidx as usize] =
                oct_encode([nsum[0] / nlen, nsum[1] / nlen, nsum[2] / nlen]);
            self.push_block(nodes, pidx, 1, writes);
            self.node_alloc.free(p.base, 64);
            key = Key {
                tree: key.tree,
                origin: porigin,
                size: psize,
            };
        }
    }

    /// The slot `slot` was looked into with cells of `with` (tree units)
    /// and nothing found: to be looked into again when it is near enough
    /// for finer ones (`emptied`, `looked`).
    fn remember_empty(&mut self, slot: Key, with: i64) {
        let (parent, bit) = slot.parent_slot();
        if self.emptied.len() >= EMPTIED_MOST {
            log::debug!("the emptied slots of {} nodes forgotten: no more are kept", self.emptied.len());
            self.emptied.clear();
            self.looked.clear();
        }
        *self.emptied.entry(parent).or_insert(0) |= bit;
        if with == slot.size / 4 {
            // (what a slot not in `looked` is taken to have been looked into with)
            self.looked.remove(&slot);
        } else {
            self.looked.insert(slot, with);
        }
    }

    /// Replace the subtree at the task's region with `new`. Returns whether
    /// anything changed and, if so, which cells were newly occupied.
    fn apply(&mut self, nodes: &mut [GpuNode], t: &Task, new: Option<BNode>, writes: &mut Vec<Write>) -> (bool, u64) {
        let mut added = match &new {
            Some(BNode::Inner { mask, .. } | BNode::Leaf { mask, .. }) => *mask,
            Some(_) => u64::MAX,
            None => 0,
        };
        // (lists every task fills and empties: kept, not made anew each time)
        let mut lists = std::mem::take(&mut self.lists);
        for l in &mut lists {
            l.clear();
        }
        let done = self.apply_with(nodes, t, new, writes, &mut lists, &mut added);
        self.lists = lists;
        (done, if done { added } else { 0 })
    }

    fn apply_with(
        &mut self,
        nodes: &mut [GpuNode],
        t: &Task,
        new: Option<BNode>,
        writes: &mut Vec<Write>,
        lists: &mut [Vec<(u32, usize)>; 4],
        added: &mut u64,
    ) -> bool {
        let [tn, tm, old_nodes, old_mats] = lists;
        let tree = &self.trees[t.key.tree as usize];
        let (root, root_size) = (tree.root, tree.size());
        // (a region to build again that the tree has nothing in is a slot
        // to fill, like a probe's)
        if t.kind == Kind::Probe
            || (t.kind == Kind::Rebuild && locate(nodes, root, root_size, t.key.origin, t.key.size).is_none())
        {
            let Some(node) = new else {
                return false; // the slot really is empty
            };
            let Some((pidx, bit, so, ss, false)) =
                locate_slot(nodes, &self.links, root, root_size, t.key.origin, t.key.size)
            else {
                return false;
            };
            if so != t.key.origin || ss != t.key.size {
                return false;
            }
            // give the parent a children block with one more slot
            let p = nodes[pidx as usize];
            let pmask = mask_of(&p);
            let count = pmask.count_ones() as usize;
            let rank = (pmask & ((1u64 << bit) - 1)).count_ones() as usize;
            let Some(nb) = self.node_alloc.alloc(count + 1, p.base) else {
                self.shared.stats.out_of_space.fetch_add(1, Ordering::Relaxed);
                return false;
            };
            let mark = writes.len();
            // (no materials of its own to be near: those of its siblings
            // are wherever the block's address suggests)
            let hint = (nb as f64 * self.mats_per_node) as u32;
            if !self.emplace(nodes, nb + rank as u32, node, writes, tn, tm, None, hint) {
                writes.truncate(mark);
                for &(o, n) in tn.iter() {
                    self.node_alloc.free(o, n);
                }
                for &(o, n) in tm.iter() {
                    self.mat_alloc.free(o, n);
                }
                self.node_alloc.free(nb, count + 1);
                self.shared.stats.out_of_space.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            for i in 0..count {
                let dst = nb as usize + if i < rank { i } else { i + 1 };
                nodes[dst] = nodes[p.base as usize + i];
                self.normals[dst] = self.normals[p.base as usize + i];
            }
            self.push_block(nodes, nb, count + 1, writes);
            let nm = pmask | (1u64 << bit);
            nodes[pidx as usize].mask = [nm as u32, (nm >> 32) as u32];
            nodes[pidx as usize].base = nb;
            self.push_block(nodes, pidx, 1, writes);
            self.node_alloc.free(p.base, count);
            if t.kind == Kind::Rebuild {
                let mut scratch = [0; 32];
                let path = path_to(nodes, root, root_size, so, ss, &mut scratch).expect("just inserted the slot");
                self.refresh_ancestors(nodes, &path[..path.len() - 1], writes);
            }
            return true;
        }
        let mut scratch = [0; 32];
        let Some(path) = path_to(nodes, root, root_size, t.key.origin, t.key.size, &mut scratch) else {
            return false;
        };
        let idx = *path.last().unwrap();
        // the plan is stale if the node changed kind in the meantime
        let cur = nodes[idx as usize];
        match t.kind {
            Kind::Refine if is_inner(&cur) => return false,
            Kind::Coarsen if !is_inner(&cur) && !over_resolved(&cur, t.key.size) => return false,
            _ => {}
        }
        *added &= if cur.meta & META_HOMOG != 0 { 0 } else { !mask_of(&cur) };
        // an interior node emptied out by a coarsening sample would leave
        // its parent's slot empty: that is a removal, handled below
        self.collect(nodes, &self.links, idx, old_nodes, old_mats);

        let mut surviving_parents = path.len() - 1;
        match new {
            Some(node) => {
                let mark = writes.len();
                let old_normal = self.normals[idx as usize];
                // near the materials it had, or those below it
                let hint = if cur.meta & META_LEAF != 0 && !cur.has_direct_material()
                    && !self.shared_materials.contains(cur.base)
                {
                    cur.base
                } else if let Some(&(o, _)) = old_mats.first() {
                    o
                } else {
                    (idx as f64 * self.mats_per_node) as u32
                };
                if !self.emplace(nodes, idx, node, writes, tn, tm, None, hint) {
                    self.normals[idx as usize] = old_normal;
                    // no room: undo and leave the old subtree in place
                    writes.truncate(mark);
                    for &(o, n) in tn.iter() {
                        self.node_alloc.free(o, n);
                    }
                    for &(o, n) in tm.iter() {
                        self.mat_alloc.free(o, n);
                    }
                    nodes[idx as usize] = cur;
                    self.shared.stats.out_of_space.fetch_add(1, Ordering::Relaxed);
                    return false;
                }
                // the link: this node now points at the new subtree
                self.push_block(nodes, idx, 1, writes);
            }
            None => {
                // (made coarse, and nothing: remembered, unless the source
                // says it keeps what is there out of cells this size - it
                // will say so again when it is asked)
                if t.kind == Kind::Coarsen && path.len() > 1 {
                    let tree = &self.trees[t.key.tree as usize];
                    if !tree.source.kept_empty(t.key.origin, t.key.size) {
                        self.remember_empty(t.key, t.key.size / 4);
                    }
                }
                // nothing there at this resolution: unlink from the parent,
                // and any ancestor that empties with it
                let mut level = path.len() - 1;
                loop {
                    if level < path.len() - 1 && level > 0 {
                        // An ancestor is going with it. Its other slots were
                        // empty because finer sampling had found nothing in
                        // them, and with its last child gone nothing is
                        // known about the region at any resolution: at the
                        // level it is now seen at, the source may well put
                        // something there. Ask it again.
                        let up = (path.len() - 1 - level) as u32;
                        let size = t.key.size * 4i64.pow(up);
                        self.rebuild.push(Key {
                            tree: t.key.tree,
                            origin: t.key.origin.map(|o| o.div_euclid(size) * size),
                            size,
                        });
                    }
                    if level == 0 {
                        // the root has nothing left
                        nodes[root as usize] = GpuNode { mask: [0, 0], base: 0, meta: 0 };
                        self.normals[root as usize] = oct_encode([0.0, 1.0, 0.0]);
                        surviving_parents = 0;
                        self.push_block(nodes, root, 1, writes);
                        break;
                    }
                    let (child, pidx) = (path[level], path[level - 1]);
                    let p = nodes[pidx as usize];
                    let pmask = mask_of(&p);
                    let count = pmask.count_ones() as usize;
                    let rank = (child - p.base) as usize;
                    if count == 1 {
                        // parent empties too
                        old_nodes.push((p.base, 1));
                        level -= 1;
                        continue;
                    }
                    // the set bit of rank `rank`
                    let mut m = pmask;
                    for _ in 0..rank {
                        m &= m - 1;
                    }
                    let bit = m.trailing_zeros();
                    let Some(nb) = self.node_alloc.alloc(count - 1, p.base) else {
                        self.shared.stats.out_of_space.fetch_add(1, Ordering::Relaxed);
                        return false;
                    };
                    let mut j = nb as usize;
                    for i in 0..count {
                        if i != rank {
                            nodes[j] = nodes[p.base as usize + i];
                            self.normals[j] = self.normals[p.base as usize + i];
                            j += 1;
                        }
                    }
                    self.push_block(nodes, nb, count - 1, writes);
                    let nm = pmask & !(1u64 << bit);
                    nodes[pidx as usize].mask = [nm as u32, (nm >> 32) as u32];
                    nodes[pidx as usize].base = nb;
                    self.push_block(nodes, pidx, 1, writes);
                    old_nodes.push((p.base, count));
                    surviving_parents = level;
                    break;
                }
            }
        }
        if t.kind == Kind::Rebuild {
            self.refresh_ancestors(nodes, &path[..surviving_parents], writes);
        }
        // only now may the replaced blocks be reused (see module docs)
        for &(o, n) in old_nodes.iter() {
            self.node_alloc.free(o, n);
        }
        for &(o, n) in old_mats.iter() {
            self.mat_alloc.free(o, n);
        }
        true
    }
}

#[cfg(test)]
mod alloc_tests {
    use super::*;

    #[test]
    fn lookup_uses_the_same_slots_for_paths_missing_children_and_sibling_masks() {
        let root = Key { tree: 0, origin: [0; 3], size: 256 };
        let mut nodes = vec![GpuNode { mask: [u32::MAX; 2], base: 1, meta: 0 }];
        let mask = 0x8000_0020_0000_0011u64;
        for i in 0..64 {
            let base = 65 + i * mask.count_ones();
            nodes.push(GpuNode { mask: [mask as u32, (mask >> 32) as u32], base, meta: 0 });
        }
        nodes.resize(65 + 64 * mask.count_ones() as usize, GpuNode { mask: [1, 0], base: 1, meta: META_LEAF });
        for i in 0..64 {
            let parent = root.child(i);
            for bit in 0..64 {
                let key = parent.child(bit);
                let present = mask & (1 << bit) != 0;
                let slot = locate_slot(&nodes, &(0..0), 0, 256, key.origin, 16);
                assert_eq!(slot, Some((i + 1, bit, key.origin, 16, present)));
                let last = nodes[(i + 1) as usize].base + (mask & ((1 << bit) - 1)).count_ones();
                assert_eq!(locate(&nodes, 0, 256, key.origin, 16), present.then_some(last));
                let mut path = [0; 32];
                let found = path_to(&nodes, 0, 256, key.origin, 16, &mut path);
                assert_eq!(found, present.then_some(&[0, i + 1, last][..]));
                if !present {
                    let inside = key.child(63);
                    assert_eq!(locate_slot(&nodes, &(0..0), 0, 256, inside.origin, 4), slot);
                }
            }
        }
        assert!(locate(&nodes, 0, 256, [1, 0, 0], 64).is_none());
        for x in [-16, 256] {
            assert!(locate_slot(&nodes, &(0..0), 0, 256, [x, 0, 0], 16).is_none());
        }
    }

    #[test]
    fn crossing_an_empty_slot_while_its_previous_probe_is_in_flight() {
        struct MayHold;
        impl VoxelSource for MayHold {
            fn kept_slots(&self, _: [i64; 3], _: i64) -> u64 { 1 }
            fn classify(&self, _: [i64; 3], _: i64) -> crate::source::RegionClass { unreachable!() }
            fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                unreachable!()
            }
        }
        let trees = [TreeDesc {
            root: 0,
            depth: 4,
            source: Arc::new(MayHold),
            corner: [0; 3],
            units_per_m: 1.,
            offset: [0.; 3],
            prefabs: None,
        }];
        let nodes = [GpuNode { meta: 0, base: 0, mask: [0; 2] }];
        let ga = 1. / 64.;
        let ctx = PlanCtx {
            ga,
            hyst: 1.,
            links: 0..0,
            pending: &KeyMap::default(),
            flying: &KeyMap::default(),
            pending_coarsen: &Coarsening::default(),
            emptied: &SlotMap::default(),
            looked: &LookMap::default(),
            trees: &trees,
            slots: &SlotCache::new(),
            initial: &[],
            keeps: vec![4],
            keeps_to: vec![64],
            thresholds: lod_thresholds(ga, 1.),
        };
        // One case for grouped siblings and one for individual probes.
        for size in [64, 256] {
            let plan = |ctx: &PlanCtx<'_>, delta| {
                let mut out = Vec::new();
                ctx.visit(
                    &nodes, 0, 0, [0; 3], size, &[-256., 0., 0.], delta, None,
                    &ctx.thresholds, &mut out, &mut None,
                );
                out
            };
            let want = plan(&ctx, 1.);
            assert_eq!(want.len(), 1);
            let waiting = KeyMap::from_iter([(want[0].key, want[0])]);
            let mut ctx = PlanCtx { flying: &waiting, ..ctx.clone() };
            assert!(plan(&ctx, f64::INFINITY).is_empty());
            assert_eq!(plan(&ctx, 1.).len(), 1);
            ctx.pending = &waiting;
            assert!(plan(&ctx, 1.).is_empty());
        }
    }

    #[test]
    fn refinement_selection_revisits_the_backlog_even_when_visibility_is_backed_up() {
        let backlog = 60 * BATCH;
        let window = |skipped| RefinementWindow::new(6 * BATCH, true, backlog, 6 * BATCH, 80, skipped);
        assert_eq!(window(0).limit, 8 * BATCH);
        assert!(window(0).keep);
        for skipped in 0..4 {
            assert!(!window(skipped).full);
        }
        assert!(window(4).full);
        // Falling behind ended, the list is nearly spent, a large plan
        // arrived, or reading by key would cost more than a full scan.
        assert!(RefinementWindow::new(6 * BATCH, false, backlog, 6 * BATCH, 80, 0).full);
        assert!(RefinementWindow::new(6 * BATCH, true, backlog, BATCH, 0, 0).full);
        assert!(RefinementWindow::new(6 * BATCH, true, backlog, 6 * BATCH, backlog / 2, 0).full);
        assert!(!RefinementWindow::new(BATCH, true, BATCH, 0, 0, 0).keep);
    }

    #[test]
    fn a_ray_can_promote_an_unlisted_sibling_group_on_the_very_next_pass() {
        let key = Key { tree: 1, origin: [0; 3], size: 64 };
        let task = Task {
            key, kind: Kind::RefineKids, kids: 1 << 18, probes: 0, prio: 1., levels: 1, cell: 4.,
        };
        let other = key.child(0);
        let edit = key.child(1);
        let missing = key.child(2);
        let pending = KeyMap::from_iter([
            (key, task),
            (other, Task { key: other, ..task }),
            (edit, Task { key: edit, kind: Kind::Rebuild, ..task }),
        ]);
        let hits = SlotMap::from_iter([(key, 1 << 18), (key.child(18), 0), (missing, 0)]);
        let window = RefinementWindow::new(10, true, 1000, 30, 1, 2);
        assert!(!window.full);
        for listed in [&[other, missing][..], &[key, other][..]] {
            let choices = window.candidates(&pending, listed, &[edit], &hits);
            assert_eq!(choices.len(), 3);
            for wanted in [key, other, edit] {
                assert_eq!(choices.iter().filter(|(t, _)| t.key == wanted).count(), 1);
            }
        }
        let all = RefinementWindow { full: true, ..window };
        assert_eq!(all.candidates(&pending, &[], &[], &SlotMap::default()).len(), 3);
    }

    #[test]
    fn parallel_refinement_scores_preserve_priority_urgency_and_stale_keys() {
        let tasks: Vec<_> = (0..16_385).map(|i| Task {
            key: Key { tree: 0, origin: [i * 16, 0, 0], size: 16 },
            kind: Kind::Refine, kids: 0, probes: 0, prio: 0., levels: 1, cell: 4.,
        }).collect();
        let score = |task: &Task| {
            let x = task.key.origin[0] / 16;
            // Different chunks own the maximum error and the visible hit.
            (x % 7 != 5).then_some(((16_385 - x) as f32, x as f32, x == 4096))
        };
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        for count in [4097, 16_384, 16_385] {
            let mut candidates: Vec<_> = tasks[..count].iter().map(|task| (task, None)).collect();
            let result = score_refinements(&mut candidates, &pool, score);
            let worst = tasks[..count].iter().filter_map(score).map(|v| v.1).fold(1.0, f32::max);
            assert_eq!(result, (true, worst));
            for ((candidate, priority), task) in candidates.iter().zip(&tasks) {
                assert_eq!(candidate.key, task.key);
                assert_eq!(*priority, score(task).map(|v| v.0));
            }
        }
    }

    #[test]
    fn visible_siblings_and_their_neighbours_go_first_without_losing_work() {
        let key = Key { tree: 1, origin: [0; 3], size: 64 };
        for bit in 0..64 {
            let seen = 1u64 << bit;
            let all = Task {
                key,
                kind: Kind::RefineKids,
                kids: seen | 0x5555_5555_5555_5555,
                probes: !seen & 0xaaaa_aaaa_aaaa_aaaa,
                levels: 2,
                cell: 4.,
                prio: 9.,
            };
            let mut first = all;
            assert!(first.defer_siblings(all.probes).is_none());
            let later = first.defer_siblings(seen).unwrap();
            assert_eq!(first.kids & later.kids, 0);
            assert_eq!(first.probes & later.probes, 0);
            assert_eq!(first.kids | later.kids, all.kids);
            assert_eq!(first.probes | later.probes, all.probes);
            assert_eq!(later.key, all.key);
            assert_eq!(later.levels, all.levels);
            assert_eq!(later.cell, all.cell);
            assert_eq!(later.prio, all.prio);
            assert_eq!(first.blocks() + later.blocks(), 64);
            for other in 0..64 {
                let a = key.child(bit).origin;
                let b = key.child(other).origin;
                let distance: i64 = (0..3).map(|i| (a[i] - b[i]).abs()).sum();
                assert_eq!((first.kids | first.probes) & (1 << other) != 0, distance <= key.size / 4);
            }
            assert!(first.defer_siblings(seen).is_none());
        }
    }

    #[test]
    fn generation_expands_each_child_once_in_vertical_order() {
        let key = Key { tree: 1, origin: [64, 192, 0], size: 64 };
        let group = Task {
            key, kind: Kind::RefineKids, kids: u64::MAX, probes: 0, prio: 2., levels: 3, cell: 4.,
        };
        for bits in [0, 1, 0x8010_0000_0000_0001, 0x55AA_8765_1234_9ABC, u64::MAX] {
            let task = Task { kids: bits, probes: (!bits) & 0x00FF_C005_1110_8001, ..group };
            let mut result = Vec::new();
            task.expand(&mut result);
            assert_eq!(result.len(), task.blocks());
            let mut ordinal = 0;
            for z in 0..4 {
                for x in 0..4 {
                    for y in 0..4 {
                        let bit = x + 4 * y + 16 * z;
                        let slot = 1 << bit;
                        if (task.kids | task.probes) & slot == 0 {
                            continue;
                        }
                        let (child, node) = &result[ordinal];
                        ordinal += 1;
                        let missing = task.probes & slot != 0;
                        assert_eq!(child.key, key.child(bit));
                        assert_eq!(child.kind, if missing { Kind::Probe } else { Kind::Refine });
                        assert_eq!(child.levels, if missing { u32::MAX } else { group.levels });
                        assert_eq!(child.kids | child.probes, 0);
                        assert_eq!((child.cell, child.prio), (group.cell, group.prio));
                        assert!(node.is_none());
                    }
                }
            }
            assert_eq!(result.len(), ordinal);
        }
        let mut result = Vec::new();
        for kind in [Kind::Refine, Kind::Coarsen, Kind::Probe, Kind::Rebuild] {
            Task { kind, kids: 0, ..group }.expand(&mut result);
            assert_eq!(result.last().unwrap().0.kind, kind);
            assert_eq!(result.last().unwrap().0.key, key);
        }
        assert_eq!(result.len(), 4);
    }

    #[test]
    fn vertical_runs_are_local_to_a_tree_scale_and_aligned_height_band() {
        let key = Key { tree: 0, origin: [0; 3], size: 16 };
        let task = Task {
            key, kind: Kind::Coarsen, kids: 0, probes: 0, prio: 1., levels: 1, cell: 4.,
        };
        let last = Task { key: Key { origin: [0, 240, 0], ..key }, ..task };
        assert!(task.same_column(&last));
        for other in [
            Key { origin: [0, 256, 0], ..key },
            Key { origin: [16, 0, 0], ..key },
            Key { origin: [0, 0, 16], ..key },
            Key { tree: 1, ..key },
            Key { size: 4, ..key },
        ] {
            assert!(!task.same_column(&Task { key: other, ..task }));
        }
    }

    #[test]
    fn coarsening_groups_siblings_until_selected() {
        let first = Key { tree: 0, origin: [0, 512, 256], size: 256 };
        let second = Key { tree: 1, ..first };
        let mut queue = Coarsening::default();
        for bit in 0..64 {
            assert_eq!(first.child(bit).parent_slot(), (first, 1 << bit));
        }
        queue.add(first, 0x1111);
        queue.add(first, 0x1110);
        queue.add(second, u64::MAX);
        assert_eq!(queue.count, 68);
        assert_eq!(queue.slots.len(), 2);
        let mut sent = std::collections::HashSet::new();
        for t in queue.first(14) {
            assert!(sent.insert(t.key));
            assert_eq!(t.kind, Kind::Coarsen);
            assert_eq!(t.kids, 0);
            queue.remove(t.key);
            queue.remove(t.key);
        }
        assert_eq!(queue.count, 54);
        assert_eq!(queue.first(100).len(), 54);
        queue.forget(second.tree);
        let remaining = queue.first(100);
        assert_eq!(remaining.len(), queue.count);
        for t in remaining {
            assert_eq!(t.key.tree, first.tree);
            assert!(!sent.contains(&t.key));
            queue.remove(t.key);
        }
        assert!(queue.slots.is_empty());
        assert_eq!(queue.count, 0);
    }

    /// A stream of numbers that is the same every run.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self, below: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % below
        }
    }

    #[test]
    fn new_occupancy_follows_the_link_even_at_a_packet_boundary() {
        let b = added_bounds(1 << (3 + 4 + 32), [-32, 64, 256], 64);
        assert_eq!(b.lo, [16, 80, 288]);
        assert_eq!(b.hi, [31, 95, 303]);
        let full = added_bounds(u64::MAX, [0; 3], 64);
        let writes = [
            Write { target: Target::Mats, offset: 0, data: vec![0; PACKET_BYTES] },
            Write { target: Target::Nodes, offset: 0, data: vec![0; 16] },
            Write { target: Target::Normals, offset: 0, data: vec![0; PACKET_BYTES] },
            Write { target: Target::Nodes, offset: 16, data: vec![0; 16] },
        ];
        let mut packer = Packer::default();
        packer.batch(&writes, vec![(1, b), (3, full)]);
        assert_eq!(packer.done.len(), 4);
        assert!(packer.done[0].added_cells.is_empty());
        assert_eq!(&*packer.done[1].added_cells, &[b]);
        assert!(packer.done[2].added_cells.is_empty());
        assert_eq!(&*packer.done[3].added_cells, &[full]);
    }

    #[test]
    fn overlap_order_and_occupancy_survive_packet_splits() {
        // Later bytes win, even across a chain of nested and touching
        // regions. Reusing a destination in the next packet must leave
        // the previous link's occupancy on that packet.
        let first = added_bounds(1, [0; 3], 16);
        let second = added_bounds(2, [0; 3], 16);
        let writes = [
            Write { target: Target::Mats, offset: 8, data: vec![1; 8] },
            Write { target: Target::Mats, offset: 0, data: vec![2; 12] },
            Write { target: Target::Mats, offset: 14, data: vec![3; 6] },
            Write { target: Target::Mats, offset: 14, data: vec![4; 2] },
            Write { target: Target::Mats, offset: 20, data: vec![5; 4] },
            Write { target: Target::Mats, offset: 24, data: Vec::new() },
            Write { target: Target::Normals, offset: 0, data: vec![6; PACKET_BYTES - 48] },
            Write { target: Target::Nodes, offset: 0, data: vec![7; 16] },
            Write { target: Target::Nodes, offset: 0, data: vec![8; 16] },
        ];
        let mut packer = Packer::default();
        packer.batch(&writes, vec![(7, first), (8, second)]);
        let [a, b] = packer.done.as_slice() else { panic!("expected two packets") };
        assert_eq!(&*a.added_cells, &[first]);
        assert_eq!(&*b.added_cells, &[second]);
        assert_eq!(a.regions[1], [(16, 0, 24)]);
        assert_eq!(&a.blob[..16], &[7; 16]);
        assert_eq!(&a.blob[16..28], &[2; 12]);
        assert_eq!(&a.blob[28..40], &[1, 1, 4, 4, 3, 3, 3, 3, 5, 5, 5, 5]);
        assert_eq!(b.blob, [8; 16]);
    }

    #[test]
    fn packets_keep_whole_writes_and_atomic_shifts() {
        // A destination can be beyond 4 GiB even for a tiny upload.
        let high = u64::from(u32::MAX) + 1;
        let a = added_bounds(1, [0; 3], 16);
        let b = added_bounds(2, [0; 3], 16);
        let c = added_bounds(4, [0; 3], 16);
        let writes = [
            Write { target: Target::Nodes, offset: high, data: Vec::new() },
            Write { target: Target::Nodes, offset: high, data: vec![1; 16] },
            Write { target: Target::Mats, offset: 0, data: vec![2; PACKET_BYTES - 16] },
            Write { target: Target::Nodes, offset: high, data: vec![3; 16] },
            Write { target: Target::Normals, offset: 0, data: vec![4; PACKET_BYTES + 2] },
            Write { target: Target::Normals, offset: high, data: Vec::new() },
        ];
        for whole in [false, true] {
            let mut packer = Packer { whole, ..Default::default() };
            packer.batch(&[], vec![]);
            packer.batch(&writes[..1], vec![]);
            assert!(packer.done.is_empty());
            packer.batch(&writes, vec![(1, a), (1, b), (3, c)]);
            let first = &packer.done[0];
            assert_eq!(first.regions[0], [(0, high, 16)]);
            assert_eq!(first.regions[1], [(16, 0, (PACKET_BYTES - 16) as u32)]);
            assert!(first.blob[16..PACKET_BYTES].iter().all(|&byte| byte == 2));
            if whole {
                assert_eq!(packer.done.len(), 1);
                assert_eq!(first.blob.len(), 2 * PACKET_BYTES + 2);
                assert_eq!(&first.blob[..16], &[3; 16]);
                assert!(first.blob[PACKET_BYTES..].iter().all(|&byte| byte == 4));
                assert_eq!(first.regions[2], [(PACKET_BYTES as u32, 0, (PACKET_BYTES + 2) as u32)]);
                assert_eq!(&*first.added_cells, &[a, b, c]);
            } else {
                assert_eq!(packer.done.len(), 3);
                assert_eq!(first.blob.len(), PACKET_BYTES);
                assert_eq!(&first.blob[..16], &[1; 16]);
                assert_eq!(&*first.added_cells, &[a, b]);
                assert_eq!(packer.done[1].blob, [3; 16]);
                assert_eq!(&*packer.done[1].added_cells, &[c]);
                assert_eq!(packer.done[2].blob, vec![4; PACKET_BYTES + 2]);
                assert_eq!(packer.done[2].regions[2], [(0, 0, (PACKET_BYTES + 2) as u32)]);
            }
        }
    }

    #[test]
    fn packets_coalesce_latest_bytes_of_overlapping_writes_on_every_target() {
        let mut rng = Rng(83);
        for whole in [false, true] {
            let mut packer = Packer { whole, ..Default::default() };
            let mut writes = Vec::new();
            let mut expected = [vec![0; 1024], vec![0; 1024], vec![0; 1024]];
            for step in 0..8000 {
                let dst = rng.next(896);
                let n = rng.next(129);
                let data = (0..n).map(|i| (step + i) as u8).collect::<Vec<_>>();
                let t = rng.next(3);
                expected[t][dst..dst + n].copy_from_slice(&data);
                writes.push(Write { target: [Target::Nodes, Target::Mats, Target::Normals][t], offset: dst as u64, data });
            }
            // Disjoint, oversized writes force a packet boundary unless
            // these bytes must reach the GPU atomically with new corners.
            for t in [Target::Mats, Target::Normals] {
                writes.push(Write { target: t, offset: 1024, data: vec![77; PACKET_BYTES] });
            }
            expected[1].extend(std::iter::repeat_n(77, PACKET_BYTES));
            expected[2].extend(std::iter::repeat_n(77, PACKET_BYTES));
            packer.batch(&writes, Vec::new());
            assert_eq!(packer.done.len() == 1, whole);
            let mut actual = expected.clone().map(|mut v| { v.fill(0); v });
            for packet in &packer.done {
                let mut used = 0;
                for (list, bytes) in packet.regions.iter().zip(&mut actual) {
                    let mut end = None;
                    for &(src, dst, len) in list {
                        assert!(end.is_none_or(|earlier| earlier < dst), "adjacent spans should coalesce");
                        assert_eq!(src, used);
                        end = Some(dst + len as u64);
                        used += len;
                        bytes[dst as usize..dst as usize + len as usize]
                            .copy_from_slice(&packet.blob[src as usize..used as usize]);
                    }
                }
                assert_eq!(used as usize, packet.blob.len());
            }
            for (target, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                let mismatch = actual.iter().zip(expected).position(|(got, want)| got != want);
                assert_eq!(mismatch, None, "target {target} first differing byte");
            }
        }
    }

    /// Every unit of a `NodeAlloc` is either in a block given out or free,
    /// never both; what it says of each page's longest run is true.
    fn check(a: &NodeAlloc, held: &[(u32, usize)], cap: usize, fixed: usize) {
        let mut owned = vec![false; cap];
        owned[..fixed].fill(true);
        for &(o, n) in held {
            for u in o as usize..o as usize + n {
                assert!(!owned[u], "unit {u} given out twice");
                owned[u] = true;
            }
        }
        for (u, &o) in owned.iter().enumerate() {
            assert_eq!(a.bits[u / 64] >> (u % 64) & 1 == 1, o, "unit {u}");
        }
        for page in 0..a.run.len() {
            assert_eq!(a.scan(page, 0).1.min(u16::MAX as usize) as u16, a.run[page], "page {page}");
        }
    }

    #[test]
    fn node_blocks_never_overlap_and_all_come_back() {
        let (cap, fixed) = (10_000usize, 1_500usize);
        let mut a = NodeAlloc::new(fixed as u32, cap as u32, 9);
        let mut rng = Rng(7);
        let mut held: Vec<(u32, usize)> = Vec::new();
        for step in 0..60_000 {
            if held.is_empty() || rng.next(100) < 55 {
                let n = 1 + rng.next(64);
                if let Some(o) = a.alloc(n, rng.next(cap) as u32) {
                    assert!(o as usize >= fixed && o as usize + n <= cap);
                    held.push((o, n));
                }
            } else {
                let (o, n) = held.swap_remove(rng.next(held.len()));
                a.free(o, n);
            }
            if step % 2_000 == 0 {
                check(&a, &held, cap, fixed);
            }
        }
        check(&a, &held, cap, fixed);
        // a block lands in its hint's page when there is room there
        for (o, n) in held.drain(..) {
            a.free(o, n);
        }
        check(&a, &held, cap, fixed);
        let o = a.alloc(64, 5_000).unwrap();
        assert_eq!(o >> 9, 5_000 >> 9);
        // and when everything is given back, everything can be had again
        a.free(o, 64);
        let mut got = 0;
        while a.alloc(64, 0).is_some() {
            got += 64;
        }
        // (a page holds 512 units; the last is cut short by the buffer's end)
        assert!(got >= (cap - fixed) / 512 * 512 - 512, "{got}");
    }

    #[test]
    fn a_built_block_across_pages_is_freed_whole() {
        // the tree as built is not laid out in pages
        let mut a = NodeAlloc::new(2_000, 4_096, 10);
        a.free(500, 60); // within a page
        a.free(1_000, 48); // across the boundary at 1024
        for u in 0..4_096usize {
            let want = (500..560).contains(&u) || (1_000..1_048).contains(&u) || u >= 2_000;
            assert_eq!(a.bits[u / 64] >> (u % 64) & 1 == 0, want, "unit {u}");
        }
        // each page's longest run: the 60; the 48 the build left at the
        // second page's end (24 of the freed block lie before them, apart);
        // a page untouched
        assert_eq!(a.run[0], 60);
        assert_eq!(a.run[1], 48);
        assert_eq!(a.run[2], 1_024);
        // and the pieces are found again: one of 24 in each of two pages
        assert_eq!(a.alloc(24, 1_000), Some(1_000));
        assert_eq!(a.alloc(24, 1_024), Some(1_024));
    }

    #[test]
    fn dense_wind_payloads_can_cross_the_64_unit_run_boundary() {
        // The nearest pages have 64 units free. Only a more distant
        // page can hold the 64 leaves with wind masks together.
        let page = 1024 * MAT_UNIT as u32;
        let mut a = MatAlloc::new(3 * page, 4 * page);
        for p in 0..3 {
            a.free(p * page, 64 * MAT_UNIT);
        }
        let saved = (a.occupied(), a.bytes);
        let base = a.alloc(64 * 72, 0).unwrap();
        assert_eq!(base, 3 * page);
        for i in (0..64).rev() {
            a.free(base + i * 72, 72);
        }
        assert_eq!((a.occupied(), a.bytes), saved);
    }

    #[test]
    fn tight_material_buffers_track_the_last_partial_unit_without_overallocating() {
        for cap in [0u32, 4, 60, 64, 68, 124, 65_536 + 44] {
            for used in cap.saturating_sub(3)..=cap {
                let mut a = MatAlloc::new(used, cap);
                assert_eq!(a.bytes, used as usize);
                assert_eq!(a.occupied(), cap as usize);
                assert_eq!(a.top(), cap as usize);
                assert_eq!(a.alloc(1, 0), None);
                // The last leaf can straddle the allocator's final unit.
                let leaf = used.min(63);
                a.free(used - leaf, leaf as usize);
                a.free(0, (used - leaf) as usize);
                assert_eq!((a.occupied(), a.bytes), (0, 0));
                for _ in 0..cap / 64 {
                    assert!(a.alloc(64, cap).is_some());
                }
                let tail = (cap % 64) as usize;
                assert_eq!(a.alloc(tail + 1, cap), None);
                if tail > 0 {
                    assert_eq!(a.alloc(tail, cap), Some(cap - tail as u32));
                    assert_eq!(a.alloc(1, cap), None);
                }
                assert_eq!((a.occupied(), a.bytes), (cap as usize, cap as usize));
            }
        }
    }

    #[test]
    fn materials_come_back_a_leaf_at_a_time() {
        let cap = 64 * 4_000u32;
        // (the build ends part of the way into a unit)
        let used = 64 * 1_000 + 20;
        let mut a = MatAlloc::new(used, cap);
        let mut rng = Rng(11);
        // runs given out: each a list of its leaves (offset, bytes)
        let mut runs: Vec<Vec<(u32, usize)>> = Vec::new();
        let mut owner = vec![false; cap as usize];
        owner[..used as usize].fill(true);
        for _ in 0..40_000 {
            if runs.is_empty() || rng.next(100) < 50 {
                // a block's leaves: one run, cut into leaves of 1..=64
                let leaves = 1 + rng.next(24);
                let sizes: Vec<usize> = (0..leaves).map(|_| 1 + rng.next(64)).collect();
                let total: usize = sizes.iter().sum();
                if let Some(off) = a.alloc(total, rng.next(cap as usize) as u32) {
                    assert_eq!(off % 64, 0);
                    assert!(off >= used.div_ceil(64) * 64 && off as usize + total <= cap as usize);
                    let mut at = off;
                    let mut run = Vec::new();
                    for n in sizes {
                        for b in at as usize..at as usize + n {
                            assert!(!owner[b], "byte {b} given out twice");
                            owner[b] = true;
                        }
                        run.push((at, n));
                        at += n as u32;
                    }
                    runs.push(run);
                }
            } else {
                // a leaf goes (it was refined), or a whole block does
                let r = rng.next(runs.len());
                let k = if rng.next(3) == 0 { runs[r].len() } else { 1 };
                for _ in 0..k {
                    let i = rng.next(runs[r].len());
                    let (o, n) = runs[r].swap_remove(i);
                    a.free(o, n);
                    owner[o as usize..o as usize + n].fill(false);
                }
                if runs[r].is_empty() {
                    runs.swap_remove(r);
                }
            }
        }
        // a unit is held exactly while any byte of it is some leaf's
        let held = |a: &MatAlloc, u: usize| a.units.bits[u / 64] >> (u % 64) & 1 == 1;
        for u in 0..(cap as usize / 64) {
            let bytes = owner[u * 64..(u + 1) * 64].iter().filter(|&&o| o).count();
            assert_eq!(a.live[u] as usize, bytes, "unit {u}");
            assert_eq!(held(&a, u), bytes > 0, "unit {u}");
        }
        // the build's own bytes go the same way: leaf by leaf
        a.free(64 * 10 + 5, 59);
        assert!(held(&a, 10));
        a.free(64 * 10, 5);
        assert!(!held(&a, 10));
        a.free(64 * 1_000, 20);
        assert!(!held(&a, 1_000));
    }
}

#[cfg(test)]
mod shift_tests {
    use super::*;
    use crate::edit::Edited;
    use crate::material::Material;
    use crate::source::RegionClass;
    use crate::world::{build_world, compare_trees, empty_when_refined, leaf_bytes, World};

    const STONE: u8 = 1;
    const WATER: u8 = 2;
    const DEPTH: u32 = 6;
    /// The tree's root, its shift cell, and voxels to the metre.
    const ROOT: i64 = 4096;
    const CELL: i64 = ROOT / 16;
    const UNITS: f64 = 16.0;
    /// A voxel is a pixel at 100 voxels: cells of 4 from 400, of 16 from 1600.
    const ANGLE: f64 = 0.01;

    /// Rolling ground, solid all the way down, with water standing in
    /// its hollows: the same world wherever it is asked about, and one
    /// that fills the top of a tree with every kind of node - sky that
    /// is no node at all, ground that is one block a quarter of the root
    /// wide, and the surface between them.
    ///
    /// (One material of ground. With snow above a line - two opaque
    /// materials, one over the other, in ground the source calls solid -
    /// a streamed tree and a fresh one differ with no shift at all, by
    /// `compare_trees`: near the camera a block of 64 solid parts, stone
    /// the source called solid and snow that was sampled, is made one
    /// block of the commoner, as the builder makes it there; from further
    /// off the streamed tree still has that one block where a build has
    /// the parts, and the comparison allows that only where no part is
    /// one the source called solid something else. The procedural ground is
    /// a shell and is never called solid. Found here, 2026-12-10, and
    /// left: it is not a shift's.)
    struct Hills;

    impl Hills {
        const LOW: f64 = 2100.0 - 150.0 - 70.0;
        const HIGH: f64 = 2100.0 + 150.0 + 70.0;
        /// Water stands to here wherever the ground is lower.
        const SEA: i64 = 1990;

        /// The highest and lowest the two waves stand over the columns
        /// `x..x + n` and `z..z + n`.
        fn waves(x: i64, z: i64, n: i64) -> ((f64, f64), (f64, f64)) {
            let over = |from: i64, period: f64| {
                (from..from + n).map(|v| (v as f64 / period).sin()).fold((f64::MIN, f64::MAX), |(hi, lo), s| (hi.max(s), lo.min(s)))
            };
            (over(x, 140.0), over(z, 95.0))
        }

        fn height(wx: f64, wz: f64) -> f64 {
            2100.0 + 150.0 * wx + 70.0 * wz
        }
    }

    impl VoxelSource for Hills {
        fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
            // (the waves' own bounds for a large region: a look at every
            // column of it is no quicker than building it)
            let (low, high) = if s > 64 {
                (Self::LOW, Self::HIGH)
            } else {
                let ((xh, xl), (zh, zl)) = Self::waves(o[0], o[2], s);
                (Self::height(xl, zl), Self::height(xh, zh))
            };
            let top = o[1] + s - 1;
            if (top as f64) < low {
                RegionClass::Solid(STONE)
            } else if (o[1] as f64) < high {
                RegionClass::Mixed
            } else if top < Self::SEA {
                RegionClass::Solid(WATER)
            } else if o[1] >= Self::SEA {
                RegionClass::Empty
            } else {
                RegionClass::Mixed
            }
        }

        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _normal: &mut [f32; 3]) -> u64 {
            // a cell is ground if any voxel of it is - it is under the
            // highest the ground stands over it - and else water, if it
            // is under the water's level
            let xs: [f64; 4] = std::array::from_fn(|i| Self::waves(o[0] + i as i64 * cell, 0, cell).0 .0);
            let zs: [f64; 4] = std::array::from_fn(|k| Self::waves(0, o[2] + k as i64 * cell, cell).1 .0);
            let mut mask = 0u64;
            for bit in 0..64usize {
                let (i, j, k) = (bit & 3, (bit >> 2) & 3, bit >> 4);
                let y = o[1] + j as i64 * cell;
                if (y as f64) < Self::height(xs[i], zs[k]) {
                    mask |= 1u64 << bit;
                    mats[bit] = STONE;
                } else if y < Self::SEA {
                    mask |= 1u64 << bit;
                    mats[bit] = WATER;
                }
            }
            mask
        }
    }

    fn registry() -> MaterialRegistry {
        let mut reg = MaterialRegistry::new();
        reg.set(STONE, "stone", Material::solid([0.4, 0.38, 0.35], 0.1, 0.1));
        reg.set(WATER, "water", Material::clear([0.02, 0.05, 0.06], [0.4, 0.1, 0.05], 0.02));
        reg
    }

    #[test]
    fn streamed_parents_keep_thin_interfaces_until_replaced() {
        let stone = GpuNode {
            mask: [u32::MAX; 2],
            base: STONE.into(),
            meta: meta_of([0.4; 3], META_HOMOG, 0, RES_EXACT),
        };
        let water = GpuNode {
            base: WATER.into(),
            meta: meta_of([0.02; 3], META_HOMOG, 2, RES_EXACT),
            ..stone
        };
        let parent = |a, b| GpuNode {
            meta: summed(&[a, b], &[0, 0], 3).0,
            mask: [3, 0],
            base: 0,
        };
        let edge = parent(stone, water);
        let bit = interface_bit(1, 2, 0);
        assert_ne!(bit, 0);
        assert_eq!(packed_class(edge.meta), bit);
        assert_eq!(packed_class(parent(edge, stone).meta), bit);
        assert_eq!(packed_class(parent(stone, stone).meta), 0);
        assert_eq!(packed_class(parent(water, water).meta), 2);
    }

    /// The tree's anchor for a camera (metres), with its window at
    /// `corner`: as `TreeDesc::anchor` has it after the shifts.
    fn anchor(cam: [f64; 3], corner: [i64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|a| cam[a] * UNITS + (0.0 - corner[a] as f64))
    }

    fn fresh(content: &Arc<dyn VoxelSource + Send + Sync>, cam: [f64; 3], corner: [i64; 3]) -> World {
        fresh_at(content, cam, corner, ANGLE)
    }

    fn fresh_at(content: &Arc<dyn VoxelSource + Send + Sync>, cam: [f64; 3], corner: [i64; 3], angle: f64) -> World {
        build_world(
            &Windowed::new(content.clone(), corner),
            &BuildParams { depth: DEPTH, anchor_vox: anchor(cam, corner), gen_angle: angle, prefabs: None },
            &registry(),
        )
    }

    /// The buffers as whoever draws the tree has them: what the world
    /// was built as, and every packet since, applied in order.
    struct Drawn {
        nodes: Vec<u8>,
        mats: Vec<u8>,
        normals: Vec<u8>,
        /// The corners the last shift's packet said.
        corners: Vec<[i64; 3]>,
        /// The highest tops any packet has said.
        tops: Vec<i64>,
        shifts: usize,
        prefix: usize,
    }

    impl Drawn {
        fn of(world: &World, node_cap: u32, mat_cap: u32) -> Self {
            let mut nodes: Vec<u8> = bytemuck::cast_slice(&world.nodes).to_vec();
            nodes.resize(node_cap as usize * 16, 0);
            let mut mats: Vec<u8> = bytemuck::cast_slice(&world.materials_packed).to_vec();
            mats.resize(mat_cap as usize, 0);
            let mut normals: Vec<u8> = bytemuck::cast_slice(&world.normals_packed).to_vec();
            normals.resize(node_cap as usize * 2, 0);
            Self { nodes, mats, normals, corners: vec![[0; 3]], tops: Vec::new(), shifts: 0, prefix: 0 }
        }

        fn apply(&mut self, p: &Packet) {
            for (t, list) in p.regions.iter().enumerate() {
                let buf = match t {
                    0 => &mut self.nodes,
                    1 => &mut self.mats,
                    _ => &mut self.normals,
                };
                for &(src, dst, len) in list {
                    let (src, dst, len) = (src as usize, dst as usize, len as usize);
                    buf[dst..dst + len].copy_from_slice(&p.blob[src..src + len]);
                }
            }
            if let Some(tops) = &p.tops {
                self.tops = tops.clone();
            }
            if let Some(c) = &p.corners {
                self.corners = c.clone();
                self.shifts += 1;
            }
        }

        fn node(&self, i: u32) -> GpuNode {
            bytemuck::pod_read_unaligned(&self.nodes[i as usize * 16..i as usize * 16 + 16])
        }

        fn normal(&self, i: u32) -> u16 {
            u16::from_le_bytes([self.normals[i as usize * 2], self.normals[i as usize * 2 + 1]])
        }
    }

    /// One node of a tree, by its place: everything a tree is, with no
    /// word of where in the buffers it lies. An interior node by its
    /// mask alone (what its record says of its colour is a summary, and
    /// of when it was written: `summed`); a block by all it holds - a
    /// leaf's materials, byte for byte.
    #[derive(PartialEq, Eq, Debug, Clone)]
    struct Placed {
        origin: [i64; 3],
        size: i64,
        mask: u64,
        /// (a block's: its meta, its normal, its material or materials)
        block: Option<(u32, u16, Vec<u8>)>,
    }

    /// A tree by its places.
    struct Layout {
        /// Node by node, in the order of their places.
        placed: Vec<Placed>,
        /// Records below the root, and the leaves' material bytes.
        records: usize,
        bytes: usize,
    }

    /// The tree drawn from `root`.
    fn laid_out(d: &Drawn, root: u32, root_size: i64) -> Layout {
        let mut out = Vec::new();
        let (mut records, mut bytes) = (0usize, 0usize);
        let mut stack = vec![(root, [0i64; 3], root_size)];
        while let Some((idx, origin, size)) = stack.pop() {
            let n = d.node(idx);
            let mask = mask_of(&n);
            if !is_inner(&n) {
                let payload = if n.meta & META_LEAF != 0 {
                    let len = leaf_bytes(mask, n.meta);
                    if n.base as usize >= d.prefix {
                        bytes += len;
                    }
                    if n.has_direct_material() {
                        vec![n.base as u8]
                    } else {
                        n.leaf_payload(&d.mats).to_vec()
                    }
                } else {
                    vec![n.base as u8]
                };
                out.push(Placed { origin, size, mask, block: Some((n.meta, d.normal(idx), payload)) });
                continue;
            }
            out.push(Placed { origin, size, mask, block: None });
            records += mask.count_ones() as usize;
            let cell = size / 4;
            // (pushed last first, to come off the stack in the order of the bits)
            for bit in (0..64i64).rev().filter(|b| mask >> b & 1 == 1) {
                let child = n.base + (mask & ((1u64 << bit) - 1)).count_ones();
                stack.push((child, [origin[0] + (bit & 3) * cell, origin[1] + ((bit >> 2) & 3) * cell, origin[2] + (bit >> 4) * cell], cell));
            }
        }
        Layout { placed: out, records, bytes: bytes + d.prefix }
    }

    struct Rig {
        content: Arc<dyn VoxelSource + Send + Sync>,
        streamer: Streamer,
        drawn: Drawn,
        cam: [f64; 3],
    }

    impl Rig {
        /// A tree built for `cam` (metres) and handed to a streamer that
        /// keeps exactly what a build makes (no hysteresis).
        fn new(content: Arc<dyn VoxelSource + Send + Sync>, cam: [f64; 3]) -> Self {
            Self::with_room(content, cam, None)
        }

        fn with_room(content: Arc<dyn VoxelSource + Send + Sync>, cam: [f64; 3], extra: Option<u32>) -> Self {
            Self::with_limits(content, cam, extra, None)
        }

        fn with_limits(
            content: Arc<dyn VoxelSource + Send + Sync>,
            cam: [f64; 3],
            extra: Option<u32>,
            extra_mats: Option<u32>,
        ) -> Self {
            let world = fresh(&content, cam, [0; 3]);
            Self::start_world(content, cam, extra, extra_mats, world, SharedMaterials::default())
        }

        fn start_world(
            content: Arc<dyn VoxelSource + Send + Sync>,
            cam: [f64; 3],
            extra: Option<u32>,
            extra_mats: Option<u32>,
            world: World,
            dictionary: SharedMaterials,
        ) -> Self {
            let built = world.nodes.len() as u32;
            let node_cap = built + extra.unwrap_or(built * 7 + 4096);
            let mat_cap = extra_mats.map_or(world.material_count as u32 * 8 + (1 << 16), |n| {
                world.materials_packed.len() as u32 * 4 + n
            });
            let mut drawn = Drawn::of(&world, node_cap, mat_cap);
            drawn.prefix = dictionary.len();
            let normals: Vec<u16> = bytemuck::cast_slice(&world.normals_packed).to_vec();
            let streamer = Streamer::from_shared(StreamInit {
                nodes: world.nodes,
                normals,
                mats_used: world.material_count as u32,
                node_cap,
                mat_cap,
                trees: vec![TreeDesc {
                    root: 0,
                    depth: DEPTH,
                    source: content.clone(),
                    corner: [0; 3],
                    units_per_m: UNITS,
                    offset: [0.0; 3],
                    prefabs: None,
                }],
                registry: registry(),
                gen_angle: ANGLE,
                built_for: cam,
                hysteresis: Some(1.0),
            }, Vec::new(), dictionary);
            let mut rig = Self { content, streamer, drawn, cam };
            rig.settle();
            rig
        }

        /// Say the camera, as a viewer does every frame, and take what
        /// the streamer sends, until it has no more to do.
        ///
        /// ... for a camera that is at rest, which the streamer takes one
        /// to be once it has been said in the same place for a twentieth
        /// of a second (`set_camera`): until then it prepares for where
        /// the camera's last velocity would carry it - here, where a step
        /// is 80 voxels in 6 ms, the full 64 m ahead, which is a quarter
        /// of this tree. A world this small it can settle for *that*
        /// camera inside the twentieth, and did, one run in eight: the
        /// tree was then finer ahead than a build at the camera. So no
        /// sooner than a tenth of a second.
        fn settle(&mut self) {
            let t0 = std::time::Instant::now();
            loop {
                self.frame();
                if self.streamer.settled() && t0.elapsed().as_millis() > 100 {
                    break;
                }
                assert!(t0.elapsed().as_secs() < 300, "the streamer did not settle");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }

        fn frame(&mut self) {
            self.streamer.set_camera(self.cam);
            for p in self.streamer.drain(usize::MAX) {
                self.drawn.apply(&p);
            }
        }

        fn corner(&self) -> [i64; 3] {
            self.streamer.corner(0)
        }

        /// With the camera at rest nothing is refined or made coarse,
        /// and what is built is built because a shift asked for it: no
        /// slot had to be found by what came up against its faces. (A
        /// region a shift forgot to have built is found so, in ground
        /// that is all of a piece, and the tree comes right without it.)
        fn only_shifted(&self) {
            let st = self.streamer.stats();
            let n = |c: &AtomicU64| c.load(Ordering::Relaxed);
            assert_eq!((n(&st.refined), n(&st.coarsened), n(&st.probed)), (0, 0, 0), "refined, made coarse, found by a probe");
            assert!(n(&st.rebuilt) > 0);
        }

        /// The settled tree is right, in every way there is to ask:
        /// - what was sent to be drawn is the streamer's own tree, record
        ///   for record, and says the corner it has;
        /// - it is the tree a fresh build makes at that corner: by
        ///   `compare_trees`, as `--stream-test` asks it, and (`exactly`)
        ///   node for node and material for material by place - which a
        ///   tree that has only been shifted is, and one that has been
        ///   refined and made coarse again need not be;
        /// - nothing has been lost of the buffers: the nodes and material
        ///   bytes in use are those the tree holds, to the last one.
        ///
        /// Gives back the tree by its places.
        fn check(&mut self, exactly: bool) -> Vec<Placed> {
            self.check_at(exactly, ANGLE)
        }

        fn check_at(&mut self, exactly: bool, angle: f64) -> Vec<Placed> {
            let corner = self.corner();
            assert_eq!(self.drawn.corners, vec![corner], "the corner the packets said");
            let Layout { placed, records, bytes } = laid_out(&self.drawn, 0, ROOT);
            // (every record that can be reached, as the streamer has it)
            self.streamer.with_nodes(|nodes| {
                let mut stack = vec![0u32];
                while let Some(i) = stack.pop() {
                    let (a, b) = (nodes[i as usize], self.drawn.node(i));
                    assert_eq!((a.mask, a.base, a.meta), (b.mask, b.base, b.meta), "record {i} as drawn");
                    if is_inner(&a) {
                        stack.extend((0..mask_of(&a).count_ones()).map(|k| a.base + k));
                    }
                }
            });
            let world = fresh_at(&self.content, self.cam, corner, angle);
            let src = Windowed::new(self.content.clone(), corner);
            let reg = registry();
            let mut padding = |origin: [i64; 3], size: i64| empty_when_refined(&src, &reg, origin, size, 4);
            let compared =
                self.streamer.with_nodes(|n| compare_trees(n, 0, None, &world.nodes, 0, None, ROOT, &mut padding));
            assert!(compared.is_ok(), "at corner {corner:?}: {}", compared.unwrap_err());
            if exactly {
                let built = Drawn::of(&world, world.nodes.len() as u32, world.material_count as u32);
                let want = laid_out(&built, 0, ROOT);
                for (a, b) in placed.iter().zip(&want.placed) {
                    assert_eq!(a, b, "at corner {corner:?}, the streamed tree and the fresh one");
                }
                assert_eq!(placed.len(), want.placed.len());
            }
            let st = self.streamer.stats();
            assert_eq!(st.nodes_used.load(Ordering::Relaxed), 1 + records, "nodes in use against records in the tree");
            assert_eq!(st.mats_used.load(Ordering::Relaxed), bytes, "material bytes in use against the leaves'");
            assert_eq!(st.out_of_space.load(Ordering::Relaxed), 0);
            placed
        }
    }

    /// Over the middle of the first window, some way above the ground.
    fn start() -> [f64; 3] {
        [2090.0 / UNITS, 2300.0 / UNITS, 2010.0 / UNITS]
    }

    #[test]
    fn shared_materials_survive_window_shifts_edits_and_reuse() {
        let edits = Arc::new(Edited::new(Arc::new(Hills)));
        let source: Arc<dyn VoxelSource + Send + Sync> = edits.clone();
        let mut world = fresh(&source, start(), [0; 3]);
        let before = world.material_count;
        let shared = SharedMaterials::pack(&mut world, 4096, 1);
        assert!(shared.len() > 0 && world.material_count < before);
        let prefix = bytemuck::cast_slice::<_, u8>(&world.materials_packed)[..shared.len()].to_vec();
        let mut rig = Rig::start_world(source, start(), None, None, world, shared);
        rig.check(true);
        for x in [1, -1, -2, 2] {
            rig.streamer.shift(0, [x, 0, 0]);
            rig.settle();
            rig.check(true);
            assert_eq!(rig.drawn.mats[..prefix.len()], *prefix);
        }
        let pos = [2102, 2318, 2012];
        edits.edit(|layer| layer.set(pos, STONE));
        let (lo, hi) = Edited::reach(pos, pos);
        rig.streamer.rebuild_world(lo, hi);
        rig.settle();
        rig.check(false);
        for angle in [ANGLE * 1.5, ANGLE * 0.8, ANGLE] {
            rig.streamer.set_generation_angle(angle);
            rig.settle();
            rig.check_at(false, angle);
            assert_eq!(rig.drawn.mats[..prefix.len()], *prefix);
        }
    }

    #[test]
    fn generation_angle_tracks_a_stationary_resize_and_returns_to_the_original_cut() {
        let mut rig = Rig::new(Arc::new(Hills), start());
        let original = rig.check(true);
        for angle in [ANGLE, 0., -1., f64::NAN, f64::INFINITY] {
            rig.streamer.set_generation_angle(angle);
            assert!(rig.streamer.settled());
        }
        let finer = ANGLE * 900. / 1388.;
        rig.streamer.set_generation_angle(finer);
        assert!(!rig.streamer.settled());
        rig.settle();
        assert!(rig.check_at(false, finer).len() > original.len());
        rig.streamer.set_generation_angle(finer);
        assert!(rig.streamer.settled());
        rig.streamer.set_generation_angle(ANGLE);
        rig.settle();
        rig.check(false);
        let stats = rig.streamer.stats();
        assert!(stats.refined.load(Ordering::Relaxed) > 0);
        assert!(stats.coarsened.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn generation_angle_coalesces_while_edits_and_window_moves_remain_owed() {
        let edits = Arc::new(Edited::new(Arc::new(Hills)));
        let mut rig = Rig::new(edits.clone(), start());
        rig.streamer.pause(true);
        let p = [2130, 2400, 1980];
        edits.edit(|layer| layer.set(p, STONE));
        let (lo, hi) = Edited::reach(p, p);
        rig.streamer.rebuild_world(lo, hi);
        rig.streamer.shift(0, [1, 0, 0]);
        for height in 900..=1200 {
            rig.streamer.set_generation_angle(ANGLE * 900. / height as f64);
        }
        assert!(!rig.streamer.settled());
        rig.streamer.pause(false);
        rig.settle();
        assert_eq!(rig.corner(), [CELL, 0, 0]);
        rig.check_at(false, ANGLE * 900. / 1200.);
        assert!(rig.streamer.stats().rebuilt.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn generation_angle_accepts_edits_while_an_old_batch_is_in_flight() {
        use std::sync::mpsc::{channel, Receiver, Sender};
        use std::time::Duration;

        struct Delayed {
            armed: AtomicBool,
            reached: Sender<()>,
            resume: Mutex<Receiver<()>>,
        }
        impl VoxelSource for Delayed {
            fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
                Hills.classify(o, s)
            }
            fn sample_block(&self, o: [i64; 3], c: i64, m: &mut [u8; 64], n: &mut [f32; 3]) -> u64 {
                if self.armed.swap(false, Ordering::Relaxed) {
                    self.reached.send(()).unwrap();
                    self.resume.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Hills.sample_block(o, c, m, n)
            }
        }
        let (reached, started) = channel();
        let (release, resume) = channel();
        let source = Arc::new(Delayed { armed: AtomicBool::new(false), reached, resume: Mutex::new(resume) });
        let edits = Arc::new(Edited::new(source.clone()));
        let mut rig = Rig::new(edits.clone(), start());
        source.armed.store(true, Ordering::Relaxed);
        rig.streamer.set_generation_angle(ANGLE * 0.7);
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        rig.streamer.set_generation_angle(ANGLE);
        let p = [2130, 2400, 1980];
        edits.edit(|layer| layer.set(p, STONE));
        let (lo, hi) = Edited::reach(p, p);
        rig.streamer.rebuild_world(lo, hi);
        release.send(()).unwrap();
        rig.settle();
        rig.check(false);
        assert!(rig.streamer.stats().rebuilt.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn shrinking_a_full_tree_releases_materials_and_resumes_refinement() {
        let mut rig = Rig::with_limits(Arc::new(Hills), start(), Some(0), Some(0));
        let initial = rig.check(true);
        let coarse = ANGLE * 1440. / 743.;
        rig.streamer.set_generation_angle(coarse);
        rig.settle();
        let smaller = rig.check_at(false, coarse);
        assert!(smaller.len() < initial.len());
        assert!(!rig.streamer.stats().constrained.load(Ordering::Relaxed));
        let intermediate = ANGLE * 1440. / 935.;
        rig.streamer.set_generation_angle(intermediate);
        rig.settle();
        let larger = rig.check_at(false, intermediate);
        assert!(larger.len() > smaller.len());
        assert!(rig.streamer.stats().refined.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn a_mixed_leaf_keeps_its_old_links_until_the_replacement_fits() {
        // The only coarsening in this tree needs a material allocation.
        // Nothing else can collapse first to free space.
        struct Patch;
        impl VoxelSource for Patch {
            fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
                let target = [2560, 2304, 1984];
                if (0..3).all(|i| o[i] < target[i] + 64 && o[i] + s > target[i]) {
                    RegionClass::Mixed
                } else {
                    RegionClass::Empty
                }
            }
            fn sample_block(&self, _: [i64; 3], _: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                for pair in mats.chunks_exact_mut(2) {
                    pair.copy_from_slice(&[STONE, WATER]);
                }
                u64::MAX >> 1
            }
        }
        for extra in [0, MAT_UNIT as u32] {
            let mut rig = Rig::with_limits(Arc::new(Patch), start(), Some(0), Some(extra));
            let initial = rig.check(true);
            let coarse = ANGLE * 4.;
            rig.streamer.set_generation_angle(coarse);
            let started = std::time::Instant::now();
            while !rig.streamer.settled() {
                rig.frame();
                assert!(rig.streamer.stats().out_of_space.load(Ordering::Relaxed) <= 2);
                assert!(started.elapsed().as_secs() < 5);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if extra == 0 {
                let stats = rig.streamer.stats();
                assert!((1..=2).contains(&stats.out_of_space.load(Ordering::Relaxed)));
                assert_eq!(stats.coarsened.load(Ordering::Relaxed), 0);
                assert_eq!(laid_out(&rig.drawn, 0, ROOT).placed, initial);
            } else {
                assert!(rig.check_at(false, coarse).len() < initial.len());
            }
        }
    }

    #[test]
    fn generation_angle_holds_at_memory_capacity_and_recovers_after_a_shrink() {
        for extra in [0, 1, 64, 128, 32 << 10] {
            let mut rig = Rig::with_room(Arc::new(Hills), start(), Some(extra));
            rig.streamer.set_generation_angle(ANGLE * 0.5);
            rig.settle();
            let stats = rig.streamer.stats();
            assert!(stats.constrained.load(Ordering::Relaxed));
            assert_eq!(stats.out_of_space.load(Ordering::Relaxed), 0);
            let passes = stats.passes.load(Ordering::Relaxed);
            rig.streamer.set_generation_angle(ANGLE * 0.5);
            rig.settle();
            assert_eq!(rig.streamer.stats().passes.load(Ordering::Relaxed), passes);
            rig.streamer.set_generation_angle(ANGLE);
            rig.settle();
            rig.check(false);
            if extra > 64 {
                assert!(!rig.streamer.stats().constrained.load(Ordering::Relaxed));
            }
        }
    }

    #[test]
    fn generation_angle_does_not_retry_an_oversized_probe_forever() {
        // Only the fine cut sees this 64-cube. It must be inserted as
        // one subtree beside its solid sibling, far larger than our pool.
        struct Hidden;
        impl VoxelSource for Hidden {
            fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
                if o == [2624, 2304, 1984] && s == 64 {
                    RegionClass::Solid(STONE)
                } else if self.kept_empty(o, s) {
                    RegionClass::Mixed
                } else {
                    RegionClass::Empty
                }
            }
            fn keeps_from(&self) -> i64 { 4 }
            fn kept_empty(&self, o: [i64; 3], s: i64) -> bool {
                let target = [2560, 2304, 1984];
                (0..3).all(|i| o[i] < target[i] + 64 && o[i] + s > target[i])
            }
            fn sample_block(&self, _: [i64; 3], c: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                mats.fill(STONE);
                if c == 1 { 0x5555_5555_5555_5555 } else { 0 }
            }
        }
        let mut rig = Rig::with_room(Arc::new(Hidden), start(), Some(128));
        rig.streamer.set_generation_angle(ANGLE * 0.5);
        let t = std::time::Instant::now();
        while !rig.streamer.settled() {
            rig.frame();
            assert!(t.elapsed().as_secs() < 5);
            assert!(rig.streamer.stats().out_of_space.load(Ordering::Relaxed) < 4);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(rig.streamer.stats().constrained.load(Ordering::Relaxed));
        rig.streamer.set_generation_angle(ANGLE);
        rig.settle();
        assert!(!rig.streamer.stats().constrained.load(Ordering::Relaxed));
    }

    /// A shift writes the top of a tree from its children's records,
    /// where a build has the children themselves: what `summed` makes of
    /// the records is what the build wrote - kind and class, the
    /// transparent material where there is one, the normal, and the
    /// colour to the last bit of each part (a record keeps eight of the
    /// root of each). Asked of every interior node of a tree as built,
    /// which is some thousands of them of every mix.
    #[test]
    fn a_nodes_record_is_summed_from_its_childrens_as_a_build_writes_it() {
        let world = fresh(&(Arc::new(Hills) as Arc<dyn VoxelSource + Send + Sync>), start(), [0; 3]);
        let normals: &[u16] = bytemuck::cast_slice(&world.normals_packed);
        let (mut inner, mut clear) = (0, 0);
        for (i, n) in world.nodes.iter().enumerate().filter(|(_, n)| is_inner(n)) {
            let (base, count) = (n.base as usize, mask_of(n).count_ones() as usize);
            let (meta, normal) = summed(&world.nodes[base..base + count], &normals[base..base + count], mask_of(n));
            let close = (0..3).all(|c| ((meta >> (8 * c)) & 0xFF).abs_diff((n.meta >> (8 * c)) & 0xFF) <= 1);
            assert!((meta ^ n.meta) & 0xFF00_0000 == 0 && close, "node {i}: {meta:08x} summed, {:08x} built", n.meta);
            assert_eq!(normal, normals[i], "node {i}");
            if n.meta & 0x0200_0000 != 0 {
                // (mostly transparent: its colour's low byte is the material)
                assert_eq!((meta & 0xFF, n.meta & 0xFF), (WATER as u32, WATER as u32), "node {i}");
                clear += 1;
            }
            inner += 1;
        }
        assert!(inner > 1000 && clear > 10, "{inner} interior nodes, {clear} of them mostly water");
    }

    #[test]
    fn a_window_shifted_is_a_fresh_build_there_and_the_same_tree_back() {
        let mut rig = Rig::new(Arc::new(Hills), start());
        let began = rig.check(true);
        // (the top of this tree is the mix the shift has to deal with)
        let kinds = rig.streamer.with_nodes(|n| {
            let root = n[0];
            let seconds = &n[root.base as usize..root.base as usize + mask_of(&root).count_ones() as usize];
            (mask_of(&root).count_ones(), seconds.iter().filter(|s| !is_inner(s)).count())
        });
        assert!(kinds.0 < 64 && kinds.1 > 0 && (kinds.1 as u32) < kinds.0, "empty slots, blocks and interior nodes among the root's children: {kinds:?}");
        let mut shifts = 0;
        for axis in 0..3 {
            for way in [1, -1] {
                let mut by = [0; 3];
                by[axis] = way;
                rig.streamer.shift(0, by);
                rig.settle();
                shifts += 1;
                assert_eq!(rig.corner(), by.map(|b| b as i64 * CELL));
                assert_eq!(rig.drawn.shifts, shifts, "one packet a shift");
                let there = rig.check(true);
                assert_ne!(there, began, "a tree a cell further on is another tree");
                rig.streamer.shift(0, by.map(|b| -b));
                rig.settle();
                shifts += 1;
                assert_eq!(rig.corner(), [0; 3]);
                assert_eq!(rig.drawn.shifts, shifts);
                let back = rig.check(true);
                assert_eq!(back.len(), began.len());
                for (a, b) in back.iter().zip(&began) {
                    assert_eq!(a, b, "there and back along axis {axis}, {way}: the tree it started as");
                }
            }
        }
        let st = rig.streamer.stats();
        assert_eq!(st.shifts.load(Ordering::Relaxed), 12);
        assert!(st.shift_queued.load(Ordering::Relaxed) >= 12 * 16);
        rig.only_shifted();
    }

    #[test]
    fn a_window_shifted_many_cells_at_once_or_right_away() {
        let mut rig = Rig::new(Arc::new(Hills), start());
        // on all three axes at once, and more than one cell
        rig.streamer.shift(0, [2, -1, 3]);
        rig.settle();
        assert_eq!(rig.corner(), [2 * CELL, -CELL, 3 * CELL]);
        rig.check(true);
        // two, with nothing built between them: what the first asked to
        // be built is carried by the second, or has left with it
        rig.streamer.pause(true);
        std::thread::sleep(std::time::Duration::from_millis(30));
        rig.streamer.shift(0, [-3, 0, 1]);
        rig.streamer.shift(0, [1, 2, -5]);
        rig.streamer.pause(false);
        rig.settle();
        assert_eq!(rig.corner(), [0, CELL, -CELL]);
        rig.check(true);
        // right out of what it held: nothing stays, everything is built
        rig.streamer.shift(0, [40, 0, -16]);
        rig.settle();
        assert_eq!(rig.corner(), [40 * CELL, CELL, -17 * CELL]);
        rig.check(true);
        assert_eq!(rig.drawn.shifts, 4);
        rig.only_shifted();
    }

    #[test]
    fn a_window_follows_the_camera() {
        // A 256 m tree keeps the camera centred on all three axes.
        let mut initial = start();
        initial[1] = ROOT as f64 * 0.5 / UNITS;
        let mut rig = Rig::new(Arc::new(Hills), initial);
        // Until it is told to, a window stays where it is.
        assert_eq!(rig.corner(), [0; 3]);
        rig.streamer.follow(0, true);
        rig.settle();
        // And when it is told to, with the camera where it stands well:
        // within three quarters of a cell of the middle on every axis.
        assert_eq!(rig.corner(), [0; 3]);
        assert_eq!(rig.streamer.stats().shifts.load(Ordering::Relaxed), 0);
        rig.check(true);
        // A straight flight of thirty cells, a third of a cell at a time
        // and not waited for: batches are in flight when a window comes
        // to be moved. Up a little as it goes, to cross cells that way.
        let from = rig.cam;
        let step = [CELL as f64 * 0.31 / UNITS, CELL as f64 * 0.02 / UNITS, -CELL as f64 * 0.17 / UNITS];
        for i in 1..=100 {
            rig.cam = [0, 1, 2].map(|a| from[a] + step[a] * i as f64);
            for _ in 0..3 {
                rig.frame();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            // (a few times on the way, at rest: the tree is right there too)
            if i % 25 == 0 {
                rig.settle();
                rig.check(false);
            }
        }
        rig.settle();
        let corner = rig.corner();
        // the camera is within three quarters of a cell of the window's
        // middle, including the two-cell climb.
        let at = anchor(rig.cam, corner);
        for a in 0..3 {
            assert!((at[a] - ROOT as f64 / 2.0).abs() <= CELL as f64 * FOLLOW_PAST, "axis {a}: {at:?} in a window at {corner:?}");
        }
        assert_eq!(corner, [31 * CELL, 2 * CELL, -17 * CELL]);
        // (how many moves that was goes with how the threads fell: one
        // for each cell crossed, if the streamer saw the camera in each)
        assert!(rig.streamer.stats().shifts.load(Ordering::Relaxed) >= 2);
        rig.check(false);
        // Jump from the top of the original volume to near its bottom,
        // crossing the signed origin in a single update.
        let near = CELL / 4;
        rig.cam[1] = (ROOT - near + 24) as f64 / UNITS;
        rig.settle();
        assert_eq!(rig.corner(), [31 * CELL, 8 * CELL, -17 * CELL]);
        assert!((anchor(rig.cam, rig.corner())[1] - ROOT as f64 * 0.5).abs() < CELL as f64 / 4.);
        rig.check(false);
        rig.cam[1] = (CELL + near - 24) as f64 / UNITS;
        rig.settle();
        assert_eq!(rig.corner(), [31 * CELL, -7 * CELL, -17 * CELL]);
        assert!((anchor(rig.cam, rig.corner())[1] - ROOT as f64 * 0.5).abs() < CELL as f64 / 4.);
        rig.check(false);
        rig.cam[1] = from[1] + step[1] * 100.0;
        rig.settle();
        assert_eq!(rig.corner(), corner);
        rig.check(false);
        // ... and held where it is when told to: the camera goes back,
        // and the window does not
        rig.streamer.follow(0, false);
        rig.cam = from;
        rig.settle();
        assert_eq!(rig.corner(), corner);
        rig.check(false);
        // then let go again, it is where the camera is, by one move
        let before = rig.drawn.shifts;
        rig.streamer.follow(0, true);
        rig.settle();
        assert_eq!(rig.corner(), [0; 3]);
        assert_eq!(rig.drawn.shifts, before + 1);
        rig.check(false);
    }

    /// The rule a window follows by, as the design has it for the test
    /// scene's two trees: where the scene starts, neither is moved; and
    /// each is moved when the camera is three quarters of a cell out, or
    /// within 1,024 m of the top or the bottom.
    #[test]
    fn the_rule_a_window_follows_by() {
        // (the detailed tree: 6.25 cm voxels, a root of 65.5 km, cells
        // of 4,096 m; the far one: 16 m, 4,194 km, 262 km)
        let (near, far) = ((1048576i64, 16.0), (262144i64, 1.0 / 16.0));
        let spawn_m = [30128.0, 1354.2, 30788.0];
        let far_offset = 129024.0;
        let in_near = |m: [f64; 3]| m.map(|c| c * 16.0);
        let in_far = |m: [f64; 3]| [m[0] / 16.0 + far_offset, m[1] / 16.0, m[2] / 16.0 + far_offset];
        assert_eq!(follow_by(in_near(spawn_m), near.0, near.1), [0; 3]);
        assert_eq!(follow_by(in_far(spawn_m), far.0, far.1), [0; 3]);
        // (the spawn is 0.64 of a cell from the middle on x: at nine
        // sixteenths it was moved)
        assert!(((spawn_m[0] - 32768.0) / 4096.0f64).abs() > 9.0 / 16.0);
        // three quarters of a cell out, and no sooner
        let mid = 32768.0;
        assert_eq!(follow_by(in_near([mid + 3071.0, 5000.0, mid]), near.0, near.1), [0; 3]);
        assert_eq!(follow_by(in_near([mid + 3073.0, 5000.0, mid - 3073.0]), near.0, near.1), [1, 0, -1]);
        // ... and by all the cells it takes, for a camera that has jumped
        assert_eq!(follow_by(in_near([mid + 4096.0 * 7.4, 5000.0, mid]), near.0, near.1), [7, 0, 0]);
        // where the window then stands, it stands well
        assert_eq!(follow_by(in_near([mid + 4096.0 * 0.4, 5000.0, mid]), near.0, near.1), [0; 3]);
        // on y: within 1,024 m of the bottom, a cell down - for both
        // trees, each by its own cell - and of the top, a cell up
        assert_eq!(follow_by(in_near([mid, 1025.0, mid]), near.0, near.1), [0; 3]);
        assert_eq!(follow_by(in_near([mid, 1023.0, mid]), near.0, near.1), [0, -1, 0]);
        assert_eq!(follow_by(in_far([mid, 1023.0, mid]), far.0, far.1), [0, -1, 0]);
        assert_eq!(follow_by(in_near([mid, 65536.0 - 1023.0, mid]), near.0, near.1), [0, 1, 0]);
        // (a camera below the window altogether: as many as leave a cell)
        assert_eq!(follow_by(in_near([mid, -5000.0, mid]), near.0, near.1), [0, -3, 0]);
        // moved so, the camera has a whole cell under it and is not
        // moved again; nor back, until it is as near the top
        let moved = follow_by(in_near([mid, 1023.0, mid]), near.0, near.1);
        let then = [mid, 1023.0 - moved[1] as f64 * 4096.0, mid];
        assert!(then[1] >= 4096.0);
        assert_eq!(follow_by(in_near(then), near.0, near.1), [0; 3]);
    }

    /// How high what a pass built reaches is said with its packets, when
    /// it is higher than anything built before: a tower put up in the
    /// air over the hills, and the streamer told.
    #[test]
    fn what_is_built_higher_is_said_with_its_packets() {
        let edits = Arc::new(Edited::new(Arc::new(Hills)));
        let mut rig = Rig::new(edits.clone(), start());
        let eye = rig.cam.map(|m| m * UNITS);
        let said = |rig: &Rig| rig.drawn.tops.first().copied().unwrap_or(i64::MIN);
        let before = said(&rig);
        let at = [eye[0] as i64 + 40, 3900, eye[2] as i64 - 30];
        edits.edit(|layer| layer.set(at, STONE));
        let (lo, hi) = Edited::reach(at, at);
        rig.streamer.rebuild(0, lo, hi);
        rig.settle();
        // (the voxel's own top, or its cell's)
        assert!(said(&rig) > before && said(&rig) > at[1], "said {} after {before}", said(&rig));
        assert!(said(&rig) <= at[1] + 64);
        rig.check(false);
    }

    #[test]
    fn an_empty_world_accepts_its_first_edited_voxel() {
        struct Air;
        impl VoxelSource for Air {
            fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
                RegionClass::Empty
            }
            fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                0
            }
        }

        let edits = Arc::new(Edited::new(Arc::new(Air)));
        let mut rig = Rig::new(edits.clone(), start());
        assert_eq!(rig.drawn.node(0).mask, [0; 2]);
        let at = start().map(|m| (m * UNITS) as i64);
        edits.edit(|layer| layer.set(at, STONE));
        let (lo, hi) = Edited::reach(at, at);
        rig.streamer.rebuild(0, lo, hi);
        rig.settle();

        assert!(rig.check(true).iter().any(|p| p.block.as_ref().is_some_and(|b| b.2 == [STONE])));
    }

    #[test]
    fn tight_streaming_pool_preserves_room_for_world_edits() {
        let edits = Arc::new(Edited::new(Arc::new(Hills)));
        let mut high = start();
        high[1] = 2880.0 / UNITS;
        let mut rig = Rig::with_room(edits.clone(), high, Some(32 << 10));
        let limited = |r: &Rig| r.streamer.stats().constrained.load(Ordering::Relaxed);
        assert!(!limited(&rig));
        rig.cam = start();
        rig.settle();
        assert!(limited(&rig));

        // Put a new sample beside the observer while splits are held.
        let p = [2130, 2400, 1980];
        edits.edit(|layer| layer.set(p, STONE));
        let (lo, hi) = Edited::reach(p, p);
        rig.streamer.rebuild(0, lo, hi);
        rig.settle();
        let tree = laid_out(&rig.drawn, 0, ROOT);
        assert!(tree.placed.iter().any(|node| {
            (0..3).all(|i| (node.origin[i]..node.origin[i] + node.size).contains(&p[i]))
                && node.block.as_ref().is_some_and(|b| b.2 == [STONE])
        }));
        assert_eq!(rig.streamer.stats().out_of_space.load(Ordering::Relaxed), 0);
        rig.cam = high;
        rig.settle();
        assert!(!limited(&rig));
        rig.check(false);
    }

    #[test]
    fn places_of_the_world_are_said_in_the_worlds_coordinates() {
        let edits = Arc::new(Edited::new(Arc::new(Hills)));
        let mut rig = Rig::new(edits.clone(), start());
        let eye = rig.cam.map(|m| m * UNITS);
        // a few voxels put in the air, with the streamer told where:
        // (in the air beside the camera; far off in the window; and
        // where the window is not yet, a cell past its edge)
        let put = |at: [i64; 3]| {
            edits.edit(|layer| {
                for d in 0..3 {
                    layer.set([at[0] + d, at[1], at[2]], STONE);
                }
            });
            Edited::reach(at, [at[0] + 2, at[1], at[2]])
        };
        let (near, far, beyond) = (
            [eye[0] as i64 + 40, 2400, eye[2] as i64 - 30],
            [eye[0] as i64 + 1500, 2500, eye[2] as i64 + 700],
            [ROOT + CELL / 2, 2500, eye[2] as i64],
        );
        let middle = |at: [i64; 3]| [at[0] as f64 + 1.5, at[1] as f64 + 0.5, at[2] as f64 + 0.5];
        assert!(rig.streamer.clearance_vox(middle(near)) > 0.0);
        for at in [near, far, beyond] {
            let (lo, hi) = put(at);
            rig.streamer.rebuild(0, lo, hi);
        }
        rig.settle();
        rig.check(false);
        assert_eq!(rig.streamer.clearance_vox(middle(near)), 0.0, "the voxels beside the camera are in the tree");
        assert_eq!(rig.streamer.clearance_vox(middle(far)), 0.0, "... and those far off, in a cell of it");
        let open = rig.streamer.clearance_vox(eye);
        assert!(open > 4.0, "the camera is in the open: {open}");
        // (the deepest of a hollow, thirty voxels under its water)
        let pool = [660.5, 1960.5, 448.5];
        assert!(rig.streamer.submerged(pool) && !rig.streamer.submerged(eye));
        // The window moved two cells on: the same places of the world
        // are asked about by the same numbers, and what was beyond the
        // window is in it, as the source has it now.
        rig.streamer.shift(0, [2, 0, -1]);
        rig.settle();
        rig.check(false);
        assert_eq!(rig.streamer.clearance_vox(middle(near)), 0.0);
        assert_eq!(rig.streamer.clearance_vox(middle(far)), 0.0);
        assert_eq!(rig.streamer.clearance_vox(middle(beyond)), 0.0, "what the window came to hold");
        assert_eq!(rig.streamer.clearance_vox(eye), open);
        assert!(rig.streamer.submerged(pool) && !rig.streamer.submerged(eye));
        // A change said with the window where it now is, and one said
        // in the same breath as a shift: built again where the tree has
        // them after it.
        let more = [eye[0] as i64 - 60, 2380, eye[2] as i64 + 20];
        let (lo, hi) = put(more);
        rig.streamer.rebuild(0, lo, hi);
        rig.settle();
        assert_eq!(rig.streamer.clearance_vox(middle(more)), 0.0);
        rig.check(false);
        let last = [eye[0] as i64 + 25, 2420, eye[2] as i64 + 90];
        rig.streamer.pause(true);
        std::thread::sleep(std::time::Duration::from_millis(30));
        let (lo, hi) = put(last);
        rig.streamer.rebuild(0, lo, hi);
        rig.streamer.shift(0, [-1, 1, 0]);
        rig.streamer.pause(false);
        rig.settle();
        assert_eq!(rig.corner(), [CELL, CELL, -CELL]);
        assert_eq!(rig.streamer.clearance_vox(middle(last)), 0.0, "a change still waiting when the window moved");
        rig.check(false);
    }

    /// The hills, with one voxel of stone in the air that shows in cells
    /// of four voxels and finer and in none coarser: what no source
    /// promises never to have (`Worker::emptied`) - a peak's last rock,
    /// in a block that has nothing in cells of sixteen.
    struct Speck {
        at: [i64; 3],
    }

    impl VoxelSource for Speck {
        fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
            if (0..3).all(|a| (o[a]..o[a] + s).contains(&self.at[a])) {
                RegionClass::Mixed
            } else {
                Hills.classify(o, s)
            }
        }

        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], normal: &mut [f32; 3]) -> u64 {
            let mut mask = Hills.sample_block(o, cell, mats, normal);
            if cell <= 4 && (0..3).all(|a| (o[a]..o[a] + 4 * cell).contains(&self.at[a])) {
                let c = [0, 1, 2].map(|a| ((self.at[a] - o[a]) / cell) as usize);
                let bit = c[0] + 4 * c[1] + 16 * c[2];
                mask |= 1u64 << bit;
                mats[bit] = STONE;
            }
            mask
        }
    }

    #[test]
    fn what_was_made_coarse_to_nothing_is_looked_into_again_across_a_shift() {
        let cam = start();
        // The speck: 1,350 voxels east of the camera, where a block of 64
        // is still built of its parts (cells of 16 begin at 1,600) - in
        // the air over ground that comes nowhere near its block or the
        // blocks about it, so that nothing ever comes up against a face
        // of an empty slot there, in a third-level node that has ground
        // in it and so stays whatever becomes of the speck.
        let (x, y) = (2090 + 1350, 2290);
        let z = (0..40)
            .map(|k| 2010 + (k - 20) * 16)
            .find(|&z| {
                let about = Hills::waves(x - 96, z - 96, 192);
                let node = Hills::waves(x.div_euclid(CELL) * CELL, z.div_euclid(CELL) * CELL, CELL);
                Hills::height(about.0 .0, about.1 .0) < 2150.0 && Hills::height(node.0 .0, node.1 .0) > 2060.0
            })
            .expect("a place for the speck");
        let at = [x, y, z];
        let mut rig = Rig::new(Arc::new(Speck { at }), cam);
        let speck = [at[0] as f64 + 0.5, at[1] as f64 + 0.5, at[2] as f64 + 0.5];
        let shows = |rig: &Rig| rig.streamer.clearance_vox(speck) == 0.0;
        rig.check(true);
        assert!(shows(&rig), "the speck is in the tree as built");
        // The camera goes 450 voxels west: the speck's block is made
        // coarse, to nothing. A build from there has nothing either.
        rig.cam = [cam[0] - 450.0 / UNITS, cam[1], cam[2]];
        rig.settle();
        rig.check(false);
        assert!(!shows(&rig), "... and out of it from further off");
        // The window moves a cell while the camera is there, and the
        // camera comes back: the speck is in the tree again, as a build
        // has it. (With the emptied slots dropped at a shift like the
        // rest of the planner's books, as this step was first written
        // down, it is not - `LV_SHIFT_FORGETS=1` drops them, and this
        // test then fails where it asks for the speck. Nothing but the
        // memory of that slot leads back into it.)
        rig.streamer.shift(0, [-1, 0, 0]);
        rig.settle();
        rig.check(false);
        rig.cam = cam;
        rig.settle();
        assert!(shows(&rig), "the speck, when the camera is back");
        rig.check(false);
    }
}
