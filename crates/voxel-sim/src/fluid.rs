//! Liquids that flow.
//!
//! A liquid is voxels like everything else: where it is, is written in the
//! world's edit layer, and what draws the world and what collides with it
//! read it from there. This is what moves it. There are two kinds:
//!
//! - A **body the world gives** - the lake of the scene's source, which is
//!   there however much runs out of it - and what has run out of it. Where
//!   the ground beside or under it is taken away it comes in: down first,
//!   then along whatever it can lie on, a voxel a step, and where it is
//!   shut in, up as far as its surface stands (its *head*). What it has
//!   filled is part of it and does the same.
//! - **Loose liquid** - poured, or left by something else - is a fixed
//!   amount. A voxel of it falls while it can, runs to a lower place
//!   beside it, and is pressed sideways by liquid standing on it; a voxel
//!   deep on level ground it lies still. Where it meets a body it joins
//!   it.
//!
//! Only voxels that may move are looked at: a liquid at rest costs
//! nothing, however much of it there is.
//!
//! Not yet: a body cut off from its source (dammed) goes on behaving as
//! one, and loose liquid does not find its level through a pipe.

use crate::app::{Plugin, Sim, StepSet, Time};
use crate::ecs::World;
use crate::voxels::{Phase, WorldVoxels, CHUNK};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use voxel_engine::edit::{EditLayer, Edited};

type Cell = [i64; 3];

const SIDES: [[i64; 3]; 4] = [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1]];
/// How far along its level loose liquid looks for a place to fall from
/// (voxels): a bump on standing water further than this from any edge
/// stays a bump.
const REACH: i64 = 12;

/// The liquids of a world, and how they run.
pub struct Flow {
    /// The world's edit layer: where liquid that has moved is written.
    pub edits: Arc<Edited>,
    /// The boxes of the world's voxels this has changed, for whoever
    /// draws it to take (`Edited::reach` of each: what to build again).
    pub changed: Arc<Mutex<Vec<(Cell, Cell)>>>,
    /// Steps a second: a voxel of liquid moves one voxel a step.
    pub hz: f32,
    /// Most voxels changed in a step (each is a change to the world that
    /// has to be drawn again); what is left waits for the next.
    pub most: usize,
    /// Most voxels of liquid ever made from the bodies the world gives: a
    /// lake let out down a mountainside has no end.
    pub most_made: usize,
    /// Voxels of liquid that may yet move, or let liquid out.
    awake: HashSet<Cell>,
    /// What has run out of a body the world gives, and the height its
    /// surface stands at.
    fed: HashMap<Cell, i64>,
    /// The surface of the world's own liquid over a column, as found.
    heads: HashMap<[i64; 2], i64>,
    made: usize,
    due: f32,
    rng: u32,
    /// Steps taken, and voxels changed in them.
    pub steps: u64,
    pub moved: u64,
    /// Hollows the world's own liquid has broken into (see
    /// [`Flow::disturbed_ball`]): a ball of at least `flood_from` voxels'
    /// radius fills from below as one shape, at most so fast that
    /// `flood_blocks_s` blocks of four voxels a second are covered by
    /// its surface (what a streamer has to build again for it).
    floods: Vec<Flood>,
    pub flood_from: f64,
    pub flood_blocks_s: f64,
}

/// A hollow filling from below with the world's own liquid.
struct Flood {
    /// (the edit layer's name for it: `EditLayer::fill_from_below`)
    fill: usize,
    c: [f64; 3],
    r: f64,
    /// How far up the liquid is (voxels), and how far the world has been
    /// told it is.
    level: f64,
    top: i64,
    /// Where it stops: the surface of what feeds it.
    head: i64,
}

impl Flow {
    pub fn new(edits: Arc<Edited>) -> Self {
        Self {
            edits,
            changed: Arc::default(),
            hz: 30.0,
            most: 4096,
            most_made: 1 << 21,
            awake: HashSet::new(),
            fed: HashMap::new(),
            heads: HashMap::new(),
            made: 0,
            due: 0.0,
            rng: 0x9E37_79B9,
            steps: 0,
            moved: 0,
            floods: Vec::new(),
            flood_from: 48.0,
            flood_blocks_s: 40_000.0,
        }
    }

