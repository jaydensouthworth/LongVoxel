//! The test scene's simulation, and its hand-over to the renderer: the
//! one place the two sides meet. (`voxel-sim` steps bodies and publishes
//! where they are; `voxel-engine` draws bodies it is given.)

use anyhow::Result;
use glam::{DVec3, Quat, Vec3};
use std::sync::Arc;
use voxel_engine::bodies::BodyInstance;
use voxel_engine::material::MaterialRegistry;
use voxel_engine::source::VoxelSource;
use voxel_sim::app::Sim;
use voxel_engine::edit::Edited;
use voxel_sim::data::{BodyLibrary, PhysicsDefs};
use voxel_sim::ecs::World;
use voxel_sim::physics::{BodyBundle, Matters, PhysStats, RigidBody};
use voxel_sim::runner::{SimHandle, Snapshot};
use voxel_sim::shape::VoxelShape;
use voxel_sim::voxels::Phase;
use voxel_sim::VOXEL_M;

/// Where the scene's physical definitions are read from (the working
/// directory's; the copy compiled in, if there is none).
const DEFS: &str = "assets/physics.ron";

/// A simulation of the scene `source` gives, and the bodies it has.
pub fn build(source: Arc<dyn VoxelSource + Send + Sync>, registry: &MaterialRegistry) -> Result<(Sim, BodyLibrary)> {
    let defs = PhysicsDefs::load(std::path::Path::new(DEFS))?;
    let sim = defs.into_sim(registry, source);
    let library = sim.world.resource::<BodyLibrary>().clone();
    Ok((sim, library))
}

/// A change made to the world, for whoever draws it: the box of voxels
/// that changed (tell the streamer), and the models of what broke off
/// (give them to the body renderer: slot, and the shape).
pub struct Change {
    pub lo: [i64; 3],
    pub hi: [i64; 3],
    /// The voxels that were in fact changed (`lo..=hi` is what may look
    /// different for it, which is more): where liquid is to look again.
    touched: ([i64; 3], [i64; 3]),
    pub models: Vec<(usize, Arc<VoxelShape>)>,
    /// What the simulation is to be told (see [`Change::apply`]).
    bodies: Vec<BodyBundle>,
    /// A blast that throws what already lies about: where (metres), how
    /// far it reaches, how fast it throws what is beside it.
    blast: Option<(DVec3, f32, f32)>,
    /// What was broken, for whoever shows it to throw up as rubble: most
    /// of what a dig takes out is too small to be bodies.
    pub thrown: Vec<Thrown>,
}

/// So much solid broken about a place: where (metres), within what
/// radius, its mean colour (the materials' own), and how many voxels.
#[derive(Clone, Copy, Debug)]
pub struct Thrown {
    pub at: [f64; 3],
    pub radius: f32,
    pub colour: [f32; 3],
    pub voxels: u32,
}

/// Begin the rubble of `thrown`, by `burst` (effect, where, scale): of
/// the scene's effects named "rubble ...", the one nearest in colour.
pub fn throw_rubble(
    effects: &voxel_engine::effects::Effects,
    thrown: &[Thrown],
    mut burst: impl FnMut(usize, [f64; 3], f32),
) {
    for t in thrown {
        let shown = t.colour.map(|c| c.max(0.0).powf(1.0 / 2.2));
        let nearest = effects
            .particle_effects
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.starts_with("rubble"))
            .min_by(|a, b| {
                let d = |e: &voxel_engine::effects::ParticleEffect| -> f32 {
                    (0..3).map(|i| (e.color[0][i] - shown[i]).powi(2)).sum()
                };
                d(a.1).total_cmp(&d(b.1))
            });
        let Some((effect, fx)) = nearest else { continue };
        // (as wide as what was broken; no more bits than there were
        // voxels, nor than a burst can well hold)
        let wide = match fx.shape {
            voxel_engine::effects::EmitShape::Sphere(r) => r.max(0.05),
            _ => 0.6,
        };
        let scale = (t.radius / wide).min(t.voxels as f32 / fx.burst.max(1) as f32).clamp(0.05, 16.0);
        burst(effect, t.at, scale);
    }
}