    /// Voxels of liquid being looked at.
    pub fn awake(&self) -> usize {
        self.awake.len()
    }

    /// Voxels of liquid made from the world's bodies so far.
    pub fn made(&self) -> usize {
        self.made
    }

    /// The box those voxels lie in (none made: nothing).
    pub fn extent(&self) -> Option<(Cell, Cell)> {
        let mut it = self.fed.keys();
        let first = *it.next()?;
        Some(it.fold((first, first), |(lo, hi), c| {
            ([0, 1, 2].map(|a| lo[a].min(c[a])), [0, 1, 2].map(|a| hi[a].max(c[a])))
        }))
    }

    /// The world's voxels `lo..=hi` are not what they were (dug, built,
    /// poured): the liquid in and beside them is looked at again. To be
    /// called once `voxels` has been told (`WorldVoxels::forget`).
    pub fn disturbed(&mut self, voxels: &mut WorldVoxels, lo: Cell, hi: Cell) {
        self.heads.clear();
        let awake = &mut self.awake;
        voxels.liquid_in(lo.map(|v| v - 1), hi.map(|v| v + 1), |c| {
            awake.insert(c);
        });
    }

    /// A ball has been taken out of the world (middle `c`, radius `r`,
    /// voxels): the liquid at its rim has room to run into. (Looked for
    /// along the rim only: see `WorldVoxels::liquid_where`.)
    ///
    /// A large ball that the world's own liquid stands at the rim of - a
    /// crater blown in a lake's shore - is not left to fill a voxel at a
    /// time, which for thirty metres of crater would be half an hour and
    /// two hundred million voxels kept: it fills from below as the ball
    /// itself up to a level that rises to the liquid's surface
    /// ([`Flow::floods`]). The liquid at the rim runs in as it would
    /// anyway, over the edge, and the level comes up to meet it.
    pub fn disturbed_ball(&mut self, voxels: &mut WorldVoxels, c: [f64; 3], r: f64) {
        use voxel_engine::edit::{Cover, Shape};
        self.heads.clear();
        let (inner, outer) = (Shape::Ball { c, r }, Shape::Ball { c, r: r + 2.0 });
        let (lo, hi) = outer.bounds();
        // (Nothing running, nothing filling, and no liquid to be seen
        // anywhere about it: there is no rim in water to look for. The
        // look itself goes round the whole rim chunk by chunk - where
        // the hollow's own edge makes every chunk a mixed one - and for
        // a blast of twelve metres on a dry hillside that was a tenth to
        // a fifth of a second of the step the blast was taken in by.)
        if self.awake.is_empty() && self.floods.is_empty() && !voxels.liquid_about(lo, hi) {
            return;
        }
        let mut rim: Vec<Cell> = Vec::new();
        voxels.liquid_where(
            lo,
            hi,
            &|a, b| outer.cover(a, b) != Cover::None && inner.cover(a, b) != Cover::All,
            &mut |p| {
                if outer.holds(p) && !inner.holds(p) {
                    rim.push(p);
                }
            },
        );
        self.awake.extend(rim.iter().copied());
        if r < self.flood_from || rim.is_empty() {
            return;
        }
        // the highest of the world's own liquid at the rim (or of a
        // hollow that has filled from it): its surface
        let floods = &self.floods;
        let own = self.edits.read(|layer| {
            rim.iter()
                .filter(|&&p| {
                    layer.get(p).is_none()
                        || floods.iter().any(|f| f.top >= f.head && p[1] <= f.head && Shape::Ball { c: f.c, r: f.r }.holds(p))
                })
                .max_by_key(|p| p[1])
                .copied()
        });
        let Some(surface) = own else { return };
        let mat = voxels.at(surface).1;
        let bottom = inner.bounds().0[1];
        let fill = self.edits.edit(|layer| layer.fill_from_below(inner, mat));
        self.floods.push(Flood { fill, c, r, level: bottom as f64, top: bottom - 1, head: surface[1] });
    }

    /// Hollows still filling.
    pub fn floods(&self) -> usize {
        self.floods.iter().filter(|f| f.top < f.head).count()
    }