impl Change {
    /// The simulation's part of it: the world there is asked about
    /// afresh, what lay near is woken, and the pieces are put in. (Pieces
    /// still about from the last time their models' slots were used are
    /// taken out: the slots are theirs no longer.)
    pub fn apply(self, world: &mut World) {
        voxel_sim::physics::world_changed(world, self.lo, self.hi);
        voxel_sim::fluid::disturbed(world, self.touched.0, self.touched.1);
        // (before the pieces are put in: they have their own way to go)
        if let Some((at, reach, speed)) = self.blast {
            voxel_sim::physics::blast(world, at, reach, speed);
        }
        if self.bodies.is_empty() {
            return;
        }
        let reused: Vec<u32> = self.bodies.iter().map(|b| b.body.model).collect();
        let gone: Vec<_> =
            world.read::<RigidBody>().iter().filter(|(_, b)| reused.contains(&b.model)).map(|(e, _)| e).collect();
        for e in gone {
            world.despawn(e);
        }
        // (pieces are rubble: once they lie still they are ground again)
        let settles = world.has_resource::<voxel_sim::rubble::Settling>();
        for b in self.bodies {
            let e = world.spawn(b);
            if settles {
                world.insert(e, voxel_sim::rubble::Rubble::default());
            }
        }
    }
}

/// Have what breaks off the world in `sim` go back into it once it lies
/// still, and its liquids run. Returns where the boxes of world that
/// changes are left: take them (`std::mem::take`) and tell the streamer
/// of each.
pub fn settling(sim: &mut Sim, edits: Arc<Edited>) -> Arc<std::sync::Mutex<Vec<([i64; 3], [i64; 3])>>> {
    let changed = Arc::new(std::sync::Mutex::new(Vec::new()));
    sim.add_plugin(voxel_sim::rubble::RubblePlugin(voxel_sim::rubble::Settling {
        edits: edits.clone(),
        after_s: 1.5,
        most: 4,
        changed: changed.clone(),
    }));
    let liquids = *sim.world.resource::<voxel_sim::data::LiquidDefs>();
    let mut flow = liquids.flow(edits);
    flow.changed = changed.clone();
    if std::env::var_os("LV_NO_FLOW").is_none() {
        // (LV_NO_FLOW: liquids stand still, as they did before they ran)
        sim.add_plugin(voxel_sim::fluid::FlowPlugin(flow));
    }
    changed
}

/// Digs, builds and breaks: changes the world's voxels through its edit
/// layer, and makes bodies of what breaks off.
pub struct Breaker {
    edits: Arc<Edited>,
    matters: Matters,
    /// The model index of the first run-time slot, and how many there are.
    first: usize,
    slots: usize,
    next: std::cell::Cell<usize>,
    /// What digs are found to have cut loose comes back here, and how
    /// many searches are still out.
    fallen_tx: std::sync::mpsc::Sender<Fallen>,
    fallen_rx: std::sync::mpsc::Receiver<Fallen>,
    looking: std::cell::Cell<usize>,
    /// The colour of each material (for the rubble of what is broken).
    albedo: Arc<Vec<[f32; 3]>>,
}

/// What a dig cut loose: the box of voxels taken out of the world for it
/// (none: nothing was loose), and its pieces - where, what, and how each
/// sets off.
struct Fallen {
    touched: Option<([i64; 3], [i64; 3])>,
    pieces: Vec<(DVec3, Arc<VoxelShape>, Vec3, Vec3)>,
    /// (what of it is rubble: every three metres of its height)
    thrown: Vec<Thrown>,
}

/// Edge of the pieces the ground breaks into, voxels (a run-time body
/// model is at most that large: `voxel_engine::bodies::DYN_VOXELS`).
const PIECE: i64 = 8;
/// A thing a dig cuts loose is followed as far as this many solid voxels
/// (a larger one is taken to stand) and this many slight ones (leaves),
/// and comes down in at most this many pieces.
const LOOSE_MOST: usize = 60_000;
const LOOSE_SLIGHT: usize = 400_000;
const LOOSE_PIECES: usize = 240;

impl Breaker {
    /// `statics`: how many models the body library has (the run-time
    /// ones follow them).
    pub fn new(edits: Arc<Edited>, registry: &MaterialRegistry, statics: usize) -> Result<Self> {
        let defs = PhysicsDefs::load(std::path::Path::new(DEFS))?;
        let slots = (voxel_engine::bodies::MAX_MODELS - statics).min(512);
        let (fallen_tx, fallen_rx) = std::sync::mpsc::channel();
        Ok(Self {
            edits,
            matters: defs.matters(registry),
            first: statics,
            slots,
            next: std::cell::Cell::new(0),
            fallen_tx,
            fallen_rx,
            looking: std::cell::Cell::new(0),
            albedo: Arc::new((0..=255u8).map(|m| if (m as usize) < registry.len() { registry.albedo(m) } else { [0.4; 3] }).collect()),
        })
    }

    /// The first voxel a look from `from` (metres) along `dir` meets,
    /// within `reach` metres: where it is entered, and the last empty
    /// place before it.
    pub fn look(&self, from: Vec3, dir: Vec3, reach: f32) -> Option<(Vec3, Vec3)> {
        let step = VOXEL_M * 0.5;
        let (mut block, mut mask) = ([i64::MAX; 3], 0u64);
        let mut mats = [0u8; 64];
        let mut normal = [0f32; 3];
        let mut t = 0.0;
        while t < reach {
            let p = from + dir * t;
            let v = [p.x, p.y, p.z].map(|c| (c / VOXEL_M).floor() as i64);
            let o = v.map(|c| c.div_euclid(4) * 4);
            if o != block {
                block = o;
                mask = self.edits.sample_block(o, 1, &mut mats, &mut normal);
            }
            let bit = (v[0] - o[0]) + 4 * (v[1] - o[1]) + 16 * (v[2] - o[2]);
            if (mask >> bit) & 1 != 0 && self.matters.0[mats[bit as usize] as usize].phase != Phase::Nothing {
                return Some((p, from + dir * (t - 2.0 * step).max(0.0)));
            }
            t += step;
        }
        None
    }

    /// Take everything within `radius` (metres) of `centre` out of the
    /// world. What was solid there breaks into pieces - at most `most`
    /// of them, the rest is dust - thrown outward at about `speed` (m/s).
    pub fn dig(&self, centre: Vec3, radius: f32, speed: f32, most: usize) -> Change {
        let c = [centre.x, centre.y, centre.z].map(|v| (v / VOXEL_M) as f64);
        let r = (radius / VOXEL_M) as f64;
        let (lo, hi) = (c.map(|v| (v - r).floor() as i64), c.map(|v| (v + r).ceil() as i64));
        // what is there, piece by piece (and all together: its colour)
        let mut broken = ([0f32; 3], 0u32);
        let mut pieces: std::collections::HashMap<[i64; 3], Box<[u8; 512]>> = Default::default();
        let mut mats = [0u8; 64];
        let mut normal = [0f32; 3];
        let b0 = lo.map(|v| v.div_euclid(4) * 4);
        for bz in (b0[2]..=hi[2]).step_by(4) {
            for by in (b0[1]..=hi[1]).step_by(4) {
                for bx in (b0[0]..=hi[0]).step_by(4) {
                    let mut mask = self.edits.sample_block([bx, by, bz], 1, &mut mats, &mut normal);
                    while mask != 0 {
                        let bit = mask.trailing_zeros() as i64;
                        mask &= mask - 1;
                        let p = [bx + (bit & 3), by + ((bit >> 2) & 3), bz + (bit >> 4)];
                        let d = [0, 1, 2].map(|a| p[a] as f64 + 0.5 - c[a]);
                        let m = mats[bit as usize];
                        if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] > r * r || self.matters.0[m as usize].phase != Phase::Solid {
                            continue;
                        }
                        let k = [0, 1, 2].map(|a| (p[a] - lo[a]).div_euclid(PIECE));
                        let l = [0, 1, 2].map(|a| (p[a] - lo[a]).rem_euclid(PIECE) as usize);
                        pieces.entry(k).or_insert_with(|| Box::new([0; 512]))[l[0] + 8 * (l[1] + 8 * l[2])] = m;
                        let c = self.albedo[m as usize];
                        broken = ([broken.0[0] + c[0], broken.0[1] + c[1], broken.0[2] + c[2]], broken.1 + 1);
                    }
                }
            }
        }
        let touched = self.edits.edit(|layer| layer.fill_sphere(c, r, 0));
        self.look_for_loose(centre, c, r, touched);
        let (lo, hi) = Edited::reach(touched.0, touched.1);
        // the largest pieces fly; crumbs are dust
        let mut pieces: Vec<([i64; 3], Box<[u8; 512]>, usize)> = pieces
            .into_iter()
            .map(|(k, grid)| {
                let n = grid.iter().filter(|&&m| m != 0).count();
                (k, grid, n)
            })
            .filter(|p| p.2 >= 6)
            .collect();
        pieces.sort_unstable_by_key(|p| (std::cmp::Reverse(p.2), p.0));
        pieces.truncate(most.min(self.slots));
        // (a dig with force behind it - a crater, not a spadeful - throws
        // what lies about it too)
        let blast = (speed >= 6.0).then(|| (centre.as_dvec3(), 3.0 * radius, speed));
        let mut change = Change { lo, hi, touched, models: Vec::new(), bodies: Vec::new(), blast, thrown: Vec::new() };
        if broken.1 > 0 {
            change.thrown.push(Thrown {
                at: [centre.x as f64, centre.y as f64, centre.z as f64],
                radius,
                colour: broken.0.map(|c| c / broken.1 as f32),
                voxels: broken.1,
            });
        }
        for (k, grid, _) in pieces {
            let density = |m: u8| self.matters.0[m as usize].density;
            let Some(shape) = VoxelShape::from_fn([8, 8, 8], |x, y, z| grid[(x + 8 * (y + 8 * z)) as usize], density) else {
                continue;
            };
            let shape = Arc::new(shape);
            let slot = self.next.get();
            self.next.set((slot + 1) % self.slots.max(1));
            let corner = [0, 1, 2].map(|a| (c[a] - r).floor() as i64 + k[a] * PIECE);
            let pos = DVec3::new(corner[0] as f64, corner[1] as f64, corner[2] as f64) * VOXEL_M as f64 + shape.com.as_dvec3();
            // outward and a little up, each at its own pace and spin
            let h = (k[0] * 73856093 ^ k[1] * 19349663 ^ k[2] * 83492791) as u32;
            let unit = |s: u32| ((h >> s) & 255) as f32 / 255.0;
            // (never downward: what is under the middle is thrown out
            // sideways over the rim, not into the floor of the pit)
            let out = (pos - centre.as_dvec3()).as_vec3().normalize_or_zero();
            let out = Vec3::new(out.x, out.y.abs() * 0.5 + 0.7, out.z).normalize_or_zero();
            let lin = out * speed * (0.5 + 0.6 * unit(0));
            let ang = Vec3::new(unit(8) - 0.5, unit(16) - 0.5, unit(24) - 0.5) * 6.0;
            change.bodies.push(
                BodyBundle::new(shape.clone(), (self.first + slot) as u32, pos, Quat::IDENTITY).with_velocity(lin, ang),
            );
            change.models.push((slot, shape));
        }
        change
    }

    /// Have what the ball just taken out of the world (middle `c`, radius
    /// `r`, voxels; `touched`: its box) has cut loose looked for - a tree
    /// whose trunk it went through, a wall, a heap of rubble it
    /// undermined: whatever beside it is not the ground and no longer
    /// reaches any (voxel-sim, `fracture`). On a thread of its own: for a
    /// tree it is the best part of a tenth of a second, most of it the
    /// following of its leaves. What it finds is taken out of the world
    /// there and then, and is to be had from [`Breaker::fallen`].
    fn look_for_loose(&self, centre: Vec3, c: [f64; 3], r: f64, touched: ([i64; 3], [i64; 3])) {
        let (edits, matters, tx, albedo) =
            (self.edits.clone(), self.matters.clone(), self.fallen_tx.clone(), self.albedo.clone());
        self.looking.set(self.looking.get() + 1);
        std::thread::spawn(move || {
            let mut phase = [Phase::Solid; 256];
            for (p, m) in phase.iter_mut().zip(matters.0.iter()) {
                *p = m.phase;
            }
            // (next to the ball taken out: its rim)
            let rim = |p: [i64; 3]| {
                let d2: f64 = (0..3).map(|a| (p[a] as f64 + 0.5 - c[a]).powi(2)).sum();
                d2 > r * r && d2 <= (r + 2.0) * (r + 2.0)
            };
            let loose = voxel_sim::fracture::loose(&*edits, &phase, touched.0, touched.1, &rim, LOOSE_MOST, LOOSE_SLIGHT);
            let mut fallen = Fallen { touched: None, pieces: Vec::new(), thrown: Vec::new() };
            if loose.is_empty() {
                let _ = tx.send(fallen);
                return;
            }
            let lo0 = [0, 1, 2].map(|a| (c[a] - r).floor() as i64);
            let mut grids: std::collections::HashMap<[i64; 3], Box<[u8; 512]>> = Default::default();
            let (mut blo, mut bhi) = ([i64::MAX; 3], [i64::MIN; 3]);
            edits.edit(|layer| {
                for thing in &loose {
                    for p in thing.solid.iter().map(|s| &s.0).chain(&thing.slight) {
                        layer.set(*p, 0);
                        blo = [0, 1, 2].map(|a| blo[a].min(p[a]));
                        bhi = [0, 1, 2].map(|a| bhi[a].max(p[a]));
                    }
                }
            });
            fallen.touched = Some((blo, bhi));
            // (its rubble: by slices of its height, three metres each)
            let mut slices: std::collections::BTreeMap<i64, ([f64; 3], [f32; 3], u32)> = Default::default();
            for (p, m) in loose.iter().flat_map(|t| &t.solid) {
                let k = [0, 1, 2].map(|a| (p[a] - lo0[a]).div_euclid(PIECE));
                let l = [0, 1, 2].map(|a| (p[a] - lo0[a]).rem_euclid(PIECE) as usize);
                grids.entry(k).or_insert_with(|| Box::new([0; 512]))[l[0] + 8 * (l[1] + 8 * l[2])] = *m;
                let s = slices.entry(p[1].div_euclid(48)).or_insert(([0.0; 3], [0.0; 3], 0));
                let c = albedo[*m as usize];
                *s = (
                    [s.0[0] + p[0] as f64, s.0[1] + p[1] as f64, s.0[2] + p[2] as f64],
                    [s.1[0] + c[0], s.1[1] + c[1], s.1[2] + c[2]],
                    s.2 + 1,
                );
            }
            for (sum, colour, n) in slices.into_values().filter(|s| s.2 >= 24) {
                fallen.thrown.push(Thrown {
                    at: sum.map(|v| v / n as f64 * VOXEL_M as f64),
                    radius: 0.5,
                    colour: colour.map(|c| c / n as f32),
                    voxels: n,
                });
            }
            // the largest of its pieces; crumbs are dust
            let mut grids: Vec<([i64; 3], Box<[u8; 512]>, usize)> = grids
                .into_iter()
                .map(|(k, grid)| {
                    let n = grid.iter().filter(|&&m| m != 0).count();
                    (k, grid, n)
                })
                .filter(|p| p.2 >= 6)
                .collect();
            grids.sort_unstable_by_key(|p| (std::cmp::Reverse(p.2), p.0));
            grids.truncate(LOOSE_PIECES);
            // What came loose is not thrown: it goes over, away from the
            // cut - each piece the faster the higher above the cut it
            // was, as the top of a falling tree goes faster than its
            // foot - and comes apart as it goes.
            let foot = grids.iter().fold(DVec3::ZERO, |s, (k, _, _)| s + DVec3::new(k[0] as f64, 0.0, k[2] as f64))
                / grids.len().max(1) as f64;
            let foot = DVec3::new(
                lo0[0] as f64 + (foot.x + 0.5) * PIECE as f64,
                0.0,
                lo0[2] as f64 + (foot.z + 0.5) * PIECE as f64,
            ) * VOXEL_M as f64;
            let away = (foot - DVec3::new(centre.x as f64, 0.0, centre.z as f64)).as_vec3();
            let away = if away.length() > 0.05 { away.normalize() } else { Vec3::X };
            for (k, grid, _) in grids {
                let density = |m: u8| matters.0[m as usize].density;
                let Some(shape) = VoxelShape::from_fn([8, 8, 8], |x, y, z| grid[(x + 8 * (y + 8 * z)) as usize], density)
                else {
                    continue;
                };
                let corner = [0, 1, 2].map(|a| lo0[a] + k[a] * PIECE);
                let pos =
                    DVec3::new(corner[0] as f64, corner[1] as f64, corner[2] as f64) * VOXEL_M as f64 + shape.com.as_dvec3();
                let h = (k[0] * 73856093 ^ k[1] * 19349663 ^ k[2] * 83492791) as u32;
                let unit = |s: u32| ((h >> s) & 255) as f32 / 255.0;
                let up = ((pos.y - centre.y as f64) as f32).max(0.0);
                let lin = away * (0.45 * up).min(6.0) + Vec3::new(unit(0) - 0.5, 0.0, unit(8) - 0.5) * 0.4;
                let ang = Vec3::new(away.z, 0.0, -away.x) * 0.6 + Vec3::new(unit(8) - 0.5, unit(16) - 0.5, unit(24) - 0.5);
                fallen.pieces.push((pos, Arc::new(shape), lin, ang));
            }
            let _ = tx.send(fallen);
        });
    }

    /// What a dig has been found to have cut loose, as a change of its
    /// own (to be handed on as the dig's was): `wait` for every search
    /// still going, or take what has come.
    pub fn fallen(&self, wait: bool) -> Vec<Change> {
        let mut out = Vec::new();
        while self.looking.get() > 0 {
            let got = if wait { self.fallen_rx.recv().ok() } else { self.fallen_rx.try_recv().ok() };
            let Some(fallen) = got else { break };
            self.looking.set(self.looking.get() - 1);
            let Some(touched) = fallen.touched else { continue };
            let (lo, hi) = Edited::reach(touched.0, touched.1);
            let mut change =
                Change { lo, hi, touched, models: Vec::new(), bodies: Vec::new(), blast: None, thrown: fallen.thrown };
            for (pos, shape, lin, ang) in fallen.pieces.into_iter().take(self.slots) {
                let slot = self.next.get();
                self.next.set((slot + 1) % self.slots.max(1));
                change.bodies.push(
                    BodyBundle::new(shape.clone(), (self.first + slot) as u32, pos, Quat::IDENTITY).with_velocity(lin, ang),
                );
                change.models.push((slot, shape));
            }
            out.push(change);
        }
        out
    }

    /// Put a ball of `material`, `radius` metres, at `centre`.
    pub fn fill(&self, centre: Vec3, radius: f32, material: u8) -> Change {
        let c = [centre.x, centre.y, centre.z].map(|v| (v / VOXEL_M) as f64);
        let touched = self.edits.edit(|layer| layer.fill_sphere(c, (radius / VOXEL_M) as f64, material));
        let (lo, hi) = Edited::reach(touched.0, touched.1);
        Change { lo, hi, touched, models: Vec::new(), bodies: Vec::new(), blast: None, thrown: Vec::new() }
    }
}