    /// The hollows that are filling fill for `dt` seconds more. Returns
    /// the boxes of voxels changed (as they are, not yet `Edited::reach`).
    pub fn flood(&mut self, voxels: &mut WorldVoxels, dt: f32) -> Vec<(Cell, Cell)> {
        let mut out = Vec::new();
        for f in self.floods.iter_mut().filter(|f| f.top < f.head) {
            // (as fast as its surface may be built again: a wide one
            // rises slowly, a narrow one at two metres a second)
            let dy = f.level - f.c[1];
            let area = std::f64::consts::PI * (f.r * f.r - dy * dy).max(0.0) + 1.0;
            let rate = (64.0 * self.flood_blocks_s / area).clamp(1.0, 32.0);
            f.level = (f.level + rate * dt as f64).min(f.head as f64);
            let to = f.level.floor() as i64;
            // (four voxels at a time, and the last of it)
            if to >= f.top + 4 || (to > f.top && to >= f.head) {
                f.top = to;
                if let Some((lo, hi)) = self.edits.edit(|layer| layer.raise(f.fill, to)) {
                    let (rlo, rhi) = Edited::reach(lo, hi);
                    voxels.forget(rlo, rhi);
                    out.push((lo, hi));
                }
            }
        }
        out
    }

    fn roll(&mut self) -> u32 {
        // (xorshift: which way a voxel tries first)
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng
    }