/// The library's models, as the renderer takes them.
pub fn models(library: &BodyLibrary) -> Vec<([u32; 3], &[u8])> {
    library.models.iter().map(|m| (m.dims, &m.mats[..])).collect()
}

/// What to draw of a step, seen from `cam` (metres): each body `alpha`
/// of the way from its last pose to this one.
pub fn instances(snap: &Snapshot, alpha: f32, models: &[Arc<VoxelShape>], cam: Vec3, out: &mut Vec<BodyInstance>) {
    out.clear();
    for b in &snap.bodies {
        let Some(model) = models.get(b.model as usize) else { continue };
        let pose = b.at(alpha);
        let rel = (pose.pos - cam.as_dvec3()).as_vec3();
        // (too far to be a pixel: not drawn)
        if rel.length() > 4000.0 * model.radius {
            continue;
        }
        out.push(BodyInstance {
            pos: rel.to_array(),
            model: b.model as f32,
            rot: pose.rot.to_array(),
            com: model.com.to_array(),
            slot: (b.id as usize % voxel_engine::bodies::MAX_BODIES) as f32,
        });
    }
}

/// `n` bodies of every kind there is, let fall in a loose column over
/// `at` (metres).
pub fn drop_heap(world: &mut World, n: u32, at: DVec3) {
    let library = world.resource::<BodyLibrary>().clone();
    let mut names: Vec<&String> = library.by_name.keys().collect();
    names.sort();
    if names.is_empty() {
        return;
    }
    for i in 0..n {
        // a spiral outward and upward, each turned its own way
        let (ring, turn) = ((i as f64 * 0.37).sqrt(), i as f64 * 2.399963);
        let pos = at + DVec3::new(ring * turn.cos() * 0.9, 0.9 * (i / 5) as f64, ring * turn.sin() * 0.9);
        let rot = Quat::from_euler(glam::EulerRot::XYZ, i as f32 * 0.7, i as f32 * 1.3, i as f32 * 0.4);
        if let Some(body) = library.body(names[i as usize % names.len()], pos, rot) {
            world.spawn(body);
        }
    }
}