    /// One step: every voxel awake does what it can. Returns the boxes of
    /// voxels changed (as they are, not yet `Edited::reach`).
    pub fn step(&mut self, voxels: &mut WorldVoxels) -> Vec<(Cell, Cell)> {
        if self.awake.is_empty() {
            return Vec::new();
        }
        self.steps += 1;
        let mut cells: Vec<Cell> = self.awake.drain().collect();
        // (from the bottom up: what falls makes room for what is over it
        // in the same step)
        cells.sort_unstable_by_key(|c| (c[1], c[0], c[2]));
        // this step's changes: what a voxel is made (0: nothing)
        let mut over: HashMap<Cell, u8> = HashMap::new();
        let mut next: HashSet<Cell> = HashSet::new();
        let edits = self.edits.clone();
        edits.read(|layer| {
            for c in cells {
                if over.len() >= self.most {
                    next.insert(c);
                    continue;
                }
                // (what came here in this step has had its move: without
                // this a front ran two voxels a step the way the voxels
                // are taken in order, and one the other way)
                if over.get(&c).is_some_and(|&m| m != 0) {
                    next.insert(c);
                    continue;
                }
                let (phase, m) = look(&over, voxels, c);
                if phase != Phase::Liquid {
                    self.fed.remove(&c);
                    continue;
                }
                let below = [c[0], c[1] - 1, c[2]];
                let turn = self.roll() as usize;
                match self.head(&over, voxels, layer, c) {
                    Some(h) => {
                        // Part of a body: it lets liquid out where there
                        // is room - under it; beside it, on to what will
                        // bear it or off the edge of what bears this
                        // voxel (the world's own liquid, with all of it
                        // behind it, wherever there is room); over it, to
                        // its head, where it is shut in.
                        let own = !self.fed.contains_key(&c);
                        let (under, _) = look(&over, voxels, below);
                        let mut to = None;
                        if self.made < self.most_made {
                            if under == Phase::Nothing {
                                to = Some(below);
                            } else {
                                let mut open = false;
                                for k in 0..4 {
                                    let d = SIDES[(k + turn) & 3];
                                    let n = [c[0] + d[0], c[1], c[2] + d[2]];
                                    if look(&over, voxels, n).0 != Phase::Nothing {
                                        continue;
                                    }
                                    open = true;
                                    // (by what was there before this
                                    // step: each layer comes in a step
                                    // behind the one it runs on, and the
                                    // front is a slope, not a wall)
                                    let under_n = [n[0], n[1] - 1, n[2]];
                                    let borne = !over.contains_key(&under_n) && voxels.at(under_n).0 != Phase::Nothing;
                                    if borne || own || under == Phase::Solid {
                                        to = Some(n);
                                        break;
                                    }
                                }
                                let above = [c[0], c[1] + 1, c[2]];
                                if !open && c[1] < h && look(&over, voxels, above).0 == Phase::Nothing {
                                    to = Some(above);
                                }
                            }
                        }
                        if let Some(n) = to {
                            over.insert(n, m);
                            self.fed.insert(n, h);
                            self.made += 1;
                            wake(&mut next, n);
                            next.insert(c);
                        }
                    }
                    None => {
                        // Loose. Where it has come to a body, it joins
                        // it - or, lying on top of one that stands lower,
                        // is taken up by it.
                        let mut joined = false;
                        for k in 0..5 {
                            let n = if k == 4 {
                                below
                            } else {
                                let d = SIDES[k];
                                [c[0] + d[0], c[1], c[2] + d[2]]
                            };
                            if look(&over, voxels, n).0 != Phase::Liquid {
                                continue;
                            }
                            let Some(h) = self.head(&over, voxels, layer, n) else { continue };
                            if c[1] <= h {
                                self.fed.insert(c, h);
                                next.insert(c);
                            } else if k == 4 {
                                over.insert(c, 0);
                                wake(&mut next, c);
                            } else {
                                continue;
                            }
                            joined = true;
                            break;
                        }
                        if joined {
                            continue;
                        }
                        let mut to = None;
                        if look(&over, voxels, below).0 == Phase::Nothing {
                            to = Some(below);
                        } else {
                            // Along the level it is on, each way as far
                            // as the way is clear: towards the nearest
                            // place it could fall from. (Looking only
                            // beside itself, poured water came to rest
                            // as a heap: each layer lay on the one under
                            // it wherever that was wide enough.)
                            let pressed = look(&over, voxels, [c[0], c[1] + 1, c[2]]).0 == Phase::Liquid;
                            let (mut nearest, mut level) = (REACH + 1, None);
                            for k in 0..4 {
                                let d = SIDES[(k + turn) & 3];
                                let first = [c[0] + d[0], c[1], c[2] + d[2]];
                                for r in 1..=REACH {
                                    let n = [c[0] + d[0] * r, c[1], c[2] + d[2] * r];
                                    if look(&over, voxels, n).0 != Phase::Nothing {
                                        break;
                                    }
                                    if r == 1 {
                                        level.get_or_insert(first);
                                    }
                                    if look(&over, voxels, [n[0], n[1] - 1, n[2]]).0 == Phase::Nothing {
                                        if r < nearest {
                                            nearest = r;
                                            to = Some(first);
                                        }
                                        break;
                                    }
                                }
                            }
                            if to.is_none() && pressed {
                                to = level;
                            }
                        }
                        if let Some(n) = to {
                            over.insert(n, m);
                            over.insert(c, 0);
                            wake(&mut next, n);
                            wake(&mut next, c);
                        }
                    }
                }
            }
        });
        self.awake = next;
        if over.is_empty() {
            return Vec::new();
        }
        self.moved += over.len() as u64;
        // into the world, and into what the simulation knows of it
        let mut boxes: HashMap<Cell, (Cell, Cell)> = HashMap::new();
        self.edits.edit(|layer| {
            for (&p, &m) in &over {
                layer.set(p, m);
            }
        });
        for (&p, &m) in &over {
            voxels.patch(p, m);
            if m == 0 {
                self.fed.remove(&p);
            }
            let b = boxes.entry(p.map(|v| v.div_euclid(CHUNK))).or_insert((p, p));
            b.0 = [0, 1, 2].map(|a| b.0[a].min(p[a]));
            b.1 = [0, 1, 2].map(|a| b.1[a].max(p[a]));
        }
        // (as one box where the chunks touched lie together - a pit
        // filling, a stream running: each box told of is a piece of the
        // world built again, with the chunks around it)
        let all = boxes.values().fold(([i64::MAX; 3], [i64::MIN; 3]), |(lo, hi), b| {
            ([0, 1, 2].map(|a| lo[a].min(b.0[a])), [0, 1, 2].map(|a| hi[a].max(b.1[a])))
        });
        let chunks_in_all: i64 =
            (0..3).map(|a| all.1[a].div_euclid(CHUNK) - all.0[a].div_euclid(CHUNK) + 1).product();
        if chunks_in_all <= 2 * boxes.len() as i64 + 6 {
            vec![all]
        } else {
            boxes.into_values().collect()
        }
    }