/// The simulation running beside the viewer.
pub struct SceneSim {
    pub handle: SimHandle,
    pub library: BodyLibrary,
    /// Every model bodies are drawn from: the library's, then those of
    /// what has broken off the world (by slot).
    models: std::cell::RefCell<Vec<Arc<VoxelShape>>>,
    pub breaker: Breaker,
    /// Boxes of the world that settled rubble has changed (see `settling`).
    settled: Arc<std::sync::Mutex<Vec<([i64; 3], [i64; 3])>>>,
    thrown: std::cell::Cell<usize>,
}

impl SceneSim {
    pub fn start(edits: Arc<Edited>, registry: &MaterialRegistry) -> Result<Self> {
        let (mut sim, library) = build(edits.clone(), registry)?;
        let settled = settling(&mut sim, edits.clone());
        let breaker = Breaker::new(edits, registry, library.models.len())?;
        log::info!(
            "simulation: {} kinds of body ({}), stepped {:.0} times a second on its own thread",
            library.models.len(),
            {
                let mut n: Vec<&str> = library.by_name.keys().map(|s| s.as_str()).collect();
                n.sort();
                n.join(", ")
            },
            1.0 / sim.dt()
        );
        let models = std::cell::RefCell::new(library.models.clone());
        Ok(Self { handle: SimHandle::spawn(sim), library, models, breaker, settled, thrown: std::cell::Cell::new(0) })
    }

    /// This frame's bodies, and what the last step did.
    pub fn frame(&self, cam: Vec3, out: &mut Vec<BodyInstance>) -> PhysStats {
        let snap = self.handle.snapshot();
        instances(&snap, snap.alpha(std::time::Instant::now()), &self.models.borrow(), cam, out);
        snap.stats
    }

    /// The boxes of the world that have changed since this was last
    /// asked, by rubble coming to rest: the streamer is to be told.
    pub fn world_changes(&self) -> Vec<([i64; 3], [i64; 3])> {
        std::mem::take(&mut *self.settled.lock().unwrap())
    }

    /// The models of what has broken off so far (slot, shape): what a
    /// body renderer made anew has to be given again.
    pub fn broken_off(&self) -> Vec<(usize, Arc<VoxelShape>)> {
        let first = self.library.models.len();
        self.models.borrow().iter().enumerate().skip(first).map(|(i, m)| (i - first, m.clone())).collect()
    }

    /// Hand a change to the simulation; what is left is the renderer's:
    /// the box to tell the streamer of, and the models of the pieces (to
    /// be set before the next frame is drawn).
    pub fn change(&self, change: Change) -> ([i64; 3], [i64; 3], Vec<(usize, Arc<VoxelShape>)>) {
        let (lo, hi, models) = (change.lo, change.hi, change.models.clone());
        {
            let mut all = self.models.borrow_mut();
            for (slot, shape) in &models {
                let index = self.library.models.len() + slot;
                if all.len() <= index {
                    let filler = shape.clone();
                    all.resize(index + 1, filler);
                }
                all[index] = shape.clone();
            }
        }
        self.handle.send(move |world: &mut World| change.apply(world));
        (lo, hi, models)
    }