    /// If the liquid at `c` is part of a body, the height its surface
    /// stands at.
    fn head(&mut self, over: &HashMap<Cell, u8>, voxels: &mut WorldVoxels, layer: &EditLayer, c: Cell) -> Option<i64> {
        if let Some(&h) = self.fed.get(&c) {
            return Some(h);
        }
        // (the world's own liquid is what nobody put there)
        if over.contains_key(&c) || layer.get(c).is_some() {
            return None;
        }
        if let Some(&h) = self.heads.get(&[c[0], c[2]]) {
            if h >= c[1] {
                return Some(h);
            }
        }
        // (as far up as the world's own liquid goes: what has been
        // poured on it is not its surface)
        let mut y = c[1];
        loop {
            let up = [c[0], y + 1, c[2]];
            if y - c[1] >= 4096
                || over.contains_key(&up)
                || layer.get(up).is_some()
                || voxels.at(up).0 != Phase::Liquid
            {
                break;
            }
            y += 1;
        }
        self.heads.insert([c[0], c[2]], y);
        Some(y)
    }
}

/// What the voxel at `p` is, this step's changes counted.
fn look(over: &HashMap<Cell, u8>, voxels: &mut WorldVoxels, p: Cell) -> (Phase, u8) {
    match over.get(&p) {
        Some(&0) => (Phase::Nothing, 0),
        Some(&m) => (Phase::Liquid, m),
        None => voxels.at(p),
    }
}

/// The voxel at `p` has changed: it and what touches it are looked at.
fn wake(next: &mut HashSet<Cell>, p: Cell) {
    next.insert(p);
    for d in [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]] {
        next.insert([p[0] + d[0], p[1] + d[1], p[2] + d[2]]);
    }
}

/// Liquids that flow, in a simulation with physics in it.
pub struct FlowPlugin(pub Flow);

impl Plugin for FlowPlugin {
    fn build(self, sim: &mut Sim) {
        sim.world.insert_resource(self.0);
        sim.on_step(StepSet::After, flow);
    }
}

fn flow(world: &mut World) {
    let dt = world.resource::<Time>().dt;
    let mut boxes = Vec::new();
    {
        let mut flow = world.resource_mut::<Flow>();
        let mut voxels = world.resource_mut::<WorldVoxels>();
        flow.due += dt * flow.hz;
        // (two at the most: a simulation that has fallen behind does not
        // make it up in liquid)
        for _ in 0..2 {
            if flow.due < 1.0 {
                break;
            }
            flow.due -= 1.0;
            boxes.extend(flow.step(&mut voxels));
        }
        flow.due = flow.due.min(1.0);
        boxes.extend(flow.flood(&mut voxels, dt));
    }
    if boxes.is_empty() {
        return;
    }
    // what floats or lies there has other water under it now
    for &(lo, hi) in &boxes {
        crate::physics::wake_near(world, lo, hi);
    }
    let flow = world.resource::<Flow>();
    flow.changed.lock().unwrap().extend(boxes.into_iter().map(|(lo, hi)| Edited::reach(lo, hi)));
}

/// The world's voxels `lo..=hi` have been changed by something outside
/// the simulation (dug, built on): what it knew of them is forgotten,
/// bodies asleep in reach are woken, and liquid there is looked at again.
pub fn world_changed(world: &mut World, lo: Cell, hi: Cell) {
    crate::physics::world_changed(world, lo, hi);
    disturbed(world, lo, hi);
    crate::sheet::disturbed(world, lo, hi);
}

/// As [`disturbed`], of a ball taken out of the world (voxels).
pub fn disturbed_ball(world: &World, c: [f64; 3], r: f64) {
    if world.has_resource::<Flow>() {
        let mut flow = world.resource_mut::<Flow>();
        let mut voxels = world.resource_mut::<WorldVoxels>();
        flow.disturbed_ball(&mut voxels, c, r);
    }
}

/// The liquid in and beside the voxels `lo..=hi` is looked at again (if
/// this simulation has liquids that run): for whoever has told the rest
/// of the simulation already, of a larger box perhaps.
pub fn disturbed(world: &World, lo: Cell, hi: Cell) {
    if world.has_resource::<Flow>() {
        let mut flow = world.resource_mut::<Flow>();
        let mut voxels = world.resource_mut::<WorldVoxels>();
        flow.disturbed(&mut voxels, lo, hi);
    }
}