    /// Throw a body - the next kind each time - from `from` along `dir`.
    pub fn throw(&self, from: Vec3, dir: Vec3) -> String {
        let mut names: Vec<String> = self.library.by_name.keys().cloned().collect();
        names.sort();
        let Some(name) = names.get(self.thrown.get() % names.len().max(1)).cloned() else { return String::new() };
        self.thrown.set(self.thrown.get() + 1);
        let (lib, kind) = (self.library.clone(), name.clone());
        let (at, vel) = ((from + dir * 1.5).as_dvec3(), dir * 9.0);
        let spin = Vec3::new(1.1, 0.4, -0.8);
        self.handle.send(move |world: &mut World| {
            if let Some(body) = lib.body(&kind, at, Quat::IDENTITY) {
                world.spawn(body.with_velocity(vel, spin));
            }
        });
        name
    }

    pub fn heap(&self, n: u32, at: Vec3) {
        let at = at.as_dvec3();
        self.handle.send(move |world: &mut World| drop_heap(world, n, at));
    }

    /// Take every body out of the world.
    pub fn clear(&self) {
        self.handle.send(|world: &mut World| {
            let all = world.read::<voxel_sim::physics::RigidBody>().entities().to_vec();
            for e in all {
                world.despawn(e);
            }
        });
    }
}
